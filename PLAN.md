# zettel-scan: Implementation Plan

> *zettel-scan turns photos of shopping receipts into transactions in your finance app (first: Firefly III).*
> Name: "Zettel" from Austrian "Kassazettel" (receipt); "scan" says what it does. Always pair the name with the tagline, since non-German speakers won't know the word (and may confuse it with "Zettelkasten").
> Crates use the prefix `zettel-scan-*` (`zettel_scan_*` in code); **VERIFY** the names are free on crates.io before the first publish.

> Plan for Claude Code. Work through the phases **in order**. Each phase ends with
> acceptance criteria that must pass, as must the pre-commit hooks, before moving on.
> The conventions for working on the code are in `AGENTS.md`.
> When something in this plan is marked **VERIFY**, check it against the official spec/docs
> before relying on it, and note the outcome in `docs/decisions.md`.

## 1. Goal

A user takes a photo of a shopping receipt on their phone, and a transaction is created
automatically in their finance backend (first: Firefly III; also: a local JSON-Lines file) with:

- **total**, **date** (reliable: deterministic extraction, no AI guessing)
- **source account** chosen by payment method (cash / debit card ("Bankomatkarte") / credit card)
- **merchant** (in Firefly: expense account)
- **category** (merchant rules, learned from the user's choices on the review screen; no LLM in v1)
- **description** (merchant + short item summary)
- the **receipt photo attached** to the transaction (Firefly attachments API; file path for JSONL)

### Principles
- **Privacy:** no third-party services. OCR runs on-device (Google ML Kit / Apple Vision, both
  on-device) or through an open-source engine. A future server is the user's own.
- **Generic core, thin platform layers.** All logic lives in a pure Rust library.
- **Sans-IO core:** the core never does network or file I/O. It returns *descriptions* of HTTP
  requests and consumes responses. Platforms execute them.
- **Swappable engines:** OCR, QR decoding, and (later) LLM enrichment sit behind traits/JSON contracts.
- **Locale packs:** country-specific keywords/formats are data (TOML) plus optional parsers, not
  hard-coded. First pack: `at` (Austria, incl. RKSV QR code). Second: `de`.
- **Reliable over clever:** if a safety-critical field (total, date, account) is uncertain,
  flag for review instead of guessing.
- **Backend-agnostic booking:** Firefly III is the *first* destination, not a built-in assumption.
  The core talks to a `LedgerBackend` trait (§4.4); Firefly is one implementation, a JSON-Lines
  file is the second.

### Why the booking backend must be swappable
1. **The hard part is reading receipts, not storing them.** OCR, QR parsing, locale packs and the
   merchant rules are most of the work and most of the value. Tying them to one finance app would
   make that work useless to everyone who doesn't run Firefly.
2. **Reach and contributors.** Users of other self-hosted tools (Actual Budget, hledger/ledger/
   beancount, plain spreadsheets) can use and improve the receipt logic if they only need to add
   a small backend. More users → more locale packs and test fixtures → better extraction for all.
3. **No lock-in for the user's own data.** Firefly may change its API, or the user may switch apps.
   Receipts already captured, the merchant rules and the training store must survive that.
4. **A "just store it" mode is useful on its own:** a JSON-Lines/CSV file is the simplest possible
   backend, good for people without a finance app, for exporting, and for debugging.
5. **It keeps the design honest.** Having two real implementations from the start (Firefly +
   JSON-Lines) proves the interface has no hidden Firefly assumptions. A one-implementation
   "abstraction" usually doesn't.
6. **It is cheap now and expensive later.** Introducing the trait before the Firefly code exists
   costs little; extracting it afterwards means touching config, UI, merchant rules and booking at once.

### Non-goals for v1 (but design must keep them possible)
- Server-side OCR (`RemoteOcr` engine) and background jobs
- LLM enrichment (category/description/splits)
- A trained classifier for categories (see Phase 6)
- Web/WASM build
- Split transactions per item category

## 2. Tech stack

| Concern | Choice |
|---|---|
| Language | Rust (stable, edition 2024; nightly only for rustfmt) |
| App UI | Dioxus 0.7 (mobile, webview renderer) |
| Money | `rust_decimal` (never floats) |
| Dates | `jiff` (`civil::DateTime` for receipt-local times, `fmt::strtime` for parsing). Not `chrono`: unmaintained, see RUSTSEC-2026-0543 |
| Serialization | `serde`, `serde_json`, `toml` |
| Regex | `regex` |
| QR decoding (portable) | `rqrr` + `image` |
| Snapshot tests | `insta` |
| Android OCR | Google ML Kit Text Recognition v2 (Latin), via a small Kotlin helper + JNI |
| iOS OCR | Apple Vision `VNRecognizeTextRequest` via `objc2` crates (**VERIFY** `objc2-vision` availability) |
| Desktop OCR (development) | `ocrs` (pure Rust), in the CLI and the app's desktop build; German accuracy matters little there, its errors make useful parsing edge cases |

## 3. Workspace layout

```
zettel-scan/
├── Cargo.toml                  # workspace
├── Cargo.lock                  # committed (`cargo audit` reads it)
├── .pre-commit-config.yaml     # the checks, run by prek
├── rustfmt.toml                # unstable options, so needs nightly rustfmt
├── .devcontainer/              # see its README.md
├── .github/workflows/ci.yml    # the hooks and cargo audit
├── PLAN.md
├── AGENTS.md                   # conventions for agents; CLAUDE.md imports it
├── docs/
│   ├── decisions.md            # ADR-style log of choices + VERIFY outcomes
│   ├── ocr-json.md             # the OcrResult contract (versioned)
│   ├── locale-packs.md         # how to contribute a country pack
│   └── backends.md             # how to write a booking backend
├── crates/
│   ├── zettel-scan-core/           # pure logic, no I/O, no platform deps
│   │   └── src/backends/       # LedgerBackend trait, jsonl/, firefly/
│   ├── zettel-scan-locales/        # locale pack data (TOML) + country QR parsers
│   ├── zettel-scan-qr/             # rqrr-based QR decoding from image bytes (portable)
│   ├── zettel-scan-ocrs/           # ocrs-based OCR of an image into an OcrResult (desktop, dev)
│   └── zettel-scan-cli/            # dev tool: run pipeline on fixture JSON/images, print results
├── app/                        # Dioxus mobile app (Android + iOS)
│   ├── src/
│   │   ├── main.rs
│   │   ├── ui/                 # screens: capture, review, settings, queue
│   │   ├── platform/
│   │   │   ├── mod.rs          # OcrEngine impl selection via cfg(target_os)
│   │   │   ├── android.rs      # JNI calls to Kotlin helper
│   │   │   └── ios.rs          # objc2 calls to Vision
│   │   ├── io.rs               # executes core IoOps (HTTP via reqwest/rustls, files)
│   │   └── storage.rs          # settings (incl. merchant rules), secrets, training store, offline queue
│   └── android-helper/             # Kotlin: MlKitOcr.recognize(path): String (JSON)
└── fixtures/
    ├── receipts/               # <name>.jpg (optional, may be gitignored for privacy)
    ├── ocr/                    # <name>.<engine>.json  (OcrResult)
    └── expected/               # <name>.expected.json  (ground truth)
```

## 4. Core data contracts

### 4.1 `OcrResult` (the engine-agnostic OCR contract; document in `docs/ocr-json.md`)
```rust
pub struct OcrResult {
    pub schema_version: u32,        // start at 1
    pub engine: String,             // "mlkit", "apple-vision", "ocrs", "remote:<name>"
    pub image_width: u32,
    pub image_height: u32,
    pub fragments: Vec<OcrFragment>,
}
pub struct OcrFragment {
    pub text: String,
    pub bbox: BBox,                 // normalized 0.0..=1.0, origin top-left
    pub confidence: Option<f32>,    // 0..1, None if engine doesn't provide it
}
pub struct BBox { pub x: f32, pub y: f32, pub w: f32, pub h: f32 }
```
Engines emit **line- or element-level fragments**; the core rebuilds rows itself.
Apple Vision uses bottom-left origin → convert in the iOS adapter.

### 4.2 Pipeline input / output
```rust
pub struct ReceiptInput {
    pub ocr: OcrResult,
    pub qr_payloads: Vec<String>,   // raw decoded QR strings (may be empty)
    pub captured_at: Option<jiff::civil::DateTime>,  // photo time, fallback only
}

pub struct ParsedReceipt {
    pub merchant: Field<String>,
    pub date: Field<jiff::civil::DateTime>,
    pub total: Field<Decimal>,
    pub currency: String,                 // from locale pack default
    pub payment: Field<PaymentMethod>,
    pub card_last4: Option<String>,
    pub line_items: Vec<LineItem>,        // { text, amount: Option<Decimal> }
    pub vat_breakdown: Vec<VatAmount>,    // from QR when available
    pub category: Field<String>,
    pub description: String,
    pub review_reasons: Vec<ReviewReason>,  // empty => safe to auto-book
}

pub struct Field<T> { pub value: Option<T>, pub source: FieldSource, pub confidence: f32 }
pub enum FieldSource { QrCode, Rule, Ocr, MerchantMap, UserInput, Photo, Enricher(String) }
pub enum PaymentMethod { Cash, DebitCard, CreditCard, Unknown }
```

### 4.3 User configuration (serializable, stored by platform)
```rust
pub struct Config {
    pub backend: BackendConfig,                    // which LedgerBackend + its settings
    pub locale_packs: Vec<String>,                 // e.g. ["at", "de"]
    pub accounts: AccountMapping,                  // PaymentMethod -> AccountRef
    pub card_last4_map: HashMap<String, AccountRef>, // "1234" -> account (overrides method)
    pub merchant_map: Vec<MerchantRule>,           // key -> merchant name, category (see Phase 6)
    pub auto_book: bool,                           // false => always show review screen
    pub tag: String,                               // default "receipt-auto" (ignored if unsupported)
}
pub enum BackendConfig {
    Firefly { base_url: String },                  // token in Keystore/Keychain, never here
    JsonLines { path: String, photo_dir: Option<String> },
}
/// Backend-neutral account reference: backend-specific id plus a display name.
pub struct AccountRef { pub id: String, pub name: String }
```
Secrets (Firefly token, future backend credentials) are **not** in `Config`; platforms store
them in Keystore/Keychain.

### 4.4 Booking backends
The core never builds Firefly-specific things outside the Firefly backend module.
```rust
pub struct BookedReceipt {           // backend-neutral record of what gets booked
    pub date: jiff::civil::DateTime,
    pub amount: Decimal, pub currency: String,
    pub account: AccountRef,
    pub merchant: String,
    pub category: Option<String>,
    pub description: String,
    pub line_items: Vec<LineItem>,
    pub tags: Vec<String>,
    pub source: ReceiptSourceInfo,   // app version, engine id, QR present, etc.
}
pub struct BookingId(pub String);    // opaque, backend-defined

pub struct Capabilities {
    pub attachments: bool,           // can store the photo with the record
    pub categories: CategoryMode,    // Fixed(list from backend) | FreeText | None
    pub accounts: AccountMode,       // FromBackend | FreeText
    pub duplicate_search: bool,
    pub update: bool,                // needed later for async LLM enrichment
    pub tags: bool,
}

pub trait LedgerBackend {
    fn id(&self) -> &str;
    fn capabilities(&self) -> Capabilities;
    fn list_accounts(&self) -> Box<dyn Flow<Output = Vec<AccountRef>>>;
    fn list_categories(&self) -> Box<dyn Flow<Output = Vec<String>>>;
    fn find_duplicates(&self, r: &BookedReceipt) -> Box<dyn Flow<Output = Vec<BookingId>>>;
    fn book(&self, r: &BookedReceipt, photo: Option<BlobRef>) -> Box<dyn Flow<Output = BookingId>>;
    fn update(&self, id: &BookingId, patch: &ReceiptPatch) -> Box<dyn Flow<Output = ()>>;
}

/// Sans-IO step machine: the platform executes each operation and feeds the result back.
pub trait Flow {
    type Output;
    fn next_op(&mut self) -> Option<IoOp>;
    fn handle(&mut self, result: IoResult) -> Result<FlowState<Self::Output>, FlowError>;
}
pub enum IoOp {
    Http(HttpRequest),
    AppendFile { path: String, data: Vec<u8> },
    WriteBlob  { path: String, blob: BlobRef },
    ReadFile   { path: String },
}
```
Methods a backend can't support return a flow that immediately yields an empty result or
`FlowError::Unsupported`; the UI checks `capabilities()` first and hides/adapts features
(e.g. no attachments → offer "save photo to a folder and store its path/link instead").

## 5. Phases

### Phase 0 — Workspace skeleton
- Create the workspace and the crates above (empty libs). The dev container, `rustfmt.toml`, the
  pre-commit hooks and CI (which runs them and `cargo audit`) exist already.
- Root `Cargo.toml`: `resolver = "3"`; `[workspace.package]` with the metadata the crates share
  (version, edition, license, repository); `[workspace.dependencies]` with every dependency's
  version, which members use as `dep.workspace = true`, so that a bump is a single edit.
- `zettel-scan-core` must compile with `#![forbid(unsafe_code)]` and have **no** dependencies on
  networking, async runtimes, or platform crates. Add a CI check (e.g. `cargo tree -p zettel-scan-core`
  must not contain `tokio`, `reqwest`, `hyper`).
- `docs/decisions.md` with the principles from §1.

**Done when:** `prek run --all-files` passes on the empty workspace; the dependency-check script
exists and CI runs it.

### Phase 1 — Data types and row reconstruction
- Implement §4.1/§4.2 types with serde.
- `rows::rebuild(&OcrResult) -> Vec<Row>`: group fragments into rows by vertical overlap of bboxes
  (tolerance relative to median fragment height), sort fragments within a row by x, join with
  spacing. Keep per-row min confidence.
- Detect right-aligned amounts per row: regex for `-?\d{1,5}([.,]\d{2})` at row end
  (configurable decimal separator from locale).
- Unit tests with hand-written `OcrResult` JSON covering: item and price as separate fragments,
  slightly skewed rows, two-column layout.

**Done when:** row tests pass; `zettel-scan-cli rows fixtures/ocr/x.json` prints rebuilt rows.

### Phase 2 — Locale packs
- Format: `crates/zettel-scan-locales/packs/<code>.toml`:
  ```toml
  code = "at"
  currency = "EUR"
  decimal_separator = ","
  date_formats = ["%d.%m.%Y", "%d.%m.%y", "%d.%m.%Y %H:%M"]   # jiff strtime syntax
  total_keywords = ["SUMME", "GESAMT", "ZU ZAHLEN", "TOTAL", "BETRAG"]
  total_exclude = ["ZWISCHENSUMME", "MWST", "NETTO", "GEGEBEN", "RÜCKGELD"]
  [payment]
  cash = ["BAR", "GEGEBEN", "RÜCKGELD", "RETOUR"]
  debit = ["BANKOMAT", "MAESTRO", "DEBIT", "V PAY", "GIROCARD", "NFC BANKOMAT"]
  credit = ["VISA", "MASTERCARD", "MASTER CARD", "AMEX", "AMERICAN EXPRESS", "KREDITKARTE", "DINERS"]
  card_last4_patterns = ['\*{2,}\s?(\d{4})', 'X{4,}\s?(\d{4})']
  ```
- Matching is case-insensitive and tolerant of OCR noise (normalize `0/O`, `1/I/l`, strip umlaut
  variants `Ä/AE`). Write the normalizer as a separate tested function.
- Note: "Debit Mastercard"/"Visa Debit" exist → if both debit and credit keywords hit, prefer
  `card_last4_map`, else return `Unknown` + review reason `AmbiguousPayment`.
- Pack `de` as a second example (girocard/EC-Karte).
- Optional trait for country QR parsers:
  ```rust
  pub trait ReceiptQrParser { fn parse(&self, payload: &str) -> Option<QrReceiptData>; }
  pub struct QrReceiptData { pub datetime: jiff::civil::DateTime, pub total: Decimal,
                             pub vat: Vec<VatAmount>, pub register_id: Option<String> }
  ```

**Done when:** packs load and validate (unknown keys rejected); normalizer + keyword tests pass;
`docs/locale-packs.md` explains how to add a country.

### Phase 3 — Austrian RKSV QR parser
- Payload format (**VERIFY** against the BMF RKSV specification / Detailspezifikation):
  `_R1-AT<n>_<KassenID>_<Belegnummer>_<YYYY-MM-DDThh:mm:ss>_<Betrag-Normal>_<Betrag-Ermäßigt-1>_<Betrag-Ermäßigt-2>_<Betrag-Null>_<Betrag-Besonders>_<Umsatzzähler>_<Zertifikat-Seriennr>_<Sig-Voriger-Beleg>_<Signatur>`
  - amounts use comma decimals; total = sum of the 5 amount fields
  - the encrypted turnover counter may be special values (e.g. for training/cancellation receipts) —
    detect training ("TRA") / storno ("STO") markers if present (**VERIFY**) and flag for review
- KassenID → stable per-shop register id → can be used as a merchant-map key.
- German TSE/DSFinV-K QR (`V0;...`): implement in pack `de` only if spec confirms it contains
  amounts and payment split (**VERIFY**); otherwise skip.
- Tests with synthetic payloads (do not commit real receipts' signatures).

**Done when:** parser tests pass, including malformed payloads returning `None` (never panic).

### Phase 4 — Field extraction pipeline
`pub fn parse(input: &ReceiptInput, cfg: &Config, locales: &LocaleSet, today: Date) -> ParsedReceipt`

Order of precedence per field:
1. **Date:** QR → OCR date regex (prefer dates near top/bottom; reject future dates and dates
   > 1 year old → review) → `captured_at` (with review reason `DateFromPhoto`).
2. **Total:** QR → row matching `total_keywords` (excluding `total_exclude`), take its amount;
   if several, take the largest that also appears near the bottom. Cross-checks:
   - sum of line-item amounts ≈ total (±0.05) → boosts confidence
   - QR total vs OCR total mismatch → use QR, add `TotalMismatch` info
   - OCR-only total with row confidence < threshold → `LowConfidenceTotal` review
3. **Payment:** `card_last4_map` hit → that account; else keyword classes; else `Unknown`
   → review `UnknownPayment`.
4. **Merchant:** merchant_map (by register id, then regex over first ~5 rows) → else first
   non-trivial row (skip addresses/phone/UID patterns like `ATU\d{8}`) → `MerchantGuess` review if
   not mapped.
5. **Line items:** rows between header and total row with a trailing amount, excluding
   VAT/subtotal/deposit rows; keep raw text.
6. **Category:** merchant_map category → none (`NoCategory`, **blocking**: a receipt is never
   booked without a category, also with `auto_book`).
7. **Description:** `"{merchant}: {top 3 item texts, title-cased, abbreviated}"`, max 100 chars.

`review_reasons` split into **blocking** (total/date/account uncertain, category missing) and **info**.

**Done when:** golden tests: for every `fixtures/ocr/*.json` with an `expected/*.json`, the
parsed fields match (use `insta` snapshots for full output). Start with ≥ 5 hand-made fixtures;
the user will add real ones.

### Phase 5 — Receipts from photos on the desktop (`zettel-scan-ocrs`, `zettel-scan-qr`, CLI)
Reads a photo on a desktop, without a phone: to check the extraction on real receipts and to make
fixtures of them before more is built on top.
- `zettel-scan-ocrs`: OCR of an image with `ocrs` into an `OcrResult` (engine `"ocrs"`). Maps
  ocrs's text lines/words and their boxes to `OcrFragment`s (**VERIFY** what granularity and
  confidence ocrs gives). The model files are not committed: the CLI takes their directory
  (`--models`, default a cache dir) and `scripts/fetch-ocrs-models.sh` downloads them (its host
  must be in the dev container's proxy allow-list). Poor German accuracy is acceptable: it is a
  development engine.
- `zettel-scan-qr`: decodes the QR codes of an image with `rqrr` into their payloads.
- `zettel-scan-paddle` (added after measuring ocrs on real photos, see `docs/decisions.md`):
  PaddleOCR's PP-OCRv5 models run by `rten`, the CLI's default engine; the photo is cut to the
  paper and turned upright first. `scripts/fetch-paddle-models.sh` downloads and converts the
  models.
- `zettel-scan-cli ocr <image>` → prints the `OcrResult` JSON (to save as
  `fixtures/ocr/<name>.ocrs.json`).
- `zettel-scan-cli qr <image>` → prints the decoded QR payloads.
- `zettel-scan-cli parse <ocr.json> [--qr <payload>] [--config cfg.toml]` → prints `ParsedReceipt`.
- `zettel-scan-cli scan <image> [--config cfg.toml]` → OCR + QR decoding of the image, then parse;
  prints `ParsedReceipt`.

**Done when:** `scan` on a photo of a receipt prints a `ParsedReceipt`. Tests: the mapping of
ocrs's output to `OcrFragment`s (without models, so the hooks and CI need no download), and
`zettel-scan-qr` decoding a generated QR code.

### Phase 6 — Merchant rules learned from the review screen
Categories come from merchant rules, not from a classifier: most receipts are categorized by their
merchant alone (Billa → groceries), and a user who rarely corrects a category gives a classifier
too little to learn from. Each new merchant costs the user one choice; every later receipt of it
is categorized by the rule.

- **Rule keys:** besides `register_id` and `pattern`, a rule can be keyed by the merchant's **VAT
  id** (`ATU12345678`, `DE123456789`), the same for all stores of a chain. The pipeline extracts
  the VAT id from the receipt's rows (pattern per locale pack) into `ParsedReceipt` and matches
  rules by VAT id → register id → pattern.
- **Learning a rule** (core, pure): `Config::remember_merchant(receipt: &ParsedReceipt, merchant,
  category)` adds a rule, or updates the one that matched, keyed by what identifies the merchant
  best: the VAT id if found, else a pattern made from the merchant row as recognized (escaped,
  whitespace-tolerant). Not the register id: it names one till, so it would miss the chain's
  other stores. The platform stores the changed `Config`.
- **Training store, kept for later:** every booked receipt appends a `TrainingExample { merchant,
  items, category, booked_at }` to a local training store (JSON Lines; the core produces the
  `AppendFile` op, the platform chooses the location). It is backend-independent and costs little;
  it is the data a later LLM enricher (few-shot examples) or classifier would need.
- Not now: item keyword rules (category by item text, for mixed shops), a table of known chains
  shipped with the locale packs (chain → neutral shop type, mapped once to the user's
  categories), and a trained classifier. Each is added only if real receipts show the need.

**Done when:** unit tests: a rule learned from a receipt with a VAT id matches another store's
receipt of the same chain; one learned from a receipt without matches the same merchant row read
with other spacing; updating a matched rule changes it instead of adding one; a golden fixture
matches its rule by VAT id.

### Phase 7 — Booking backends (sans-IO): trait, JSON-Lines, Firefly
Implement §4.4. Order matters: **trait + JSON-Lines first, Firefly second**, so the interface is
shaped by the simple case and Firefly cannot leak into it.

**6a — Shared plumbing**
- I/O types:
  ```rust
  pub struct HttpRequest { pub method: Method, pub path: String,
                           pub headers: Vec<(String,String)>, pub body: Body }
  pub enum Body { None, Json(serde_json::Value), Bytes { content_type: String, data_ref: BlobRef } }
  pub struct HttpResponse { pub status: u16, pub body: Vec<u8> }
  pub enum IoResult { Http(HttpResponse), FileWritten, FileContents(Vec<u8>), Error(String) }
  ```
  `BlobRef` lets the platform supply the image bytes without the core holding them.
- `ParsedReceipt` + user edits → `BookedReceipt` conversion (validates that blocking fields are set).
- A generic test harness: run any `Flow` against a scripted list of `IoResult`s.

**6b — `JsonLinesBackend`** (module `backends::jsonl`)
- `book`: one JSON object per line (`BookedReceipt` + generated `BookingId` (UUID/ULID) + schema
  version) via `AppendFile`; if `photo_dir` is set, `WriteBlob` the photo as `<id>.jpg` and store
  the relative path in the record.
- Capabilities: attachments = `photo_dir.is_some()`, categories = `FreeText`, accounts =
  `FreeText`, duplicate_search = true (reads the file), update = true (append a patch record
  referencing the id; readers apply patches in order), tags = true.
- Also a `zettel-scan-cli export --csv` that turns the JSONL into CSV (spreadsheet users).

**6c — `FireflyBackend`** (module `backends::firefly`)
- `book` flow:
  1. `POST /api/v1/transactions` — type `withdrawal`, `date`, `amount`, `description`,
     `source_id` (asset account), `destination_name` (merchant → expense account auto-created),
     `category_name`, `tags`, `notes` (item list, one per line, plus `parsed-by: zettel-scan vX`).
     **VERIFY** field names against the current Firefly API spec (docs.firefly-iii.org/api).
  2. From the response take the **transaction journal id** → `POST /api/v1/attachments` with
     `filename`, `attachable_type: "TransactionJournal"`, `attachable_id`.
  3. `POST /api/v1/attachments/{id}/upload` with raw image bytes (`application/octet-stream`).
  - On failure after step 1, return a partial result carrying the created `BookingId` so the app
    retries only the attachment.
- `list_accounts` (asset accounts), `list_categories`, `find_duplicates` (search same date +
  amount + merchant → review reason `PossibleDuplicate`), `update` (`PUT /api/v1/transactions/{id}`).
- Capabilities: everything `true`, categories = `Fixed`, accounts = `FromBackend`.

**Rules**
- Nothing outside `backends::firefly` may mention Firefly types, endpoints or ids.
- A CI grep check: the strings `firefly`/`Firefly` may only appear under `backends/firefly`,
  the app's backend-selection code, docs, and tests.
- `docs/backends.md`: how to write a new backend (trait contract, capability semantics, test
  harness usage). Candidate future backends: Actual Budget, hledger/beancount plain-text, Nextcloud
  WebDAV for photos.

**Done when:** both backends pass the same shared contract test suite (book → find_duplicates
finds it → update applies) using scripted I/O; Firefly error paths (401, 422 with message surfaced)
are tested; generated Firefly requests are snapshot-tested.

### Phase 8 — CLI dev tool (`zettel-scan-cli`)
Builds on Phase 5's `ocr`, `qr`, `parse` and `scan`.
- `zettel-scan-cli scan <image> --book --backend <jsonl|firefly> [--dry-run]` → books the parsed
  receipt: the whole flow from a photo.
- `zettel-scan-cli eval fixtures/` → per-field accuracy table across all fixtures and engines
  (this is the engine comparison tool).
- `zettel-scan-cli book --backend <jsonl|firefly> ... --dry-run` prints the I/O operations; without
  `--dry-run` executes them (`reqwest` / `std::fs`, CLI only — keeps core sans-IO). Useful for
  testing against a real Firefly or a local JSONL file.

**Done when:** `eval` runs on fixtures and prints a table; `scan --book --backend jsonl` on a photo
appends the receipt to a JSONL file.

### Phase 9 — Dioxus app shell (platform-independent parts)
- Screens:
  - **Capture:** `<input type="file" accept="image/*" capture="environment">`; downscale to
    ~2000 px long side + JPEG quality ~85 before OCR/upload.
  - **Review:** shows parsed fields with source badges (QR / rule / guess), editable; booking
    button. Skipped automatically if `auto_book` and no blocking review reasons (a receipt
    without category always stops here). The category is a picker of the backend's categories
    (`CategoryMode::Fixed`) or a text field.
    - **Merchant without a rule:** below merchant and category a checkbox, ticked by default,
      "Always use this for {merchant}"; booking saves the rule (`Config::remember_merchant`).
    - **Merchant with a rule, category changed:** a choice "Only this receipt" / "Update the
      rule", both plainly on the screen (nothing on a timer).
  - **Settings:** backend choice (Firefly / JSON-Lines file) with backend-specific fields
    (Firefly: URL + token in secure storage, test connection; JSONL: file + photo folder),
    accounts for cash/debit/credit (picked from the backend if `AccountMode::FromBackend`, typed
    otherwise), card last-4 mapping, locale packs, auto-book toggle, OCR engine choice.
    **Merchants:** the list of merchant rules, to rename, change the category or delete.
  - The UI reads `capabilities()` and adapts: hide attachments/tags/duplicate warnings when
    unsupported; category picker vs free-text field.
  - **Queue:** pending/failed uploads (offline queue) with retry.
- `OcrEngine` trait in the app:
  ```rust
  #[async_trait(?Send)]
  pub trait OcrEngine { fn id(&self) -> &str; async fn recognize(&self, image_path: &Path) -> Result<OcrResult>; }
  pub trait QrEngine  { fn decode(&self, image: &[u8]) -> Vec<String>; }
  ```
  Default `QrEngine` = `zettel-scan-qr` (rqrr). Engines are registered in a list so later
  `RemoteOcr` slots in without UI changes.
- `io.rs` executes core `IoOp`s: HTTP with `reqwest` + `rustls`, files in app storage.
- Every booked receipt is appended to the local training store (Phase 6).
- On desktop builds (`dx serve --platform desktop`) use a **`FixtureOcr`** engine that loads JSON
  from `fixtures/ocr/` — lets the UI be developed without a phone — and the `ocrs` engine
  (`zettel-scan-ocrs`) for real photos.

**Done when:** desktop build runs the full flow end-to-end using `FixtureOcr`, once with the
JSONL backend and once against a real or demo Firefly instance.

### Phase 10 — Android adapter (ML Kit)
- `app/android-helper`: Kotlin object `MlKitOcr` with
  `@JvmStatic fun recognize(context: Context, path: String): String` → runs ML Kit Text
  Recognition v2 (bundled Latin model, i.e. on-device, no download at runtime; **VERIFY** bundled vs
  Play-Services-delivered variant and prefer bundled for privacy/offline), returns `OcrResult` JSON
  (normalize bboxes by image size; emit line-level fragments with confidence where available).
  Blocks on the ML Kit Task via `Tasks.await` on a background thread.
- Integrate into the Dioxus-generated Gradle project (dependency + helper sources). Document the
  exact steps in `docs/android.md`; script it if `dx` regenerates the project (**VERIFY** how
  Dioxus 0.7 supports custom Gradle dependencies/sources).
- `platform/android.rs`: call via `jni` crate (get JavaVM/Activity from Dioxus/ndk-context), run off the
  UI thread, parse JSON into `OcrResult`.
- Permissions: camera handled by the webview file input; no network permission needed beyond
  the user's backend (Firefly) access.

**Done when:** on a real Android device, a photo of a receipt produces an `OcrResult`, gets
parsed, and books a transaction with attachment. Save the produced JSON as a new fixture
(`<name>.mlkit.json`) — every device test should grow the fixture set.

### Phase 11 — iOS adapter (Apple Vision)
- `platform/ios.rs`: `VNRecognizeTextRequest` with `recognitionLevel = accurate`,
  `recognitionLanguages = ["de-DE","en-US"]`, `usesLanguageCorrection = false` (corrections hurt
  prices/abbreviations — test both). Convert bottom-left normalized boxes to top-left.
- Use `objc2` framework crates if Vision bindings exist; otherwise a tiny Swift helper with a
  C ABI (`@_cdecl`) returning JSON — same pattern as Android. Document in `docs/ios.md`.
- Requires macOS + Xcode; keep the crate compiling on Linux via `cfg(target_os = "ios")`.

**Done when:** same as Phase 10, on an iPhone; fixtures saved as `<name>.apple-vision.json`.

### Phase 12 — Hardening
- Offline queue persistence and retry with backoff.
- Error UX: backend error messages shown verbatim (e.g. Firefly 422); auth errors → settings.
- `zettel-scan-cli eval` over all collected fixtures; record per-engine accuracy in `docs/decisions.md`.
- README with privacy statement (on-device ML Kit/Vision are closed-source but local; no data
  leaves the device except to the backend the user configured).

## 6. Extension points to keep open (do NOT implement in v1)

- **RemoteOcr engine:** implements `OcrEngine` by POSTing the (downscaled) image to the user's
  server and receiving `OcrResult` JSON. Requires auth token. Because the contract is JSON,
  the server can run PaddleOCR / GLM-OCR (via Ollama) behind a thin adapter.
- **Server-side pipeline:** `zettel-scan-core` is pure; a future `zettel-scan-server` crate (axum) can run
  `parse` + any `LedgerBackend` flow itself with its own I/O executor.
- **Enricher trait (LLM):**
  ```rust
  pub trait Enricher { fn request(&self, r: &ParsedReceipt, rows: &[Row]) -> EnrichRequest;
                       fn apply(&self, r: &mut ParsedReceipt, resp: EnrichResponse); }
  ```
  Results come with `FieldSource::Enricher(name)`. Flow for slow enrichers: book immediately with
  deterministic fields, then call `LedgerBackend::update` when the enrichment job finishes
  (backends without `update` capability just keep the first version).
- **Split transactions** by per-item category (needs item-level categories: item rules or an LLM).
- **WASM/web build** of the app with an open-source OCR engine.
- **More backends:** Actual Budget, hledger/beancount plain-text journals, Nextcloud WebDAV as a
  photo store for backends without attachments (record stores the link).

Keep these possible by: never putting I/O in core, versioning `OcrResult`, keeping engine
selection data-driven, and keeping `FieldSource` open-ended.

## 7. Open questions for the user
1. Firefly version in use (affects API fields)?
2. Exact asset accounts for cash / debit / credit, and last-4 digits of cards (for the map)?
3. Should v1 auto-book without review, or always show the review screen first?
4. Preferred tag name (default `receipt-auto`)?
5. Where should the JSON-Lines file and photo folder live by default on the phone (app storage vs. a user-visible folder)?
