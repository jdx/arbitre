//! The other workflows of the project, which the rules that look at the workflows a `workflow_run` event waits for
//! and at the callers of a reusable workflow or a composite action read (`siblingWorkflows` of untrusted_helpers.go,
//! `readWorkflowNames` of rule_workflow_run.go and the call index of untrusted_checkout_callers.go).
//!
//! v2 reads them once for the files linted in one run (`LocalActionsCache.siblings`). The port of
//! `LocalActionsCache` is not done yet, so each rule reads them once for its file, when it first asks, as v2 does
//! with a nil `*siblingWorkflows`.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::ErrorKind;
use std::sync::OnceLock;

use arbitre_config::gopath;
use arbitre_core::gofmt::go_to_lower;
use arbitre_workflow::action::{DEPOT_WORKFLOWS_DIR, GITHUB_WORKFLOWS_DIR};
use arbitre_workflow::ast::{Exec, Workflow};
use arbitre_workflow::graph::{NodeKind, local_target};
use arbitre_workflow::parse::{Syntax, parse_with};
use arbitre_yaml::Kind;

use super::conditions::trusted_upstream_event;
use crate::rules::unreachable_required_check::check_workflow_rel;
use crate::support::posture::flatten_steps;

/// `upstreamFacts`: what is known of the events of a workflow that a `workflow_run` event can wait for.
pub type UpstreamFacts = u8;
/// `upstreamTrusted`: only events that people with write access cause.
pub const UPSTREAM_TRUSTED: UpstreamFacts = 1;
/// `upstreamPROnly`: only pull request events.
pub const UPSTREAM_PR_ONLY: UpstreamFacts = 2;

/// `callRef`: a call of a local reusable workflow or composite action in a workflow of the project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallRef {
    /// The workflow, relative to the root of the project with "/".
    pub file: String,
    /// The key of the job in `jobs`.
    pub job: String,
    /// The index among `flatten_steps(job.steps)`, `None` for a job that calls a reusable workflow.
    pub step: Option<usize>,
}

/// `siblingScan`: what one read of the workflows of the project gives.
#[derive(Debug, Default)]
struct SiblingScan {
    /// The calls of local reusable workflows and actions, by the key of the callee ("w:path" or "a:dir").
    refs: HashMap<String, Vec<CallRef>>,
    /// The facts of the workflows by their lower-cased names; `None` when they could not be determined.
    by_name: Option<HashMap<String, UpstreamFacts>>,
    /// The same for the workflows that GitHub runs only.
    github_by_name: Option<HashMap<String, UpstreamFacts>>,
}

/// Whether GitHub runs the file as a workflow. GitHub does not know the workflows of Depot, so such a workflow can
/// wait only for the ones of GitHub.
pub fn runs_on_github(root: Option<&str>, path: &str, cwd: &str) -> bool {
    let p = if gopath::is_abs(path) { path.to_string() } else { gopath::join(&[cwd, path]) };
    root.is_some_and(|r| check_workflow_rel(r, &gopath::abs(&p), &[GITHUB_WORKFLOWS_DIR]).is_some())
}

/// `workflowNames`: the names of the workflows of a project, lower-cased so that the check is lenient about letter
/// case. `None` when they could not be determined reliably (a workflow file could not be read or parsed, or a name
/// is dynamic).
pub type WorkflowNames = Option<HashSet<String>>;

/// `siblingWorkflows`: the workflows of the project, read when a rule first asks.
#[derive(Debug, Default)]
pub struct SiblingWorkflows {
    root: Option<String>,
    /// The directories of the workflows, relative to the root (`Config::workflow_dirs`).
    dirs: &'static [&'static str],
    scan: OnceLock<SiblingScan>,
    names: OnceLock<WorkflowNames>,
}

