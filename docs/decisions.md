# Decisions

Log of design choices and **VERIFY** outcomes, newest last. Each entry: date, decision, reason.

## 2026-12-10: Principles

The ground rules from `PLAN.md` §1; later decisions must fit them or change them here first.

- **Privacy:** no third-party services. OCR runs on-device (Google ML Kit / Apple Vision) or
  through an open-source engine. A future server is the user's own.
- **Generic core, thin platform layers:** all logic lives in a pure Rust library
  (`zettel-scan-core`); the app only adapts platform APIs to it.
- **Sans-IO core:** the core never does network or file I/O. It returns *descriptions* of I/O
  (HTTP requests, file writes) and consumes their results; platforms execute them. This keeps the
  core testable without mocks and lets the same logic run in the app, the CLI or a future server.
- **Swappable engines:** OCR, QR decoding and (later) LLM enrichment sit behind traits and
  versioned JSON contracts (`OcrResult`).
- **Locale packs:** country-specific keywords and formats are data (TOML) plus optional parsers,
  not hard-coded. First pack: `at` (incl. the RKSV QR code), second: `de`.
- **Reliable over clever:** if a safety-critical field (total, date, account) is uncertain, the
  receipt is flagged for review instead of guessed.
- **Backend-agnostic booking:** the core talks to a `LedgerBackend` trait; Firefly III is the first
  implementation, a JSON-Lines file the second. Two real implementations from the start keep the
  trait free of Firefly assumptions, and the receipt logic (the hard and valuable part) stays
  useful to users of other finance apps.

## 2026-12-10: Workspace skeleton (Phase 0)

- **Crates:** `zettel-scan-core`, `-locales`, `-qr` (libraries) and `-cli` (binary,
  `publish = false`) under `crates/`, all members via `crates/*`. Shared metadata lives in
  `[workspace.package]`, every dependency version (including the path dependencies on our own
  crates) in `[workspace.dependencies]`.
- **The Dioxus app (`app/`) is not created yet:** it needs the Dioxus and mobile toolchains and
  belongs to Phase 8; an empty placeholder would only add a member that builds nothing useful.
- **License:** `MIT OR Apache-2.0`, the Rust ecosystem's default, so the crates can be reused
  anywhere. Placeholder until the user confirms; the `LICENSE-*` files are to be added with it.
- **Core stays sans-IO, enforced twice:** `#![forbid(unsafe_code)]` in `zettel-scan-core`, and
  `scripts/check-core-deps.sh` (a pre-commit hook, so CI runs it too) fails if
  `cargo tree -p zettel-scan-core --target all` contains an async runtime (`tokio`, `async-std`,
  `smol`, `mio`), a networking crate (`reqwest`, `hyper`, `h2`, `ureq`, `curl`, `isahc`, `surf`,
  `socket2`) or a platform binding (`jni`, `ndk`, `objc2`, `dioxus`). `--target all` so a
  dependency gated on Android or iOS cannot slip through on a Linux CI runner. The hook runs when
  a `Cargo.toml` or `Cargo.lock` changes.
