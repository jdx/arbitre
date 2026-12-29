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

/// A workflow with the steps, which start at line 8.
fn steps(steps: &str) -> String {
    format!(
        "on: push\npermissions: {{}}\njobs:\n  test:\n    runs-on: depot-ubuntu-24.04\n    timeout-minutes: 10\n    steps:\n{steps}"
    )
}

/// The findings of the steps in a workflow at the path, as `line:column: id: message`.
fn lint_steps(path: &str, text: &str) -> Vec<String> {
    let text = steps(text);
    let d = repo(&[(".github/arbitre.yaml", DEPOT), (path, &text)]);
    let errs = linter(&d, None).lint_repository("").unwrap();
    errs.iter().map(|e| format!("{}:{}: {}: {}", e.line, e.column, e.id, e.message)).collect()
}

const WF: &str = ".depot/workflows/ci.yml";

/// The steps of the example in https://github.com/jdx/arbitre/discussions/493
const EXAMPLE: &str = "      - fail-fast: false
        parallel:
          - run: echo lint
          - sequential:
              - run: echo build
              - run: echo ${{ github.no_such_property }}
      - run: ./flaky.sh
        retry: 3
";

#[test]
fn the_steps_of_a_sequence_are_checked() {
    let got = lint_steps(WF, EXAMPLE);
    assert_eq!(got.len(), 1, "{got:?}");
    assert!(got[0].starts_with("13:31: undefined-property: property \"no_such_property\""), "{got:?}");
}

#[test]
fn github_rejects_the_syntax_of_depot() {
    let got = lint_steps(".github/workflows/ci.yml", EXAMPLE);
    assert!(got.len() == 3 && got.iter().all(|e| e.contains("workflow-syntax")), "{got:?}");
    let got = lint_steps(".github/workflows/ci.yml", "      - run: echo ok\n        if: depot.actor.kind == 'user'\n");
    assert!(got.len() == 1 && got[0].contains("undefined variable \"depot\""), "{got:?}");
}

#[test]
fn sequences_and_parallel_groups() {
    let ok = "      - parallel:
          - id: seq
            sequential:
              - run: echo a
              - id: b
                run: echo \"x=1\" >> \"$GITHUB_OUTPUT\"
              - run: echo ${{ steps.b.outputs.x }}
";
    assert_eq!(lint_steps(WF, ok), Vec::<String>::new());
    let got = lint_steps(WF, "      - sequential:\n          - run: echo a\n");
    assert!(got.len() == 1 && got[0].starts_with("8:9: invalid-parallel-step: \"sequential\" step"), "{got:?}");
    let got = lint_steps(WF, "      - parallel:\n          - parallel:\n              - run: echo a\n");
    assert!(got.len() == 1 && got[0].contains("cannot be nested"), "{got:?}");
    let got = lint_steps(WF, "      - parallel:\n          - sequential: []\n");
    assert!(got.len() == 1 && got[0].contains("\"sequential\" section should not be empty"), "{got:?}");
    let got = lint_steps(WF, "      - parallel:\n          - run: echo a\n        fail-fats: true\n");
    assert!(got.len() == 1 && got[0].contains("expected one of \"fail-fast\", \"parallel\""), "{got:?}");
}

#[test]
fn an_inline_ignore_covers_a_step_of_a_sequence() {
    let text = EXAMPLE.replace(
        "              - run: echo ${{",
        "              # arbitre ignore=undefined-property\n              - run: echo ${{",
    );
    assert_eq!(lint_steps(WF, &text), Vec::<String>::new());
}