impl SiblingWorkflows {
    /// The workflows of the project in the directory, `None` when the file is in no project.
    pub fn new(root: Option<&str>, dirs: &'static [&'static str]) -> SiblingWorkflows {
        SiblingWorkflows { root: root.map(str::to_string), dirs, ..Default::default() }
    }

    /// The root of the project.
    pub fn root(&self) -> Option<&str> {
        self.root.as_deref()
    }

    fn scanned(&self) -> &SiblingScan {
        self.scan.get_or_init(|| read_siblings(self.root.as_deref(), self.dirs))
    }

    /// `parsed`: for the workflows of the project by their lower-cased names, whether they have events and all of
    /// them are trusted ones (for all the workflows of a name that several have). `None` when they could not be
    /// determined: a file that cannot be read or parsed, or a name with an expression. `on_github` leaves out the
    /// workflows of Depot, for a workflow that GitHub runs (see [`runs_on_github`]).
    pub fn parsed(&self, on_github: bool) -> Option<&HashMap<String, UpstreamFacts>> {
        let scan = self.scanned();
        if on_github { scan.github_by_name.as_ref() } else { scan.by_name.as_ref() }
    }

    /// `callRefs`: the calls of the callee, by its key.
    pub fn call_refs(&self, key: &str) -> &[CallRef] {
        self.scanned().refs.get(key).map_or(&[], Vec::as_slice)
    }

    /// `names`: the names of the workflows of the project (see [`read_workflow_names`]).
    pub fn names(&self) -> &WorkflowNames {
        self.names.get_or_init(|| {
            let root = self.root.as_deref()?;
            let mut all: WorkflowNames = None;
            for dir in existing_dirs(root, self.dirs) {
                all.get_or_insert_default().extend(read_workflow_names(&dir, root)?);
            }
            all
        })
    }
}

/// The directories of the workflows which the repository has. A repository on Depot may have only one of the two.
/// One that cannot be looked at (no permission) is kept, so that reading it fails and nothing is concluded without it.
fn existing_dirs(root: &str, dirs: &[&str]) -> impl Iterator<Item = String> {
    dirs.iter().map(move |d| gopath::join(&[root, d])).filter(|d| match fs::metadata(d) {
        Ok(m) => m.is_dir(),
        Err(e) => !matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory),
    })
}

/// The other names by which a `workflow_run` event of Depot CI finds the workflow at the path relative to the root:
/// the name of its file and its path. GitHub knows a workflow with a `name:` by that only.
/// https://depot.dev/docs/ci/compatibility
fn depot_aliases(rel: &str) -> Vec<String> {
    match rel.strip_prefix(DEPOT_WORKFLOWS_DIR).and_then(|r| r.strip_prefix('/')) {
        Some(file) => vec![go_to_lower(file), go_to_lower(rel)],
        None => Vec::new(),
    }
}

/// The names of the entries of the directory, sorted as `os.ReadDir` sorts them, with whether each is a directory
/// (not following a link).
fn read_dir_sorted(dir: &str) -> Option<Vec<(String, bool)>> {
    let mut entries: Vec<(String, bool)> = fs::read_dir(dir)
        .ok()?
        .filter_map(Result::ok)
        .map(|e| (e.file_name().to_string_lossy().into_owned(), e.file_type().is_ok_and(|t| t.is_dir())))
        .collect();
    entries.sort();
    Some(entries)
}

/// `filepath.Ext` is ".yml" or ".yaml".
fn yaml_ext(name: &str) -> bool {
    let ext = name.rfind('.').map_or("", |i| &name[i..]);
    ext == ".yml" || ext == ".yaml"
}

/// Reads and parses a workflow file as the linter does, `None` when it cannot be read or is not YAML.
pub fn parse_workflow_file(path: &str) -> std::io::Result<Option<Workflow>> {
    let b = fs::read(path)?;
    let Ok(text) = arbitre_yaml::decode_first_document(&b) else { return Ok(None) };
    Ok(parse_with(&text, Syntax::Depot).0)
}

/// `readWorkflowNames`: the names of the workflows in the directory: their `name:`, or the path of the file
/// relative to the root of the repository when they have none, which is what GitHub uses.
pub fn read_workflow_names(dir: &str, root: &str) -> WorkflowNames {
    let entries = read_dir_sorted(dir)?;
    let mut names = HashSet::new();
    for (n, is_dir) in entries {
        if is_dir || !yaml_ext(&n) {
            continue;
        }
        let p = gopath::join(&[dir, &n]);
        let b = fs::read(&p).ok()?;
        let text = arbitre_yaml::decode_first_document(&b).ok()?;
        let doc = arbitre_yaml::load(&text).ok()?;
        if doc.root.kind != Kind::Document || doc.root.content.len() != 1 {
            return None;
        }
        let m = &doc.root.content[0];
        if m.kind != Kind::Mapping {
            return None;
        }
        let mut name = None;
        for kv in m.content.chunks(2) {
            if kv.len() == 2 && arbitre_core::gofmt::go_equal_fold(&kv[0].value, "name") {
                if kv[1].kind != Kind::Scalar {
                    return None;
                }
                name = Some(kv[1].value.clone());
                break;
            }
        }
        let rel = gopath::rel_slash(root, &p)?;
        names.extend(depot_aliases(&rel));
        let name = match name {
            Some(n) if !n.is_empty() => {
                if n.contains("${{") {
                    return None;
                }
                n
            }
            // When no name is given, GitHub uses the file path relative to the repository root
            _ => rel,
        };
        names.insert(go_to_lower(&name));
    }
    Some(names)
}

