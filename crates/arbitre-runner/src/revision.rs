//! `arbitre run --ref`: a temporary repository with one commit of the checkout checked out, from which the run reads
//! the workflow and copies the workspace.

use std::path::Path;
use std::process::Stdio;

use crate::contexts::{RepoInfo, git, read_repo_info};
use crate::util::join2;

/// A commit of the repository, checked out in a directory that is removed when this is dropped.
pub(crate) struct Revision {
    /// The top of the temporary repository.
    pub dir: String,
    /// What the github context says: the repository of the user at this commit.
    pub repo: RepoInfo,
}

impl Drop for Revision {
    fn drop(&mut self) {
        let _ = crate::util::remove_tree(&self.dir);
    }
}

/// Runs git in `dir` and returns its standard output, or what it wrote to standard error. It never fetches the objects
/// that a partial clone lacks, and it runs no hook.
fn run_git(dir: &str, args: &[&str]) -> Result<String, String> {
    let mut cmd = arbitre_workflow::git::git_workspace_command();
    cmd.arg("-C")
        .arg(dir)
        .args(["-c", "core.hooksPath=/dev/null", "-c", "submodule.recurse=false"])
        .args(args)
        .env("GIT_NO_LAZY_FETCH", "1")
        // Git LFS files stay pointers, as after actions/checkout without lfs: true
        .env("GIT_LFS_SKIP_SMUDGE", "1")
        .stdin(Stdio::null());
    let out = cmd.output().map_err(|e| format!("cannot run git: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Checks out the commit that `name` names in the repository at `root` in a new directory under `state`.
pub(crate) fn check_out(root: &str, name: &str, state: &str) -> Result<Revision, String> {
    let quoted = arbitre_core::gofmt::go_quote(name);
    if std::fs::symlink_metadata(Path::new(root).join(".git")).is_err() {
        return Err(format!("--ref needs a git repository, and {root} is not one"));
    }
    let commit = format!("{name}^{{commit}}");
    let sha = run_git(root, &["rev-parse", "--verify", "--quiet", "--end-of-options", &commit]).map_err(|why| {
        let why = if why.is_empty() { why } else { format!(": {why}") };
        format!("--ref {quoted} is not a commit of this repository (nothing is fetched){why}")
    })?;

    // the branch or the tag that the name stands for; a commit ID stands for neither
    let full = if name == "HEAD" || name == "@" {
        git(root, &["symbolic-ref", "-q", "HEAD"])
    } else {
        git(root, &["rev-parse", "--symbolic-full-name", "--verify", "--quiet", "--end-of-options", name])
    };
    let mut repo = read_repo_info(root);
    repo.sha = sha.clone();
    repo.branch = full.strip_prefix("refs/heads/").unwrap_or_default().to_string();
    repo.tag = full.strip_prefix("refs/tags/").unwrap_or_default().to_string();
    if repo.branch.is_empty() && repo.tag.is_empty() {
        repo.tag = git(root, &["describe", "--tags", "--exact-match", &sha]);
    }

    let parent = join2(state, "ref");
    crate::util::create_dir_all(Path::new(&parent)).map_err(|e| format!("cannot create {parent}: {e}"))?;
    let dir = crate::fetch::mkdir_temp(Path::new(&parent), "commit-")?.to_string_lossy().into_owned();
    let rev = Revision { dir, repo };
    clone_at(root, &rev).map_err(|e| format!("--ref {quoted}: cannot check out commit {sha}: {e}"))?;
    Ok(rev)
}

/// Makes `rev.dir` a repository of its own with the objects and the refs of the one at `root`, its HEAD at the commit.
/// It shares nothing that a step could write, and the worktrees of the user are not changed.
fn clone_at(root: &str, rev: &Revision) -> Result<(), String> {
    let (dir, sha) = (rev.dir.as_str(), rev.repo.sha.as_str());
    run_git(root, &["clone", "--quiet", "--no-checkout", "--template=", "--origin", "origin", "--", root, dir])?;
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
        run_git(dir, &["remote", "set-url", "origin", &url])?;
        let head = git(root, &["symbolic-ref", "-q", "refs/remotes/origin/HEAD"]);
        if !head.is_empty() {
            run_git(dir, &["symbolic-ref", "refs/remotes/origin/HEAD", &head])?;
        }
    }
    if !rev.repo.branch.is_empty() {
        run_git(dir, &["symbolic-ref", "HEAD", &format!("refs/heads/{}", rev.repo.branch)])?;
    }
    run_git(dir, &["reset", "--quiet", "--hard", sha])?;
    Ok(())
}