#[test]
fn retry_of_a_run_step() {
    let run = |retry: &str| lint_steps(WF, &format!("      - run: ./flaky.sh\n        retry: {retry}\n"));
    for ok in [
        "1",
        "10",
        "'${{ 3 }}'",
        "{retries: 3}",
        "{retries: 3, backoff: exponential, delay-seconds: 5, max-delay-seconds: 60}",
        "{retries: 3, backoff: constant, delay-seconds: 0, max-delay-seconds: 0}",
        "{retries: 3, delay-seconds: 60}",
        "{retries: 3, max-delay-seconds: 5}",
        "{retries: 3, delay-seconds: '${{ 100 }}'}",
        "{retries: 3, delay-seconds: 100, max-delay-seconds: '${{ 200 }}'}",
    ] {
        assert_eq!(run(ok), Vec::<String>::new(), "{ok}");
    }
    for (bad, want) in [
        ("0", "the number of retries must be between 1 and 10: 0"),
        ("{retries: 11}", "the number of retries must be between 1 and 10: 11"),
        ("many", "integer literal"),
        ("[1]", "expected scalar node for integer value"),
        ("{backoff: constant}", "\"retries\" is required"),
        ("{retries: 3, backoff: linear}", "invalid value \"linear\" for \"backoff\""),
        (
            "{retries: 3, delay-seconds: 3601, max-delay-seconds: 3601}",
            "\"delay-seconds\" of \"retry\" must be between",
        ),
        ("{retries: 3, delay-seconds: 10, max-delay-seconds: 5}", "must not be greater than"),
        // an omitted key has its default: 5 and 60 seconds
        ("{retries: 3, delay-seconds: 61}", "must not be greater than \"max-delay-seconds\": 61 > 60"),
        ("{retries: 3, max-delay-seconds: 4}", "must not be greater than \"max-delay-seconds\": 5 > 4"),
        ("{retries: 3, delay: 10}", "unexpected key \"delay\" for \"retry\" section"),
        ("'${{ github.nope }}'", "property \"nope\" is not defined"),
    ] {
        let got = run(bad);
        assert!(!got.is_empty() && got[0].contains(want), "{bad}: {got:?}");
    }
    let got = lint_steps(WF, "      - uses: docker://alpine:3\n        retry: 3\n");
    assert!(got.len() == 1 && got[0].contains("Depot CI only retries \"run\" steps"), "{got:?}");
}

#[test]
fn the_depot_context() {
    let run = |cond: &str| lint_steps(WF, &format!("      - run: echo ok\n        if: {cond}\n"));
    assert_eq!(run("depot.actor.kind == 'user'"), Vec::<String>::new());
    assert_eq!(run("depot.triggering_actor.new_property == 'x'"), Vec::<String>::new());
    assert!(run("dpot.actor.kind == 'user'")[0].contains("undefined variable \"dpot\""));
}

#[test]
fn a_parallel_group_in_a_sequence_is_nested() {
    let text = "      - parallel:\n          - sequential:\n              - run: echo a\n              - parallel:\n                  - run: echo b\n";
    let got = lint_steps(WF, text);
    assert!(
        got.len() == 1 && got[0].starts_with("11:17: invalid-parallel-step") && got[0].contains("nested"),
        "{got:?}"
    );
}

#[test]
fn a_sequence_can_download_the_action_it_runs() {
    let download = "uses: actions/download-artifact@v5";
    let reported = |text: String| lint_steps(WF, &text).iter().any(|e| e.contains("local-action-checkout"));
    let sequence = format!(
        "      - parallel:\n          - sequential:\n              - {download}\n              - uses: ./generated\n"
    );
    assert!(!reported(sequence));
    // beside each other, the download may not be done
    assert!(reported(format!("      - parallel:\n          - {download}\n          - uses: ./generated\n")));
    // after the use is too late
    assert!(reported(format!(
        "      - parallel:\n          - sequential:\n              - uses: ./generated\n              - {download}\n"
    )));
}

#[test]
fn the_depot_context_in_scripts_is_checked_on_depot_only() {
    let text = steps("      - run: echo ${{ depot.actor.name }}\n");
    let found = |path: &str| {
        let d = repo(&[(".github/arbitre.yaml", DEPOT), (path, &text)]);
        let opts = LinterOptions {
            working_dir: d.path().to_string_lossy().into_owned(),
            profile: Some(arbitre_config::registry::Profile::Pedantic),
            ..Default::default()
        };
        let l = Linter::new(Output::discard(), Output::discard(), opts).unwrap();
        let errs = l.lint_repository("").unwrap();
        let has = |f: &dyn Fn(&arbitre::Error) -> bool| errs.iter().any(f);
        (has(&|e| e.id == "template-injection"), has(&|e| e.message.contains("undefined variable \"depot\"")))
    };
    assert_eq!(found(WF), (true, false));
    assert_eq!(found(".github/workflows/ci.yml"), (false, true));
}

#[test]
fn a_new_github_workflow_has_the_syntax_of_github() {
    let d = repo(&[]);
    let l = linter(&d, Some(parse_config(DEPOT.as_bytes()).unwrap()));
    let count = |path: &str| {
        let errs = l.lint(path, steps(EXAMPLE).as_bytes(), None).unwrap();
        errs.iter().filter(|e| e.id == "workflow-syntax").count()
    };
    assert_eq!(count(".github/workflows/new.yml"), 3);
    assert_eq!(count(&d.path().join(".github/workflows/new.yml").to_string_lossy()), 3);
    assert_eq!(count(".depot/workflows/new.yml"), 0);
    assert_eq!(count("<stdin>"), 0);
}