/// `readSiblings`: reads and parses the workflows of the project once, and keeps from each the calls of local
/// workflows and actions (see `addCallRefs`) and the facts about its events (see [`SiblingWorkflows::parsed`]).
fn read_siblings(root: Option<&str>, dirs: &[&str]) -> SiblingScan {
    let mut scan = SiblingScan::default();
    let Some(root) = root else { return scan };
    let mut files = Vec::new();
    let mut parse_ok = false; // no directory that can be read, no facts
    let mut github_ok = false;
    let mut all_read = true;
    let github = gopath::join(&[root, GITHUB_WORKFLOWS_DIR]);
    for dir in existing_dirs(root, dirs) {
        let on_github = dir == github;
        // no facts without all the workflows, but the calls of the others are known
        let Some(entries) = read_dir_sorted(&dir) else {
            all_read = false;
            continue;
        };
        parse_ok = true;
        github_ok |= on_github;
        files.extend(
            entries.into_iter().filter(|(n, d)| !d && yaml_ext(n)).map(|(n, _)| (gopath::join(&[&dir, &n]), on_github)),
        );
    }
    parse_ok &= all_read;
    let mut by_name = HashMap::new();
    let mut github_by_name = HashMap::new();
    // the facts stop at the first workflow that cannot be read; the calls go on with the others
    for (p, on_github) in files {
        let w = match parse_workflow_file(&p) {
            Ok(Some(w)) => w,
            Ok(None) | Err(_) => {
                parse_ok = false;
                github_ok &= !on_github;
                continue;
            }
        };
        let rel = gopath::rel_slash(root, &p);
        if parse_ok || github_ok && on_github {
            let name = match &w.name {
                Some(n) if !n.value.is_empty() => n.value.clone(),
                _ => rel.clone().unwrap_or_default(),
            };
            if name.contains("${{") {
                parse_ok = false;
                github_ok &= !on_github;
            } else {
                let on = w.on.as_deref().unwrap_or_default();
                let mut facts = if on.is_empty() { 0 } else { UPSTREAM_TRUSTED | UPSTREAM_PR_ONLY };
                for e in on {
                    if !trusted_upstream_event(e.event_name()) {
                        facts &= !UPSTREAM_TRUSTED;
                    }
                    if !e.event_name().starts_with("pull_request") {
                        facts &= !UPSTREAM_PR_ONLY;
                    }
                }
                // workflows with the same name are all started by a `workflow_run` that waits for it: what holds
                // for the name holds for each of them. v2 keeps the facts of the last one.
                let mut names = rel.as_deref().map(depot_aliases).unwrap_or_default();
                names.push(go_to_lower(&name));
                for name in names {
                    if on_github {
                        *github_by_name.entry(name.clone()).or_insert(facts) &= facts;
                    }
                    *by_name.entry(name).or_insert(facts) &= facts;
                }
            }
        }
        if let Some(rel) = rel {
            add_call_refs(&mut scan.refs, &rel, &w);
        }
    }
    sort_call_refs(&mut scan.refs);
    if parse_ok {
        scan.by_name = Some(by_name);
    }
    if github_ok {
        scan.github_by_name = Some(github_by_name);
    }
    scan
}

/// `addCallRefs`: adds the calls of local workflows and actions in the jobs of the workflow, which is the file
/// relative to the root of the project with "/", to the index by the key of the callee.
fn add_call_refs(refs: &mut HashMap<String, Vec<CallRef>>, file: &str, w: &Workflow) {
    for (id, j) in w.jobs.iter().flatten() {
        if let Some(t) = j.workflow_call.as_ref().and_then(|c| c.uses.as_ref()).and_then(|u| local_target(&u.value))
            && t.kind == NodeKind::Workflow
        {
            refs.entry(format!("w:{}", t.path)).or_default().push(CallRef {
                file: file.to_string(),
                job: id.clone(),
                step: None,
            });
        }
        for (i, s) in flatten_steps(j.steps.as_deref().unwrap_or_default()).into_iter().enumerate() {
            if let Some(Exec::Action(a)) = &s.exec
                && let Some(u) = &a.uses
                && let Some(t) = local_target(&u.value)
                && t.kind == NodeKind::Action
            {
                refs.entry(format!("a:{}", t.path)).or_default().push(CallRef {
                    file: file.to_string(),
                    job: id.clone(),
                    step: Some(i),
                });
            }
        }
    }
}

