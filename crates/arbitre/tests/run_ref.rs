//! `arbitre run --ref`: the workflow and the files of the run come from a commit, not from the working tree.
#![cfg(unix)]
// `arbitre run`, through the binary, which needs both features
#![cfg(all(feature = "run", feature = "http"))]

mod common;

use std::path::Path;

use arbitre_runner::cli::{EXIT_ERROR, EXIT_USAGE};

use common::run::{HomeRepo, home_repo, run_bin};

const WORKFLOW: &str = "on: push
jobs:
  j:
    runs-on: self-hosted
    steps:
      - run: |
          echo \"content=$(cat tracked.txt)\"
          if test -f extra; then echo has-extra; fi
          echo \"sha=${{ github.sha }} ref=${{ github.ref }}\"
          echo \"head=$(git rev-parse HEAD) branch=$(git branch --show-current) status=[$(git status --porcelain)]\"
          echo \"main=$(git rev-parse main)\"
";

fn git(dir: &Path, args: &[&str]) -> String {
    let out = arbitre_workflow::git::git_command()
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false"])
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn commit(dir: &Path, content: &str) -> String {
    std::fs::write(dir.join("tracked.txt"), format!("{content}\n")).unwrap();
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-qm", content]);
    git(dir, &["rev-parse", "HEAD"])
}

/// A repository with one commit on main.
fn repo() -> Option<(HomeRepo, String)> {
    let r = home_repo(WORKFLOW)?;
    git(&r.dir, &["init", "-q", "-b", "main"]);
    let sha = commit(&r.dir, "committed");
    Some((r, sha))
}

/// Runs the workflow of the commit without the sandbox, which not every machine has.
fn run_ref(r: &HomeRepo, rev: &str) -> String {
    r.must_run(0, &["--sandbox=off", "--ref", rev])
}

fn assert_lines(out: &str, wants: &[String]) {
    for w in wants {
        assert!(out.contains(w.as_str()), "want {w:?} in:\n{out}");
    }
}

#[test]
fn workflow_and_files_come_from_the_commit() {
    let Some((r, sha)) = repo() else { return };
    std::fs::write(r.dir.join("tracked.txt"), "dirty\n").unwrap();
    std::fs::write(r.dir.join("extra"), "untracked\n").unwrap();
    r.set_workflow(
        "on: push\njobs:\n  j:\n    runs-on: self-hosted\n    steps:\n      - run: echo from-the-working-tree\n",
    );

    let out = run_ref(&r, "HEAD");
    assert_lines(
        &out,
        &[
            "content=committed".into(),
            format!("sha={sha} ref=refs/heads/main"),
            format!("head={sha} branch=main status=[]"),
        ],
    );
    assert!(!out.contains("has-extra") && !out.contains("from-the-working-tree"), "{out}");

    // the checkout is as it was, and nothing is left of the temporary repository
    assert_eq!(std::fs::read_to_string(r.dir.join("tracked.txt")).unwrap(), "dirty\n");
    assert_eq!(git(&r.dir, &["worktree", "list"]).lines().count(), 1);
    let left: Vec<_> = std::fs::read_dir(r.state.join("ref")).unwrap().collect();
    assert!(left.is_empty(), "{left:?}");
}

#[test]
fn a_commit_of_another_branch_or_of_none() {
    let Some((r, first)) = repo() else { return };
    git(&r.dir, &["switch", "-qc", "feature"]);
    let second = commit(&r.dir, "on-feature");
    git(&r.dir, &["switch", "-q", "main"]);

    // a commit ID stands for no branch
    let out = run_ref(&r, &second);
    assert_lines(&out, &["content=on-feature".into(), format!("head={second} branch= "), format!("main={first}")]);
    // a branch name does
    let out = run_ref(&r, "feature");
    assert_lines(&out, &[format!("sha={second} ref=refs/heads/feature"), format!("main={first}")]);
    // an annotated tag, by its name and by the ID of the tag object, which is what a pre-push hook gets
    git(&r.dir, &["tag", "-a", "-m", "v1", "v1", &second]);
    for name in ["v1".to_string(), git(&r.dir, &["rev-parse", "v1"])] {
        let out = run_ref(&r, &name);
        assert_lines(&out, &[format!("sha={second} ref=refs/tags/v1")]);
    }
    // a commit that no ref reaches any more
    git(&r.dir, &["tag", "-d", "v1"]);
    git(&r.dir, &["branch", "-qD", "feature"]);
    assert_lines(&run_ref(&r, &second), &["content=on-feature".into()]);
    // from a linked worktree
    let other = r.base.join("other");
    git(&r.dir, &["worktree", "add", "-q", &other.to_string_lossy(), "-b", "linked"]);
    let linked = HomeRepo { base: r.base.join("unused"), dir: other, state: r.state.clone(), env: Vec::new() };
    assert_lines(&run_ref(&linked, &first), &["content=committed".into()]);
}

#[test]
fn a_shallow_checkout() {
    let Some((r, _)) = repo() else { return };
    let tip = commit(&r.dir, "tip");
    let shallow = r.base.join("shallow");
    let url = format!("file://{}", r.dir.display());
    git(&r.base, &["clone", "-q", "--depth", "1", &url, &shallow.to_string_lossy()]);
    let s = HomeRepo { base: r.base.join("unused"), dir: shallow, state: r.state.clone(), env: Vec::new() };
    assert_lines(&run_ref(&s, &tip), &["content=tip".into(), format!("head={tip}")]);
}

#[test]
fn list_and_refusals() {
    let Some((r, _)) = repo() else { return };
    // --list reads the workflows of the commit
    std::fs::remove_file(r.dir.join(".github/workflows/w.yml")).unwrap();
    let (code, out, err) = r.run_in(&["--ref", "HEAD", "--list"]);
    assert!(code == 0 && out.contains(".github/workflows/w.yml"), "code {code}\n{out}\n{err}");

    for rev in ["nope", "", &"0".repeat(40), "--all"] {
        let (code, _, err) = r.run_in(&["w", "--ref", rev]);
        assert!(code == EXIT_ERROR && err.contains("is not a commit"), "{rev:?}: code {code}\n{err}");
    }
    let (code, _, err) = r.run_in(&["w", "--ref", "HEAD", "--in-place"]);
    assert!(code == EXIT_USAGE && err.contains("contradict"), "code {code}\n{err}");

    // a link of the commit that leads out of it is not read
    let outside = r.base.join("outside.yml");
    std::fs::write(&outside, WORKFLOW).unwrap();
    std::os::unix::fs::symlink(&outside, r.dir.join(".github/workflows/w.yml")).unwrap();
    git(&r.dir, &["add", "-A"]);
    git(&r.dir, &["commit", "-qm", "link"]);
    let (code, _, err) = r.run_in(&["w", "--ref", "HEAD"]);
    assert!(code == EXIT_USAGE && err.contains("is not a file of the commit"), "code {code}\n{err}");

    std::fs::remove_dir_all(r.dir.join(".git")).unwrap();
    let (code, _, err) = r.run_in(&["w", "--ref", "HEAD"]);
    assert!(code == EXIT_ERROR && err.contains("needs a git repository"), "code {code}\n{err}");
}

#[test]
fn artifacts_stay_in_the_checkout() {
    let Some((r, _)) = repo() else { return };
    r.set_workflow(
        "on: push\njobs:\n  j:\n    runs-on: self-hosted\n    steps:\n      - uses: actions/upload-artifact@0000000000000000000000000000000000000000\n        with:\n          name: a\n          path: tracked.txt\n",
    );
    commit(&r.dir, "upload");
    run_ref(&r, "HEAD");
    let runs: Vec<_> = std::fs::read_dir(r.dir.join(".arbitre/artifacts")).unwrap().map(|e| e.unwrap()).collect();
    assert_eq!(runs.len(), 1);
    assert_eq!(std::fs::read_to_string(runs[0].path().join("a/tracked.txt")).unwrap(), "upload\n");
}

#[test]
fn objects_are_neither_linked_nor_borrowed() {
    let Some((r, sha)) = repo() else { return };
    // without the sandbox the step can look at the temporary repository itself
    r.set_workflow(&format!(
        "on: push\njobs:\n  j:\n    runs-on: self-hosted\n    steps:\n      - run: |\n          echo \"linked=[$(find '{}/ref' -type f -links +1)]\"\n          if test -f .git/objects/info/alternates; then echo borrows; fi\n          git log --format=%H\n",
        r.state.display()
    ));
    let tip = commit(&r.dir, "look");
    assert_lines(&run_ref(&r, "HEAD"), &["linked=[]".into()]);

    let shared = r.base.join("shared");
    git(&r.base, &["clone", "-q", "--shared", &r.dir.to_string_lossy(), &shared.to_string_lossy()]);
    let s = HomeRepo { base: r.base.join("unused"), dir: shared, state: r.state.clone(), env: Vec::new() };
    let out = run_ref(&s, &tip);
    assert_lines(&out, &["linked=[]".into(), tip.clone(), sha]);
    assert!(!out.contains("borrows"), "{out}");
}

#[test]
fn a_project_below_the_top_of_the_repository() {
    let Some((r, _)) = repo() else { return };
    let sub = r.dir.join("sub");
    std::fs::create_dir_all(sub.join(".github/workflows")).unwrap();
    std::fs::write(sub.join(".github/workflows/w.yml"), WORKFLOW).unwrap();
    std::fs::write(sub.join("tracked.txt"), "below\n").unwrap();
    let tip = commit(&r.dir, "add-sub");
    std::fs::write(sub.join("tracked.txt"), "dirty\n").unwrap();
    let s = HomeRepo { base: r.base.join("unused"), dir: sub, state: r.state.clone(), env: Vec::new() };
    // git in a step finds the repository of the commit, not the checkout that has moved on
    git(&r.dir, &["stash", "-q"]);
    commit(&r.dir, "later");
    let out = run_ref(&s, &tip);
    assert_lines(&out, &["content=below".into(), format!("sha={tip}"), format!("head={tip} branch= status=[]")]);
    git(&r.dir, &["reset", "-q", "--hard", &tip]);

    // the project is not in the commit before it
    let (code, _, err) = s.run_in(&["--ref", "HEAD~1"]);
    assert!(code == EXIT_USAGE && err.contains("is not a directory of the commit"), "code {code}\n{err}");
}

#[test]
fn a_relative_state_directory_leaves_the_current_repository_alone() {
    let Some((r, sha)) = repo() else { return };
    let other = r.base.join("other");
    git(&r.base, &["clone", "-q", &r.dir.to_string_lossy(), &other.to_string_lossy()]);
    std::fs::write(r.dir.join("tracked.txt"), "dirty\n").unwrap();
    let other = other.to_string_lossy();
    let args = ["run", "-C", &other, "w", "--no-lint", "--sandbox=off", "--ref", &sha];
    let (code, out, err) = run_bin(Some(&r.dir), &args, &[("ARBITRE_CACHE_DIR", "state")]);
    assert_eq!(code, 0, "{out}\n{err}");
    assert_eq!(git(&r.dir, &["symbolic-ref", "HEAD"]), "refs/heads/main");
    assert_eq!(std::fs::read_to_string(r.dir.join("tracked.txt")).unwrap(), "dirty\n");
}

#[test]
fn a_state_directory_that_steps_can_write_is_refused() {
    let Some((mut r, _)) = repo() else { return };
    let state = std::path::PathBuf::from(format!("/tmp/arbitre-ref-test-{}", std::process::id()));
    r.state = state.clone();
    let (code, _, err) = r.run_in(&["w", "--ref", "HEAD"]);
    let _ = std::fs::remove_dir_all(&state);
    assert!(code == EXIT_ERROR && err.contains("sandboxed steps can write"), "code {code}\n{err}");
}

#[test]
fn filters_of_the_git_configuration_do_not_run() {
    let Some((mut r, _)) = repo() else { return };
    std::fs::write(r.dir.join(".gitattributes"), "tracked.txt filter=mark\n").unwrap();
    commit(&r.dir, "committed-with-attributes");
    let home = r.base.join("home");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(
        home.join(".gitconfig"),
        "[filter \"mark\"]\n\tsmudge = sed s/committed/filtered/\n\trequired = true\n",
    )
    .unwrap();
    r.env.push(("HOME".into(), home.to_string_lossy().into_owned()));
    r.env.push(("XDG_CONFIG_HOME".into(), home.to_string_lossy().into_owned()));
    assert_lines(&run_ref(&r, "HEAD"), &["content=committed-with-attributes".into()]);
    // a "=" in the name of a filter does not keep it on
    std::fs::write(r.dir.join(".gitattributes"), "tracked.txt filter=a=b\n").unwrap();
    git(&r.dir, &["commit", "-qam", "equals"]);
    let config = std::fs::read_to_string(home.join(".gitconfig")).unwrap().replace("\"mark\"", "\"a=b\"");
    std::fs::write(home.join(".gitconfig"), config).unwrap();
    assert_lines(&run_ref(&r, "HEAD"), &["content=committed-with-attributes".into()]);
}

#[test]
fn a_password_in_the_origin_url_is_left_out() {
    let Some((r, _)) = repo() else { return };
    git(&r.dir, &["remote", "add", "origin", "https://someone:hunter2@git.example.com/o/r.git"]);
    r.set_workflow("on: push\njobs:\n  j:\n    runs-on: self-hosted\n    steps:\n      - run: cat .git/config\n");
    commit(&r.dir, "config");
    let out = run_ref(&r, "HEAD");
    assert_lines(&out, &["url = https://git.example.com/o/r.git".into()]);
    assert!(!out.contains("hunter2"), "{out}");
}

/// Needs no sandbox: the refusal comes before any step.
#[cfg(target_os = "linux")]
#[test]
fn a_state_directory_that_steps_can_reach_is_refused() {
    let Some((r, _)) = repo() else { return };
    let target = r.state.to_string_lossy().into_owned();
    let pid = std::process::id();
    // shared memory, and a link in a temporary directory that leads elsewhere
    let shm = format!("/dev/shm/arbitre-run-ref-{pid}");
    let link = format!("/tmp/arbitre-run-ref-link-{pid}");
    std::fs::create_dir_all(&target).unwrap();
    std::os::unix::fs::symlink(&target, &link).unwrap();
    for state in [&shm, &link] {
        let (code, _, err) = run_bin(Some(&r.dir), &["run", "w", "--ref", "HEAD"], &[("ARBITRE_CACHE_DIR", state)]);
        assert!(code == EXIT_ERROR && err.contains("sandboxed steps can write"), "{state}: code {code}\n{err}");
        // a dry run runs no step
        let args = ["run", "w", "--no-lint", "--ref", "HEAD", "--dry-run"];
        let (code, out, err) = run_bin(Some(&r.dir), &args, &[("ARBITRE_CACHE_DIR", state)]);
        assert_eq!(code, 0, "{state}: {out}\n{err}");
    }
    std::fs::remove_file(&link).unwrap();
    std::fs::remove_dir_all(&shm).unwrap();
}

/// The .git of a project below the top lies above its workspace: a step must not get to move the workspace, or the next
/// one would be given whatever it put in its place.
#[cfg(target_os = "linux")]
#[test]
fn a_step_cannot_replace_the_workspace_of_a_project_below() {
    let Some((r, _)) = repo() else { return };
    let sub = r.dir.join("sub");
    std::fs::create_dir_all(sub.join(".github/workflows")).unwrap();
    let steps = "on: push
jobs:
  j:
    runs-on: self-hosted
    steps:
      - run: |
          if mv \"$GITHUB_WORKSPACE\" ../moved; then echo moved=yes; fi
          if touch ../beside; then echo wrote=yes; fi
          ../helper.sh
          git add -A && echo \"head=$(git rev-parse HEAD)\"
";
    std::fs::write(sub.join(".github/workflows/w.yml"), steps).unwrap();
    // a committed program beside the project can still be run
    let helper = r.dir.join("helper.sh");
    std::fs::write(&helper, "#!/bin/sh\necho helper=ran\n").unwrap();
    std::fs::set_permissions(&helper, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let tip = commit(&r.dir, "add-sub");
    let s = HomeRepo { base: r.base.join("unused"), dir: sub, state: r.state.clone(), env: Vec::new() };
    let (code, out, err) = s.run_in(&["w", "--no-lint", "--sandbox=on", "--ref", "HEAD"]);
    // not every machine has the sandbox
    if code != 0 && err.contains("sandbox") {
        eprintln!("skipped: {err}");
        return;
    }
    assert_eq!(code, 0, "{out}\n{err}");
    assert_lines(&out, &["helper=ran".to_string(), format!("head={tip}")]);
    assert!(!out.lines().any(|l| matches!(l.trim(), "moved=yes" | "wrote=yes")), "{out}");
}
