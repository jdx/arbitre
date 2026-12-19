//! The tests of the rule.

use std::sync::Arc;

use super::*;
use crate::pass::Visitor;

fn lint(src: &str) -> Vec<arbitre_core::Error> {
    let (w, _) = arbitre_workflow::parse(src);
    let mut r = RulePersistedCredentials::new(Some(src.as_bytes()));
    r.base.set_config(Arc::new(arbitre_config::parse_config(b"rules:\n  persisted-credentials: warn\n").unwrap()));
    let mut v = Visitor::new();
    v.add_pass(&mut r);
    v.visit(&w.unwrap()).unwrap();
    drop(v);
    r.base.take_errs()
}

fn wf(step: &str, rest: &str) -> String {
    format!("on: push\njobs:\n  a:\n    runs-on: ubuntu-latest\n    steps:\n{step}{rest}")
}

#[test]
fn reports_v6_and_later_without_the_input() {
    let step = "      - uses: actions/checkout@v7\n";
    assert_eq!(lint(&wf(step, "      - run: npm ci\n")).len(), 1);
    let sha = "      - uses: actions/checkout@34e114876b0b11c390a56381ad16ebd13914f8d5 # v6.0.0\n";
    assert_eq!(lint(&wf(sha, "")).len(), 1);
}

#[test]
fn leaves_alone() {
    // set explicitly
    let set = "      - uses: actions/checkout@v7\n        with:\n          persist-credentials: false\n";
    assert!(lint(&wf(set, "")).is_empty());
    // earlier versions are artipacked's
    assert!(lint(&wf("      - uses: actions/checkout@v4\n", "")).is_empty());
    assert!(lint(&wf("      - uses: actions/setup-node@v6\n", "")).is_empty());
}

#[test]
fn fix_is_safe_unless_a_later_step_pushes() {
    let step = "      - uses: actions/checkout@v7\n";
    let e = lint(&wf(step, "      - run: npm ci\n"));
    let f = e[0].fix.as_ref().expect("fix");
    assert!(!f.unsafe_);
    let e = lint(&wf(step, "      - run: git push\n"));
    assert!(e[0].fix.as_ref().expect("fix").unsafe_);
}

#[test]
fn ratchet_comment_and_line_continuation() {
    let sha = "      - uses: actions/checkout@34e114876b0b11c390a56381ad16ebd13914f8d5 # ratchet:actions/checkout@v6\n";
    assert_eq!(lint(&wf(sha, "")).len(), 1);
    let step = "      - uses: actions/checkout@v7\n";
    let e = lint(&wf(step, "      - run: |\n          bash -c 'git \\\n            push'\n"));
    assert!(e[0].fix.as_ref().expect("fix").unsafe_);
}

#[test]
fn line_continuation_inside_the_word_push() {
    let step = "      - uses: actions/checkout@v7\n";
    let e = lint(&wf(step, "      - run: |\n          bash -c 'git pu\\\n          sh'\n"));
    assert!(e[0].fix.as_ref().expect("fix").unsafe_);
}

#[test]
fn uppercase_version_quoted_words_and_data() {
    let sha = "      - uses: actions/checkout@34e114876b0b11c390a56381ad16ebd13914f8d5 # V6\n";
    assert_eq!(lint(&wf(sha, "")).len(), 1);
    let step = "      - uses: actions/checkout@v7\n";
    let e = lint(&wf(step, "      - run: git pu\"sh\"\n"));
    assert!(e[0].fix.as_ref().expect("fix").unsafe_);
    // a continuation in data is not a script
    let e = lint(&wf(step, "      - run: |\n          test 'git pu\\\n          sh' = x\n"));
    assert!(!e[0].fix.as_ref().expect("fix").unsafe_);
}

#[test]
fn a_shell_name_given_as_data_does_not_run_it() {
    let step = "      - uses: actions/checkout@v7\n";
    let e = lint(&wf(step, "      - run: |\n          test 'git pu\\\n          sh' = bash\n"));
    assert!(!e[0].fix.as_ref().expect("fix").unsafe_);
    let e = lint(&wf(step, "      - run: |\n          sudo bash -c 'git pu\\\n          sh'\n"));
    assert!(e[0].fix.as_ref().expect("fix").unsafe_);
}

#[test]
fn wrapped_shells_keep_the_fix_unsafe() {
    let step = "      - uses: actions/checkout@v7\n";
    for cmd in ["ash -c", "nice bash -c", "busybox sh -c", "su -c", "stdbuf -o0 bash -c"] {
        let run = format!("      - run: |\n          {cmd} 'git pu\\\n          sh'\n");
        let e = lint(&wf(step, &run));
        assert!(e[0].fix.as_ref().expect("fix").unsafe_, "{cmd}");
    }
}

#[test]
fn data_only_commands_run_nothing() {
    let step = "      - uses: actions/checkout@v7\n";
    for run in ["test gi\"t\" != pu\"sh\"", "logger 'git pu\\\n          sh'", "tee 'git pu\\\n          sh'"] {
        let e = lint(&wf(step, &format!("      - run: |\n          {run}\n")));
        assert!(!e[0].fix.as_ref().expect("fix").unsafe_, "{run}");
    }
}