#[test]
fn fail_fast_and_retry_read_the_results_of_background_steps() {
    let run = |wait: &str| {
        let text = format!(
            "      - id: bg\n        run: echo a\n        background: true\n{wait}      - fail-fast: ${{{{ steps.bg.conclusion == 'success' }}}}\n        parallel:\n          - run: echo b\n      - run: echo c\n        retry: ${{{{ steps.bg.outputs.n }}}}\n      - wait-all:\n"
        );
        let mut got = lint_steps(WF, &text);
        got.retain(|e| e.contains("background-step-not-waited"));
        got.iter().map(|e| e.split(':').next().unwrap().to_string()).collect::<Vec<_>>()
    };
    assert_eq!(run(""), ["11", "15"]);
    assert_eq!(run("      - wait: bg\n"), Vec::<String>::new());
}

#[test]
fn a_wait_in_a_sequence_does_not_cover_the_steps_beside_it() {
    let bg = "      - id: bg\n        run: echo a\n        background: true\n";
    let seq =
        "          - sequential:\n              - wait: bg\n              - run: echo ${{ steps.bg.outputs.x }}\n";
    let read = "          - run: echo ${{ steps.bg.outputs.x }}\n";
    let lines = |text: String| {
        let mut got = lint_steps(WF, &text);
        got.retain(|e| e.contains("background-step-not-waited"));
        got.iter().map(|e| e.split(':').next().unwrap().to_string()).collect::<Vec<_>>()
    };
    // only the step beside the sequence reads too early, whatever the order; after the group the wait is done
    let after = "      - run: echo ${{ steps.bg.outputs.x }}\n";
    assert_eq!(lines(format!("{bg}      - parallel:\n{seq}{read}{after}")), ["15"]);
    assert_eq!(lines(format!("{bg}      - parallel:\n{read}{seq}{after}")), ["12"]);
    let two = format!(
        "{bg}      - parallel:\n{seq}          - sequential:\n              - run: echo ${{{{ steps.bg.outputs.x }}}}\n"
    );
    assert_eq!(lines(two), ["16"]);
    // a background step which a sequence starts and does not wait for is still pending after the group
    let start = "      - parallel:\n          - sequential:\n              - id: bg\n                run: echo a\n                background: true\n";
    assert_eq!(lines(format!("{start}{after}      - wait: bg\n")), ["13"]);
}

#[test]
fn a_wait_all_does_not_cover_what_a_sequence_beside_it_starts() {
    let start = "          - sequential:\n              - id: bg\n                run: echo a\n                background: true\n";
    let wait = "          - sequential:\n              - wait-all:\n";
    let read = "      - run: echo ${{ steps.bg.outputs.x }}\n";
    let count =
        |text: String| lint_steps(WF, &text).iter().filter(|e| e.contains("background-step-not-waited")).count();
    let group = "      - parallel:\n";
    let end = "      - wait-all:\n";
    // the order in which the branches are written does not matter
    assert_eq!(count(format!("{group}{start}{wait}{read}{end}")), 1);
    assert_eq!(count(format!("{group}{wait}{start}{read}{end}")), 1);
    // what runs since before the group is covered, and so is what the sequence itself starts
    let before = "      - id: bg\n        run: echo a\n        background: true\n";
    assert_eq!(count(format!("{before}{group}{wait}{read}")), 0);
    assert_eq!(count(format!("{group}{start}              - wait-all:\n{read}")), 0);
}

#[cfg(all(feature = "run", feature = "http"))]
#[test]
fn arbitre_run_refuses_the_syntax_of_depot() {
    for text in [
        EXAMPLE.replace("no_such_property", "sha"),
        "      - run: echo ok\n        if: depot.actor.kind == 'user'\n".to_string(),
    ] {
        let d = repo(&[(".github/arbitre.yaml", DEPOT), (WF, &steps(&text))]);
        let (code, _, err) = common::run::run_main(d.path(), &["--dry-run", WF]);
        assert!(code != 0 && err.contains(WF), "{code}: {err}");
    }
    let d = repo(&[(".github/arbitre.yaml", DEPOT), (WF, &workflow("CI", "push"))]);
    let (code, _, err) = common::run::run_main(d.path(), &["--dry-run", WF]);
    assert_eq!(code, 0, "{err}");
}
