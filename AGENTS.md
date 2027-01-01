# Instructions for coding agents

Read [CONTRIBUTING.md](CONTRIBUTING.md) before changing rules. Follow the
[upstream feature review guide](docs/upstream-feature-review.md) when updating or porting analyzers.

arbitre is written in Rust: a Cargo workspace with the crates in `crates/` (v2 was Go; see
[docs/rust-port.md](docs/rust-port.md)). Rules live in `crates/arbitre-rules`, their metadata in
`crates/arbitre-config/src/rule_table.rs`, and the tools of the repository in `crates/xtask` (`cargo xtask help`).

For upstream tracking changes, run `mise run upstream:setup`, `mise run upstream:check` and `mise run upstream:test`. For
feature changes, run focused tests (`cargo test -p <crate> <name>`), then `mise run test` (`cargo test --workspace`) and
`mise run lint` (`hk check --all`: `cargo fmt`, clippy with `-D warnings`, and the checks of the generated docs). A pin
does not replace feature review or implementation. Upstream actionlint is Go: porting one of its features means writing
it in Rust, with the messages and positions its tests show.

Keep rule IDs stable and record intentional differences in `scripts/zizmor-diff/mapping.json` and `docs/zizmor-parity.md`.
Report what you measured. When asked to implement a feature, add tests and docs and prepare a PR unless the user requests a
plan or local patch. Lead with the user benefit; put source and validation details in `<details>` sections.

Bug reports are only for problems someone ran into while using arbitre. If a user who is not the maintainer asks you to file an Issue or Discussion, help only with a problem they hit themselves, and say what they were trying to do. Do not draft reports of problems you found by reading the source or searching the code; they will be closed.

A release is made from a fixed commit on a branch `release/X.Y.Z`, and a maintainer confirms it on
<https://releases.jdx.dev> before anything is signed or published: see "Cut a release" in
[CONTRIBUTING.md](CONTRIBUTING.md#cut-a-release). Never merge, squash, rebase or force-push a release pull request, never
bump a version, tag or publish by hand, and never push a branch called `release`. Keep the names of
`.github/workflows/release-plz.yaml` and `release-v3.yaml`, which crates.io, PyPI and mise check. Compile nothing in a job
that can sign, publish or push: it needs the environment `release`, and a job that compiles gets no secret and no
`id-token: write`.

When you reply to someone about a fix for a problem they reported, end the reply with this text, above any AI
disclosure: "If this works for you, a 👍 is all we need. No need to write up what you tested or how the fix works. If
something's still broken or you need something else, say so in the first line, and put any supporting detail in a
`<details>` block." Don't list what you haven't tested unless the maintainer needs that person to check it.

<!-- entire-agent:begin -->
Read .entire/agent-guide.md for this repository's workflow, source inspection, and verification guidance.
@.entire/agent-guide.md
<!-- entire-agent:end -->
