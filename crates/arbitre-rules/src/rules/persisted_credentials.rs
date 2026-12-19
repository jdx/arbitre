//! `persisted-credentials`: `actions/checkout` steps from v6 on that do not set `persist-credentials`. From v6 the
//! credential is kept in a file under `$RUNNER_TEMP` that the git config includes, so `artipacked` does not report
//! them, but every later step of the job can still read it, a compromised install script among them.
//!
//! The finding and the fix are those of `artipacked`: `persist-credentials: false`, unsafe when a later step looks
//! like it needs the credential.

use std::sync::OnceLock;

use arbitre_config::Config;
use arbitre_workflow::ast::{Job, Workflow};
use arbitre_workflow::comments::CommentIndex;
use arbitre_workflow::uses::RefKind;

use super::artipacked::{checkout_v6_re, fix, suffix_flags};
use crate::pass::{Pass, VisitResult};
use crate::rule::{ActionScope, Rule, RuleBase, RuleFactory};
use crate::support::popular::comment_version_at;
use crate::support::posture::{action_input, flatten_steps, step_action};

const NO_FIX_REASON: &str =
    "the step is not written in a way the fix can edit exactly, add persist-credentials: false under with: by hand";

fn rule_enabled(cfg: Option<&Config>, id: &str) -> bool {
    static DEFAULT: OnceLock<Config> = OnceLock::new();
    cfg.unwrap_or_else(|| DEFAULT.get_or_init(Config::default)).rule_enabled(id)
}

/// The rule `persisted-credentials`.
pub struct RulePersistedCredentials {
    base: RuleBase,
    comments: CommentIndex,
    fixer: fix::InputFixer,
}

impl RulePersistedCredentials {
    pub fn new(src: Option<&[u8]>) -> RulePersistedCredentials {
        RulePersistedCredentials {
            base: RuleBase::new(
                "persisted-credentials",
                "Checks that actions/checkout v6 and later does not persist the GITHUB_TOKEN credential",
            ),
            comments: CommentIndex::default(),
            fixer: fix::InputFixer::new(src, NO_FIX_REASON),
        }
    }
}

impl Pass for RulePersistedCredentials {
    fn visit_workflow_pre(&mut self, n: &Workflow) -> VisitResult {
        self.comments = n.comments.clone();
        Ok(())
    }

    fn visit_job_pre(&mut self, n: &Job) -> VisitResult {
        if !rule_enabled(self.base.config(), "persisted-credentials") {
            return Ok(());
        }
        let steps = flatten_steps(n.steps.as_deref().unwrap_or_default());
        let mut suffix = None;
        for (i, s) in steps.iter().enumerate() {
            let Some((a, r)) = step_action(s) else { continue };
            if !r.is_repo_action("actions/checkout") {
                continue;
            }
            if action_input(a, "persist-credentials").is_some() || a.inputs_unknown() {
                continue;
            }
            let re = checkout_v6_re();
            let v6 = re.is_match(&r.reference)
                || (r.ref_kind == RefKind::FullSha
                    && a.uses
                        .as_ref()
                        .and_then(|u| self.comments.inline(u.pos.line))
                        .and_then(|c| comment_version_at(&c.text, Some(&r)))
                        .map(|v| v.0)
                        .is_some_and(|v| re.is_match(&v)));
            if !v6 {
                continue; // earlier versions are the business of artipacked
            }
            let Some(uses) = &a.uses else { continue };
            // Computed once per job, for each position: a job with many checkouts must not rescan its steps
            // The caller of a composite action may push with the credential, which cannot be seen from here
            let unsafe_ = n.composite || suffix.get_or_insert_with(|| suffix_flags(&steps)).needs[i + 1];
            self.fixer.report(
                &mut self.base,
                "persisted-credentials",
                uses.pos,
                "actions/checkout keeps the GITHUB_TOKEN available to every later step of the job. set \"persist-credentials: false\" under \"with:\" unless a later step needs to push".to_string(),
                a,
                ("persist-credentials", "false"),
                "Set persist-credentials: false".to_string(),
                unsafe_,
            );
        }
        Ok(())
    }

    fn visit_workflow_post(&mut self, _n: &Workflow) -> VisitResult {
        self.fixer.verify(&mut self.base);
        Ok(())
    }
}

impl Rule for RulePersistedCredentials {
    fn base(&self) -> &RuleBase {
        &self.base
    }
    fn base_mut(&mut self) -> &mut RuleBase {
        &mut self.base
    }
}

/// The factory of the rule, which `rule::PORTED` lists.
pub static FACTORY: RuleFactory = RuleFactory {
    name: "persisted-credentials",
    ids: &["persisted-credentials"],
    action: ActionScope::Applies,
    action_except: &[],
    new: |env| {
        if !crate::support::helpers::rule_enabled(env.config.as_deref(), "persisted-credentials") {
            return vec![];
        }
        vec![Box::new(RulePersistedCredentials::new(Some(env.src)))]
    },
};

#[cfg(test)]
mod tests;
