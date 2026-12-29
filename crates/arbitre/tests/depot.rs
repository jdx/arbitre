//! `platform: depot`: Depot CI runs the workflows of `.depot/workflows`, next to the ones of `.github/workflows` which
//! GitHub runs. See https://depot.dev/docs/ci/overview

mod common;

use std::sync::Arc;

use arbitre::project::Projects;
use arbitre::{Linter, LinterOptions, Output};
use arbitre_config::{Config, parse_config};
use common::TempDir;

const DEPOT: &str = "platform: depot\n";

/// A repository with the files, by their paths.
fn repo(files: &[(&str, &str)]) -> TempDir {
    let d = TempDir::new();
    std::fs::create_dir_all(d.path().join(".git")).unwrap();
    for (name, text) in files {
        let p = d.path().join(name);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
    d
}

/// A workflow which has no finding of the profile correctness, triggered by `on`.
fn workflow(name: &str, on: &str) -> String {
    format!(
        "name: {name}\non: {on}\npermissions: {{}}\njobs:\n  {}:\n    runs-on: ubuntu-latest\n    steps:\n      - run: echo ok\n",
        name.to_lowercase()
    )
}

fn linter(d: &TempDir, config: Option<Config>) -> Linter {
    let opts = LinterOptions {
        working_dir: d.path().to_string_lossy().into_owned(),
        config,
        profile: Some(arbitre_config::registry::Profile::Correctness),
        ..Default::default()
    };
    Linter::new(Output::discard(), Output::discard(), opts).unwrap()
}

/// The findings of a run without files, as `file: id: message`.
fn lint(d: &TempDir, config: Option<Config>) -> Result<Vec<String>, String> {
    let errs = linter(d, config).lint_repository("").map_err(|e| e.message)?;
    Ok(errs.iter().map(|e| format!("{}: {}: {}", e.filepath.replace('\\', "/"), e.id, e.message)).collect())
}

fn waits_for(target: &str) -> String {
    workflow("Deploy", &format!("{{workflow_run: {{workflows: ['{target}'], types: [completed]}}}}"))
}

const BROKEN: &str = "on: push\npermissions: {}\njobs:\n  a:\n    runs-on: ubuntu-latest\n    steps:\n      - run: echo ${{ github.nope }}\n";

#[test]
fn both_directories_are_linted_on_depot_only() {
    let files = [(".github/workflows/a.yml", BROKEN), (".depot/workflows/b.yml", BROKEN)];
    let got = lint(&repo(&files), None).unwrap();
    assert_eq!(got.len(), 1, "{got:?}");
    assert!(got[0].starts_with(".github/workflows/a.yml: undefined-property"), "{got:?}");

    let got = lint(&repo(&[files[0], files[1], (".github/arbitre.yaml", DEPOT)]), None).unwrap();
    assert_eq!(got.len(), 2, "{got:?}");
    assert!(got[1].starts_with(".depot/workflows/b.yml: undefined-property"), "{got:?}");
}

#[test]
fn a_repository_with_only_depot_workflows_is_found() {
    let wf = (".depot/workflows/b.yml", BROKEN);
    let e = lint(&repo(&[wf]), None).unwrap_err();
    assert!(e.contains("no project was found"), "{e}");
    let got = lint(&repo(&[wf, (".github/arbitre.yaml", DEPOT)]), None).unwrap();
    assert_eq!(got.len(), 1, "{got:?}");
    // The file of --config-file replaces the one of the repository, whatever that says
    let got = lint(&repo(&[wf]), Some(parse_config(DEPOT.as_bytes()).unwrap())).unwrap();
    assert_eq!(got.len(), 1, "{got:?}");
    let e = lint(&repo(&[wf, (".github/arbitre.yaml", DEPOT)]), Some(Config::default())).unwrap_err();
    assert!(e.contains("no project was found"), "{e}");
}

#[test]
fn a_broken_config_next_to_depot_workflows_is_an_error() {
    let d = repo(&[(".depot/workflows/b.yml", BROKEN), (".github/arbitre.yaml", "platform: nope\n")]);
    let e = Projects::new().at(&d.path().to_string_lossy()).unwrap_err();
    assert!(e.message.contains("could not parse config file"), "{}", e.message);
}

#[test]
fn no_workflow_names_both_directories() {
    let e = lint(&repo(&[(".github/arbitre.yaml", DEPOT), (".depot/workflows/README.md", "")]), None).unwrap_err();
    assert!(e.contains("no YAML file was found in") && e.contains(".depot") && e.contains(" or "), "{e}");
}

#[test]
fn depot_workflows_wait_for_depot_workflows() {
    let ci = workflow("CI", "push");
    // Depot takes the name, the name of the file and the path
    for target in ["CI", "build.yml", ".depot/workflows/build.yml"] {
        let deploy = waits_for(target);
        let d = repo(&[
            (".github/arbitre.yaml", DEPOT),
            (".depot/workflows/build.yml", &ci),
            (".depot/workflows/deploy.yml", &deploy),
        ]);
        assert_eq!(lint(&d, None).unwrap(), Vec::<String>::new(), "{target}");
    }
    let deploy = waits_for("Biuld");
    let d = repo(&[
        (".github/arbitre.yaml", DEPOT),
        (".depot/workflows/build.yml", &ci),
        (".depot/workflows/deploy.yml", &deploy),
    ]);
    let got = lint(&d, None).unwrap();
    assert!(got.len() == 1 && got[0].contains("workflow-run-names"), "{got:?}");
}

#[test]
fn github_workflows_cannot_wait_for_depot_workflows() {
    let (ci, deploy) = (workflow("CI", "push"), waits_for("CI"));
    let d = repo(&[
        (".github/arbitre.yaml", DEPOT),
        (".depot/workflows/build.yml", &ci),
        (".github/workflows/deploy.yml", &deploy),
    ]);
    let got = lint(&d, None).unwrap();
    assert!(got.len() == 1 && got[0].starts_with(".github/workflows/deploy.yml: workflow-run-names"), "{got:?}");
}

#[test]
fn a_required_check_can_be_a_depot_job() {
    let ci = workflow("CI", "pull_request");
    let lint_with = |platform: &str| {
        let config =
            format!("{platform}required-checks: [{{name: ci}}]\nrules: {{unreachable-required-check: error}}\n");
        let gh = workflow("Other", "push");
        lint(
            &repo(&[
                (".github/arbitre.yaml", &config),
                (".github/workflows/other.yml", &gh),
                (".depot/workflows/ci.yml", &ci),
            ]),
            None,
        )
        .unwrap()
    };
    assert_eq!(lint_with(DEPOT), Vec::<String>::new());
    assert!(lint_with("").iter().any(|e| e.contains("no job of the workflows in .github/workflows reports")));
}

#[test]
fn an_action_knows_its_depot_callers() {
    let caller = "on: pull_request_target\npermissions: {}\njobs:\n  a:\n    runs-on: ubuntu-latest\n    steps:\n      - uses: ./.depot/actions/a\n";
    let action =
        "name: a\ndescription: a\nruns:\n  using: composite\n  steps:\n    - run: echo ok\n      shell: bash\n";
    let d = repo(&[
        (".github/arbitre.yaml", DEPOT),
        (".depot/workflows/ci.yml", caller),
        (".depot/actions/a/action.yml", action),
    ]);
    let l = linter(&d, None);
    let p = Arc::new(arbitre::project::Project::new(&d.path().to_string_lossy()).unwrap());
    let f = l.export_facts(&[d.path().join(".depot/actions/a/action.yml").to_string_lossy().into_owned()], Some(p));
    let json = format!("{:?}", f.unwrap());
    assert!(json.contains(".depot/workflows/ci.yml"), "{json}");
}

#[test]
fn github_workflows_do_not_wait_for_workflows_of_depot() {
    let listener = "on:\n  workflow_run:\n    workflows: [Build]\n    types: [completed]\npermissions: {}\njobs:\n  a:\n    runs-on: ubuntu-latest\n    timeout-minutes: 5\n    steps:\n      - uses: actions/checkout@v5\n        with:\n          ref: ${{ github.event.workflow_run.head_sha }}\n      - run: make\n      - uses: actions/download-artifact@v5\n        with:\n          run-id: ${{ github.event.workflow_run.id }}\n          github-token: ${{ github.token }}\n          name: build\n          path: build\n      - run: ./build/tool\n";
    let ids = |github: &str, depot: &str| {
        let d = repo(&[
            (".github/arbitre.yaml", DEPOT),
            (".github/workflows/build.yml", &workflow("Build", github)),
            (".depot/workflows/build.yml", &workflow("Build", depot)),
            (".github/workflows/listen.yml", listener),
        ]);
        let opts = LinterOptions {
            working_dir: d.path().to_string_lossy().into_owned(),
            profile: Some(arbitre_config::registry::Profile::Default),
            ..Default::default()
        };
        let l = Linter::new(Output::discard(), Output::discard(), opts).unwrap();
        let mut ids: Vec<_> = l.lint_repository("").unwrap().iter().map(|e| e.id.to_string()).collect();
        ids.retain(|i| i.starts_with("untrusted-"));
        ids.sort();
        ids.dedup();
        ids
    };
    assert_eq!(ids("push", "[push, pull_request]"), Vec::<String>::new());
    assert_eq!(ids("[push, pull_request]", "push"), ["untrusted-artifact", "untrusted-checkout"]);
}

#[test]
fn the_lock_file_does_not_pin_an_action_which_depot_runs() {
    let caller = |name: &str| workflow(name, "push").replace("run: echo ok", "uses: ./.github/actions/a");
    let action = "name: a\ndescription: a\nruns:\n  using: composite\n  steps:\n    - uses: actions/checkout@v6.0.2\n";
    let lock = "version: 'v0.0.3'\nworkflows:\n    '.github/workflows/ci.yml':\n        - 'actions/checkout@v6.0.2'\ndependencies:\n    'actions/checkout@v6.0.2':\n        ref: 'v6.0.2'\n        commit: 'sha1-de0fac2e4500dabe0009e67214ff5f5447ce83dd'\n        owner_id: 1\n        repo_id: 2\n";
    let github = caller("CI");
    let depot = caller("CD");
    let mut files = vec![
        (".github/arbitre.yaml", DEPOT),
        (".github/workflows/actions.lock", lock),
        (".github/workflows/ci.yml", github.as_str()),
        (".github/actions/a/action.yml", action),
    ];
    let unpinned = |files: &[(&str, &str)]| {
        let d = repo(files);
        let opts = LinterOptions {
            working_dir: d.path().to_string_lossy().into_owned(),
            profile: Some(arbitre_config::registry::Profile::Default),
            ..Default::default()
        };
        let l = Linter::new(Output::discard(), Output::discard(), opts).unwrap();
        let file = d.path().join(".github/actions/a/action.yml").to_string_lossy().into_owned();
        let errs = l.lint_files(&[file], None).unwrap();
        errs.iter().filter(|e| e.id == "unpinned-uses").count()
    };
    assert_eq!(unpinned(&files), 0);
    files.push((".depot/workflows/cd.yml", &depot));
    assert_eq!(unpinned(&files), 1);
}