/// `sortCallRefs`: puts the calls of each callee in the order of the file, the job and the step: the calls of one
/// workflow are next to each other.
fn sort_call_refs(refs: &mut HashMap<String, Vec<CallRef>>) {
    for rs in refs.values_mut() {
        // a job that calls a reusable workflow (-1 in v2) comes before the steps of a job with the same key
        rs.sort_by(|a, b| {
            (&a.file, &a.job, a.step.map(|s| s as i64).unwrap_or(-1)).cmp(&(
                &b.file,
                &b.job,
                b.step.map(|s| s as i64).unwrap_or(-1),
            ))
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unnamed_workflows_are_named_by_their_slash_path() {
        // GitHub names a workflow without `name:` by its path with `/`, also when the linter runs on Windows
        let root = std::env::temp_dir().join(format!("arbitre-siblings-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let wf = root.join(".github").join("workflows");
        fs::create_dir_all(&wf).unwrap();
        fs::write(wf.join("Build.yml"), "on: push\njobs:\n  b:\n    uses: ./.github/workflows/named.yml\n").unwrap();
        fs::write(
            wf.join("named.yml"),
            "name: Named\non: push\njobs:\n  b:\n    runs-on: ubuntu-latest\n    steps:\n      - run: x\n",
        )
        .unwrap();
        let root_s = root.to_string_lossy().into_owned();
        let names = read_workflow_names(&gopath::join(&[&root_s, GITHUB_WORKFLOWS_DIR]), &root_s).unwrap();
        let mut names: Vec<_> = names.into_iter().collect();
        names.sort();
        assert_eq!(names, [".github/workflows/build.yml", "named"]);
        let scan = read_siblings(Some(&root_s), &[GITHUB_WORKFLOWS_DIR]);
        let calls = &scan.refs["w:.github/workflows/named.yml"];
        assert_eq!(calls[0].file, ".github/workflows/Build.yml");
        assert_eq!(
            scan.by_name.unwrap().keys().cloned().collect::<HashSet<_>>(),
            HashSet::from([".github/workflows/build.yml".to_string(), "named".to_string()])
        );
        fs::remove_dir_all(&root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_directory_that_cannot_be_read_keeps_the_calls_of_the_other() {
        use std::os::unix::fs::PermissionsExt;

        let root = std::env::temp_dir().join(format!("arbitre-siblings-unreadable-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (github, depot) = (root.join(GITHUB_WORKFLOWS_DIR), root.join(DEPOT_WORKFLOWS_DIR));
        fs::create_dir_all(&github).unwrap();
        fs::create_dir_all(&depot).unwrap();
        fs::write(github.join("a.yml"), "name: A\non: push\njobs:\n  b:\n    uses: ./.github/workflows/b.yml\n")
            .unwrap();
        let dirs: &[&str] = &[GITHUB_WORKFLOWS_DIR, DEPOT_WORKFLOWS_DIR];
        // the directory itself, and its parent, which hides whether the directory exists
        for closed in [depot.as_path(), depot.parent().unwrap()] {
            fs::set_permissions(closed, fs::Permissions::from_mode(0o000)).unwrap();
            let unreadable = fs::read_dir(&depot).is_err(); // root reads it anyway
            let scan = read_siblings(Some(&root.to_string_lossy()), dirs);
            fs::set_permissions(closed, fs::Permissions::from_mode(0o755)).unwrap();
            assert_eq!(scan.refs["w:.github/workflows/b.yml"].len(), 1);
            assert_eq!(scan.by_name.is_none(), unreadable, "{closed:?}");
            assert!(scan.github_by_name.unwrap().contains_key("a"));
        }
        // a directory which cannot exist is no failure
        fs::remove_dir_all(root.join(".depot")).unwrap();
        assert!(read_siblings(Some(&root.to_string_lossy()), dirs).by_name.is_some());
        fs::write(root.join(".depot"), "").unwrap();
        assert!(read_siblings(Some(&root.to_string_lossy()), dirs).by_name.is_some());
        fs::remove_dir_all(&root).unwrap();
    }
}
