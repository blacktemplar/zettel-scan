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

## 2026-12-10: Data types and row reconstruction (Phase 1)

- **Core dependencies:** `serde`, `rust_decimal`, `jiff` (approved by the user); `serde_json` only
  as a dev-dependency. `jiff` without its default features: those read the system's time zone
  database (I/O), and receipts need only civil (time-zone-less) date-times.
- **No `regex` yet:** the trailing amount is found by a small hand-written scanner
  (`amount::trailing_amount`), since a constant regex needs an `expect()` that `AGENTS.md` rules
  out in library code. `regex` comes with the locale packs, whose patterns are data and whose
  errors are real ones.
- **Amounts in JSON are strings** (`"12.34"`, `rust_decimal`'s serde default), never floats.
- **`OcrResult::schema_version` is a type** (`SchemaVersion`) that only deserializes from a
  version the crate knows, so an unknown version is rejected while parsing, not later.
- **Trailing amounts:** 1–5 digits, the locale's separator, 2 digits, preceded by whitespace or
  the line start. Beyond the plan's pattern: a minus after the amount (`0,50-`, discounts) and a
  tax class marker after it (`1,49 A`, `2,99 *`, common on Austrian receipts) are accepted. A
  thousands separator makes it no amount (`1.234,56` → none rather than `234,56`).
- **Row grouping corrects skew first.** Comparing raw vertical overlap fails on a tilted photo:
  across a receipt's width, a 1° tilt moves the price about half a line against its item, so it
  overlaps the next row's item about as much as its own. `rows::rebuild` therefore tries skews
  (vertical drift up to 1.5 median fragment heights across the image's width) and keeps the one
  under which the fragments' centers line up best, preferring the smaller skew on a tie (a
  perfectly periodic two-column layout lines up equally well shifted by one row). Then, sorted
  by deskewed center, a fragment joins the row above if their deskewed vertical extents overlap
  by at least half the smaller of its height and the median fragment height; so a bold, taller
  amount on the same baseline still joins its label.
- **Spacing:** the gap between fragments becomes as many spaces as characters of the row's
  average character width fit in it (at least one), so printed columns stay visible.
- **Row tests build `OcrResult`s with a builder** (`test_support`) rather than hand-written JSON
  as the plan says: `AGENTS.md` prefers builders, and the positions read better. The JSON format
  is tested by the deserialization tests and the synthetic fixture
  `fixtures/ocr/grocery-skewed.synthetic.json` (engine `synthetic`), which `zettel-scan-cli rows`
  reads.
- **`ReviewReason`** has the variants Phase 4 names, plus `MissingTotal`, `MissingDate` and
  `ImplausibleDate` (future or more than a year old); `is_blocking()` marks those about total,
  date or account. `PossibleDuplicate` comes with the backends (Phase 6).
- **`VatAmount`** is `{ rate, gross }` (rate in percent), what the RKSV QR code gives; Phase 3
  may refine it.
