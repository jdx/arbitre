//! `arbitre run --ref`: a temporary repository with one commit of the checkout checked out, from which the run reads
//! the workflow and copies the workspace.

use std::collections::BTreeSet;
use std::path::Path;
use std::process::Stdio;

use crate::contexts::{RepoInfo, git, read_repo_info};
use crate::util::join2;

/// A commit of the repository, checked out in a directory that is removed when this is dropped.
pub(crate) struct Revision {
    /// The top of the temporary repository.
    pub dir: String,
    /// The top of the repository of the user, which `dir` stands for.
    pub top: String,
    /// What the github context says: the repository of the user at this commit.
    pub repo: RepoInfo,
}

impl Drop for Revision {
    fn drop(&mut self) {
        let _ = crate::util::remove_tree(&self.dir);
    }
}

/// Variables of git's environment that hold the values which switch a filter off.
const EMPTY: &str = "ARBITRE_GIT_EMPTY";
const FALSE: &str = "ARBITRE_GIT_FALSE";

/// Runs git in `dir` and returns its standard output, or what it wrote to standard error. It never fetches the objects
/// that a partial clone lacks, and it runs no hook.
fn run_git(dir: &str, args: &[&str]) -> Result<String, String> {
    let mut cmd = arbitre_workflow::git::git_workspace_command();
    cmd.arg("-C")
        .arg(dir)
        .args(["-c", "core.hooksPath=/dev/null", "-c", "submodule.recurse=false"])
        .args(args)
        .env("GIT_NO_LAZY_FETCH", "1")
        .env(EMPTY, "")
        .env(FALSE, "false")
        .stdin(Stdio::null());
    let out = cmd.output().map_err(|e| format!("cannot run git: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// The options that switch off the filters of the git configuration of the user, in the repository at `dir`. A
/// checkout runs them on the files of the commit, outside of any sandbox. Files are written as the commit stores them,
/// so Git LFS files stay pointers, as after actions/checkout without lfs: true.
fn without_filters(dir: &str) -> Vec<String> {
    // git exits with 1 when the configuration has no filter
    let keys = run_git(dir, &["config", "--name-only", "--get-regexp", r"^filter\."]).unwrap_or_default();
    let names: BTreeSet<&str> =
        keys.lines().filter_map(|k| Some(k.strip_prefix("filter.")?.rsplit_once('.')?.0)).collect();
    names
        .iter()
        .flat_map(|n| {
            // not -c, which would end the key at a "=" in the name of the filter
            [("clean", EMPTY), ("smudge", EMPTY), ("process", EMPTY), ("required", FALSE)]
                .map(|(key, var)| format!("--config-env=filter.{n}.{key}={var}"))
        })
        .collect()
}

/// `url` without the user and the password of an HTTP URL: a step can read the configuration of the clone.
fn without_credentials(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else { return url.to_string() };
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return url.to_string();
    }
    let authority = &rest[..rest.find('/').unwrap_or(rest.len())];
    match authority.rfind('@') {
        Some(at) => format!("{scheme}://{}", &rest[at + 1..]),
        None => url.to_string(),
    }
}

/// Checks out the commit that `name` names in the repository that holds `root` in a new directory under `state`. `root`
/// is the top of that repository, or a project below it. `state` must not lie in one of the `shared` directories, which
/// steps can write.
pub(crate) fn check_out(root: &str, name: &str, state: &str, shared: &[&str]) -> Result<Revision, String> {
    let quoted = arbitre_core::gofmt::go_quote(name);
    let Some(top) = Path::new(root).ancestors().find(|d| std::fs::symlink_metadata(d.join(".git")).is_ok()) else {
        return Err(format!("--ref needs a git repository, and {root} is not in one"));
    };
    let top = top.to_string_lossy().into_owned();
    // the branch or the tag that the name stands for; a commit ID stands for neither
    let full = if name == "HEAD" || name == "@" {
        git(root, &["symbolic-ref", "-q", "HEAD"])
    } else {
        git(root, &["rev-parse", "--symbolic-full-name", "--verify", "--quiet", "--end-of-options", name])
    };
    // the commit is read from that ref, so that a switch of branches meanwhile cannot pair it with another one
    let commit = format!("{}^{{commit}}", if full.is_empty() { name } else { &full });
    let sha = run_git(root, &["rev-parse", "--verify", "--quiet", "--end-of-options", &commit]).map_err(|why| {
        let why = if why.is_empty() { why } else { format!(": {why}") };
        format!("--ref {quoted} is not a commit of this repository (nothing is fetched){why}")
    })?;
    let mut repo = read_repo_info(root);
    repo.sha = sha.clone();
    repo.branch = full.strip_prefix("refs/heads/").unwrap_or_default().to_string();
    repo.tag = full.strip_prefix("refs/tags/").unwrap_or_default().to_string();
    if repo.branch.is_empty() && repo.tag.is_empty() {
        repo.tag = git(root, &["describe", "--tags", "--exact-match", &sha]);
    }

    // git runs in other directories than this process, so a relative ARBITRE_CACHE_DIR would name another place there
    let state = std::path::absolute(state).map_err(|e| format!("cannot resolve {state}: {e}"))?;
    let parent = join2(&state.to_string_lossy(), "ref");
    crate::util::create_dir_all(Path::new(&parent)).map_err(|e| format!("cannot create {parent}: {e}"))?;
    // a later job copies the clone: an earlier one must not be able to change it
    let real = std::fs::canonicalize(&parent).map_err(|e| format!("cannot resolve {parent}: {e}"))?;
    // neither the directory nor a link on the way to it may lie there
    let in_shared =
        |d: &&&str| Path::new(&parent).starts_with(d) || std::fs::canonicalize(d).is_ok_and(|d| real.starts_with(d));
    if let Some(dir) = shared.iter().find(in_shared) {
        return Err(format!(
            "--ref cannot keep its checkout under {dir}, which sandboxed steps can write: set ARBITRE_CACHE_DIR to a directory elsewhere"
        ));
    }
    // the checkout is used by its real path, so that a link changed later does not lead elsewhere. Not on Windows,
    // where that path has a form that git does not take.
    let parent = if cfg!(unix) { real } else { parent.into() };
    let dir = crate::fetch::mkdir_temp(&parent, "commit-")?.to_string_lossy().into_owned();
    let rev = Revision { dir, top, repo };
    clone_at(&rev).map_err(|e| format!("--ref {quoted}: cannot check out commit {sha}: {e}"))?;
    Ok(rev)
}

/// Makes `rev.dir` a repository of its own with the objects and the refs of the one at `rev.top`, its HEAD at the commit.
/// It shares nothing that a step could write, and the worktrees of the user are not changed.
fn clone_at(rev: &Revision) -> Result<(), String> {
    let (root, dir, sha) = (rev.top.as_str(), rev.dir.as_str(), rev.repo.sha.as_str());
    // the object files are copied: a step that can write to the clone must not reach those of the user
    run_git(
        root,
        &["clone", "--quiet", "--no-checkout", "--no-hardlinks", "--template=", "--origin", "origin", "--", root, dir],
    )?;
    // HEAD leaves the branch of the clone first, so that the fetch can move that branch
    let commit = format!("{sha}^{{commit}}");
    if run_git(dir, &["cat-file", "-e", &commit]).is_err() {
        // a shallow checkout is cloned through the transport, which leaves out what no ref reaches
        run_git(dir, &["fetch", "--quiet", "--update-shallow", "--no-tags", "origin", sha])?;
    }
    run_git(dir, &["update-ref", "--no-deref", "HEAD", sha])?;
    // the branches of a clone are remote-tracking refs: give it the refs that the checkout has
    run_git(
        dir,
        &[
            "fetch",
            "--quiet",
            "--update-shallow",
            "--prune",
            "--no-tags",
            "origin",
            "+refs/heads/*:refs/heads/*",
            "+refs/remotes/*:refs/remotes/*",
            "+refs/tags/*:refs/tags/*",
        ],
    )?;
    let url = git(root, &["config", "--get", "remote.origin.url"]);
    if url.is_empty() {
        run_git(dir, &["remote", "remove", "origin"])?;
    } else {
        run_git(dir, &["remote", "set-url", "origin", &without_credentials(&url)])?;
        let head = git(root, &["symbolic-ref", "-q", "refs/remotes/origin/HEAD"]);
        if !head.is_empty() {
            run_git(dir, &["symbolic-ref", "refs/remotes/origin/HEAD", &head])?;
        }
    }
    if !rev.repo.branch.is_empty() {
        run_git(dir, &["symbolic-ref", "HEAD", &format!("refs/heads/{}", rev.repo.branch)])?;
    }
    let filters = without_filters(dir);
    let mut reset: Vec<&str> = filters.iter().map(String::as_str).collect();
    reset.extend(["reset", "--quiet", "--hard", sha]);
    run_git(dir, &reset)?;
    // A clone of a `--shared` or `--reference` checkout borrows objects, which the sandbox of a step may not read. Take
    // them now that the refs and HEAD say which ones are needed; `clone --dissociate` only does so for `--reference`.
    let alternates = Path::new(dir).join(".git/objects/info/alternates");
    if alternates.exists() {
        run_git(dir, &["repack", "-a", "-d", "--quiet"])?;
        std::fs::remove_file(&alternates).map_err(|e| format!("cannot remove {}: {e}", alternates.display()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::without_credentials;

    #[test]
    fn credentials_leave_http_urls_only() {
        for (url, want) in [
            ("https://u:p@host/o/r.git", "https://host/o/r.git"),
            ("HTTP://token@host:8080/r", "HTTP://host:8080/r"),
            ("https://host/o/a@b.git", "https://host/o/a@b.git"),
            ("ssh://git@host/o/r.git", "ssh://git@host/o/r.git"),
            ("git@host:o/r.git", "git@host:o/r.git"),
        ] {
            assert_eq!(without_credentials(url), want);
        }
    }
}
