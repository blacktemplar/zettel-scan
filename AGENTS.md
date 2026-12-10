# AGENTS.md

This file provides guidance to AI agents when working with code in this repository.

`PLAN.md` is the implementation plan: read the section of a phase before working on it.

> **Commit your work, one logical unit per commit.** You may commit without being asked, and should: keep unrelated changes on separate branches, one feature (or fix) per branch; a big feature may be split into several commits. Every commit must be valid on its own: the pre-commit hooks and the tests pass on it (see *Commands*).
>
> **Never commit to `main`: changes reach it only through pull requests.** If the checkout is on `main` or on a branch of unrelated work, branch off the latest `main` before your first change and commit there. The user pushes the branch and opens the pull request, unless they ask you to (the dev container cannot push).

## Commands

`git commit` runs the hooks from `.pre-commit-config.yaml` (CI runs the same ones) on what it commits, so don't run `prek` by hand; while working, run the tests of what you change (`cargo test -p ..`). If `.git/hooks/pre-commit` is missing, the hooks are not installed: run `prek run --all-files` before committing, and tell the user to run `prek install` on the host.

The hooks are `cargo-fmt`, `cargo-clippy` (`-D warnings`), `cargo-test`, `cargo-doc`, `cargo-sort` and checks of the files themselves (whitespace, syntax, size, ..).

- Format with `cargo +nightly fmt --all`: `rustfmt.toml` uses unstable options, which plain `cargo fmt` ignores.
- `cargo audit -D warnings` checks the dependencies for advisories; CI runs it, no hook does.
- **Dev container** (`.devcontainer/`, see its `README.md`): reaches only the hosts in `proxy/allowed-domains.txt` (through a proxy; anything else fails), cannot push, and `.git/hooks` and `.git/config` are read-only there. If a build needs another host, say so rather than working around it.
- Keep `Cargo.toml` dependency lists sorted (`cargo-sort`). Once there is a workspace, versions are declared only in the root `[workspace.dependencies]`; members use `dep.workspace = true`.

## Writing tests

- **A test names only what it is about.** Build test data with a builder and leave everything else to its defaults. Prefer builders over helpers with positional parameters; don't add a helper that only wraps a builder with fixed arguments. When a builder lacks something, extend it (with a sensible default).
- **Where tests live.** A module's unit tests are inline (`#[cfg(test)] mod tests { .. }`) until they outweigh its code; then they move to `<module>/tests.rs` (`#[cfg(test)] mod tests;`), split further by job where they grow large.
- **No flaky tests.** A test passes or fails the same way on every run: wait for a state rather than for a time, and depend on nothing a run may vary (timing, today's date, the order of a hash map, other tests). A test that fails without a reason you can explain is a bug: once the task at hand is done, investigate it (rerun it alone and repeatedly, read what the failure left); if that is not possible then, name it and how it failed in the final summary, so it can be investigated in a session of its own. Never just rerun until it passes and move on.
- **Every bug found on a real receipt** gets a fixture reproducing it first, then the fix.
- **Never commit real receipt photos or real RKSV signatures**: fixtures with real data go in a gitignored `fixtures/private/`; `eval` reads both.

## Working style

- Agents work in the dev container, where every edit and command is accepted: use whatever tool available there suits the task (Edit/Write, `sed`, scripts, ...). If a task calls for a tool the container lacks, get on with the task: install the tool at runtime if possible, otherwise work around it. Either way, tell the user clearly which tool was missing and why it is needed, so it can be added to the container (that needs a rebuild, so not during the task).
- Write to GitHub (issues, comments, PRs) only when explicitly asked.
- Ask the user before adding dependencies to `zettel-scan-core`, changing the `OcrResult` schema or the `LedgerBackend` trait, or anything touching their real Firefly instance outside `--dry-run`.
- Record every **VERIFY** result and design change in `docs/decisions.md`.

## Conventions

- The user prefers invariants enforced by types/the compiler over runtime checks.
- Doc comments follow KISS: what a public item does and everything a caller needs (contract, panics, errors, ordering), nothing more. No history or rejected alternatives (those go in `docs/decisions.md`); reasoning a *maintainer* needs goes in a plain `//` comment.
- No `unwrap()`/`expect()` in library code; use `thiserror` error enums. One exception: `expect()` on
  compiling a regex from a literal pattern (e.g. in a `LazyLock`), if a test runs that regex.
- Money is `Decimal` everywhere; parse with the locale's decimal separator; never `f64` for amounts.
- Don't add crates with unmaintained or vulnerability advisories (e.g. no `chrono`).
