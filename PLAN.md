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

- **total**, **date** (from the receipt's QR code where there is one, else read by an LLM from
  the OCR text and checked against it; uncertain → review)
- **source account** chosen by payment method (cash / debit card ("Bankomatkarte") / credit card)
- **merchant** (in Firefly: expense account)
- **category** (merchant rules, learned from the user's choices on the review screen; the LLM may
  suggest one, which always goes to review)
- **description** (merchant + short item summary)
- the **receipt photo attached** to the transaction (Firefly attachments API; file path for JSONL)

**The workflow is asynchronous:** the app only takes the photo and uploads it to the user's own
`zettel-scan` server. The server reads it (QR code, OCR, LLM; this takes from seconds to minutes
on a CPU), books it if nothing is doubtful, and notifies the user; a receipt with anything
doubtful waits on a review list instead. The user sees a summary and can edit any receipt later.

### Principles
- **Privacy:** by default no third-party services: OCR and the LLM run on the user's own server
  (open-source engines and models; no GPU required). The user may point the LLM at any endpoint,
  also a hosted one (a company's, a provider's); that is discouraged, and the app says what it
  sends there (§4.5). Photos never leave the user's server.
- **Generic core, thin platform layers.** All logic lives in a pure Rust library.
- **Sans-IO core:** the core never does network or file I/O. It returns *descriptions* of HTTP
  requests and consumes responses. Platforms execute them.
- **Swappable engines:** OCR (`OcrResult` JSON), QR decoding, the LLM (any OpenAI-compatible chat
  API) and booking backends are pluggable.
- **The LLM extracts, deterministic code checks:** no hand-written extraction rules per shop or
  country. QR codes stay the exact source for date and total; the LLM's values are checked against
  the OCR text, the QR code and each other, and a failed check flags the field for review.
- **Reliable over clever:** if a safety-critical field (total, date, account) is uncertain,
  flag for review instead of guessing.
- **Backend-agnostic booking:** Firefly III is the *first* destination, not a built-in assumption.
  The core talks to a `LedgerBackend` trait (§4.4); Firefly is one implementation, a JSON-Lines
  file is the second.

### Why the booking backend must be swappable
1. **The hard part is reading receipts, not storing them.** OCR, QR parsing, the extraction and the
   merchant rules are most of the work and most of the value. Tying them to one finance app would
   make that work useless to everyone who doesn't run Firefly.
2. **Reach and contributors.** Users of other self-hosted tools (Actual Budget, hledger/ledger/
   beancount, plain spreadsheets) can use and improve the receipt logic if they only need to add
   a small backend. More users → more test fixtures → better extraction for all.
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
- A trained classifier for categories (see Phase 9)
- Split transactions per item category
- Extraction without the server (offline on the phone): captures wait in the upload queue instead

## 2. Tech stack

| Concern | Choice |
|---|---|
| Language | Rust (stable, edition 2024; nightly only for rustfmt) |
| App UI | Dioxus 0.7: a web app served by the server first; native Android/iOS builds later |
| Server | `axum` (**VERIFY** at Phase 8), a job queue, the core's flows executed with `reqwest` |
| LLM | any OpenAI-compatible chat API (§4.5): llama.cpp's server, Ollama, vLLM, LM Studio, LocalAI, or a hosted one; default: a small model (3–8B) on the user's server, CPU only |
| Money | `rust_decimal` (never floats) |
| Dates | `jiff` (`civil::DateTime` for receipt-local times, `fmt::strtime` for parsing). Not `chrono`: unmaintained, see RUSTSEC-2026-0543 |
| Serialization | `serde`, `serde_json`, `toml` |
| Regex | `regex` |
| QR decoding | `rqrr` + `image` on the server; later the phone's document scanner image |
| OCR | PaddleOCR's PP-OCRv5 models run by `rten` (`zettel-scan-paddle`), on the server and in the CLI |
| Capture on phones (later) | the platforms' document scanners (ML Kit Document Scanner, VisionKit): auto capture, cropped and straightened |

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
│   ├── llm.md                  # reading receipts with an LLM
│   └── backends.md             # how to write a booking backend
├── crates/
│   ├── zettel-scan-core/           # pure logic, no I/O, no platform deps; country QR parsers
│   │   └── src/backends/       # LedgerBackend trait, jsonl/, firefly/
│   ├── zettel-scan-qr/             # rqrr-based QR decoding from image bytes (portable)
│   ├── zettel-scan-paddle/         # PaddleOCR (rten): an image into an OcrResult
│   ├── zettel-scan-server/         # axum: uploads, job queue, booking, review list API, notifications
│   └── zettel-scan-cli/            # dev tool: photo → OCR → LLM → checks, eval, booking
├── app/                        # Dioxus app: web first (served by the server), native later
│   └── src/
│       ├── main.rs
│       └── ui/                 # screens: capture, receipts (review list), review, settings
└── fixtures/
    ├── receipts/               # <name>.jpg (optional, may be gitignored for privacy)
    ├── ocr/                    # <name>.<engine>.json  (OcrResult)
    ├── llm/                    # <name>.<model>.json   (an LLM's recorded answer, for tests)
    └── expected/               # <name>.expected.json  (ground truth)
```

## 4. Core data contracts

### 4.1 `OcrResult` (the engine-agnostic OCR contract; document in `docs/ocr-json.md`)
```rust
pub struct OcrResult {
    pub schema_version: u32,        // start at 1
    pub engine: String,             // "paddle", "synthetic", ...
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
    pub currency: String,                 // the QR code's or the LLM's
    pub payment: Field<PaymentMethod>,
    pub card_last4: Option<String>,
    pub line_items: Vec<LineItem>,        // { text, amount: Option<Decimal> }
    pub vat_breakdown: Vec<VatAmount>,    // from QR when available
    pub category: Field<String>,
    pub description: String,
    pub review_reasons: Vec<ReviewReason>,  // empty => safe to auto-book
}

pub struct Field<T> { pub value: Option<T>, pub source: FieldSource, pub confidence: f32 }
pub enum FieldSource { QrCode, Rule, Ocr, Llm, MerchantMap, UserInput, Photo }
pub enum PaymentMethod { Cash, DebitCard, CreditCard, Unknown }
```

### 4.3 User configuration (serializable, stored by platform)
```rust
pub struct Config {
    pub backend: BackendConfig,                    // which LedgerBackend + its settings
    pub llm: LlmConfig,                            // see §4.5 (API key in secret storage)
    pub accounts: AccountMapping,                  // PaymentMethod -> AccountRef
    pub card_last4_map: HashMap<String, AccountRef>, // "1234" -> account (overrides method)
    pub merchant_map: Vec<MerchantRule>,           // key -> merchant name, category (see Phase 9)
    pub auto_book: bool,                           // false => every receipt waits for review
    pub tag: String,                               // default "receipt-auto" (ignored if unsupported)
}
pub enum BackendConfig {
    Firefly { base_url: String },                  // token in the server's secret storage, never here
    JsonLines { path: String, photo_dir: Option<String> },
}
/// Backend-neutral account reference: backend-specific id plus a display name.
pub struct AccountRef { pub id: String, pub name: String }
```
Secrets (Firefly token, LLM API key, future backend credentials) are **not** in `Config`; the
server keeps them in its own secret storage.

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
    pub update: bool,                // edits of booked receipts from the review list
    pub tags: bool,
}

pub trait LedgerBackend {
    fn id(&self) -> &str;
    fn capabilities(&self) -> Capabilities;
    fn list_accounts(&self) -> Flow<Vec<AccountRef>>;
    fn list_categories(&self) -> Flow<Vec<String>>;
    fn find_duplicates(&self, r: &BookedReceipt) -> Flow<Vec<BookingId>>;
    fn book(&self, r: &BookedReceipt, photo: Option<BlobRef>) -> Flow<BookingId>;
    fn update(&self, id: &BookingId, patch: &ReceiptPatch) -> Flow<()>;
}

/// Sans-IO flow (module `flow`): the platform performs each operation and resumes the flow
/// with its result. A flow can only be resumed after it asked, and only once.
pub enum Flow<T> {
    Io(IoOp, Next<T>),      // Next::resume(IoResult) -> Flow<T>
    Done(T),
    Failed(FlowError),
}
pub enum IoOp {
    ReadFile   { path: String },
    AppendFile { path: String, data: Vec<u8> },
    WriteBlob  { path: String, blob: BlobRef },
    Http(HttpRequest),      // body: none, JSON or a blob
}
```
Methods a backend can't support return a flow that immediately yields an empty result or
`FlowError::Unsupported`; the UI checks `capabilities()` first and hides/adapts features
(e.g. no attachments → offer "save photo to a folder and store its path/link instead").

### 4.5 LLM endpoint
The LLM is any server speaking the OpenAI chat completions API (`POST {base_url}/chat/completions`);
nothing in the code depends on a particular model or server. A user who already runs a model for
other things points zettel-scan at it.
```rust
pub struct LlmConfig {
    pub base_url: String,             // e.g. "http://localhost:8080/v1", "http://ollama:11434/v1"
    pub model: String,                // sent as `model`; ignored by single-model servers
    pub output: OutputMode,           // how the answer's JSON shape is enforced
    pub temperature: Option<Decimal>, // None: the model's default (Qwen repeats itself at 0)
    pub reasoning_effort: String,     // default "none": no thinking (minutes per receipt on a CPU)
    pub image_megapixels: f32,        // the photo sent with the text, scaled down; 0: none; default 1
    pub max_input_chars: Option<u32>, // OCR rows beyond this are cut (small context windows)
    pub timeout_secs: u32,            // for the reply to start, then for each streamed piece
    pub prompt: Option<String>,       // overrides the built-in instruction (per model tuning)
    pub hosted: bool,                 // the user confirmed that receipt text (and photo) leaves the server
}
pub enum OutputMode {
    JsonSchema, // `response_format: {type: "json_schema", json_schema: ..}` (llama.cpp, vLLM, Ollama, OpenAI)
    JsonObject, // `response_format: {type: "json_object"}`, the schema in the prompt only
    Prompt,     // no `response_format`; the schema in the prompt, the JSON taken from the reply text
}
```
- **The schema is always in the prompt too**, and the answer is always validated against it
  (`serde` with `deny_unknown_fields` relaxed to ignoring extra fields). An answer that does not
  parse is not an error of the receipt: it waits for review with the reason `LlmAnswerInvalid`
  and the raw reply kept for debugging. The default mode is `JsonSchema`; a "test connection"
  button in the settings (and `zettel-scan-cli llm-check`) sends a tiny request in each mode and
  proposes the strongest that works.
- **What is sent:** the OCR text (rebuilt rows), the receipt's photo (cut to the paper, upright,
  at most `image_megapixels`, by default 1) and the user's category names. Never the QR code's
  signature, account names or tokens. The photo makes the model's answer better (on the private
  receipts every merchant, date, time and total right, `docs/decisions.md`); the checks still
  compare with the OCR text.
- **Hosted endpoints:** a `base_url` whose host is not a private address (loopback, RFC 1918,
  `.local`, a Tailscale/WireGuard range) needs `hosted: true`, set by the user after a warning
  that receipt text (shops, purchases, card digits) is sent to that provider. Without it, the
  server refuses to call the endpoint. A hosted endpoint gets no photo unless the user turns it
  on separately (a photo can show more than the receipt: hands, the table, other papers).
- **API key** (`Authorization: Bearer ..`) optional, in the server's secret storage.
- **Other APIs** (not OpenAI-compatible) would be a second request builder beside this one; the
  checks after it do not change. Not planned for v1: every common local server speaks this API.
- **Recorded answers** are keyed by model: `fixtures/llm/<name>.<model>.json`; `eval --llm-model`
  compares models, prompts and output modes on the same fixtures.

## 5. Phases

Phases 0–6 are done. Phases 2 and 4 (locale packs, rule-based extraction) and `zettel-scan-ocrs`
were replaced by the LLM in Phase 6; their text stays below as the record of what was built.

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

### Phase 6 — Extraction by an LLM
Hand-written extraction rules need a new rule for every new layout and OCR quirk. An LLM reads
the OCR text instead; deterministic code checks what it returns. See `docs/decisions.md`.

**6a — Developer workflow first (done):** `zettel-scan-cli scan <photo> --llm-model ..` and
`llm <ocr.json>` print the OCR rows, the LLM's answer and the rules' result with each step's time
and tokens; `llm-check` probes an endpoint's output modes (`docs/llm.md`). Measured on 17 photos
(`docs/decisions.md`, 2026-12-11 and 2026-12-12):
- qwen3.5 4b and 9b beat the rules on merchant, date, time and total; **9b is the default**
  (fewer errors; ~1 min per receipt on a laptop CPU is fine asynchronously).
- **Thinking off** (`reasoning_effort: none`; with it 26–65 minutes per receipt on a laptop CPU,
  fixing about what the photo fixes), **items off** (a few words' summary instead; items cost ~4×
  the time).
- **The photo with the text** (by default, 1 megapixel): every merchant, date, time and total of
  the 17 photos right, the three wrong payments to review, at ~2 instead of ~1 minute per receipt.
- **One universal request, no language selection, no country step:** an English instruction
  without words of any language; the country's hints (date order, payment words) did not help.

**6b — Checks and the new pipeline:** `extract(input, answer, config, today) -> ParsedReceipt`
combines the QR codes, the LLM's answer and the user's rules (`FieldSource::Llm`):
- **Date:** the QR code's, else the LLM's; review if it is printed nowhere on the receipt (day and
  month in any common order and separator) or implausible (future, more than a year old).
- **Total:** the QR code's (a differing LLM total is noted), else the LLM's; review if it is
  printed nowhere, or if amount handed over less change is not the total. Without a total, the
  amount handed over less the change, always to review.
- **Payment:** the user's card (by its last four digits, if printed) decides; else the QR code;
  else the LLM's; else cash if change was given back; else unknown (review).
- **Merchant:** a merchant rule (register id, pattern), else the LLM's (noted as a guess).
- **Category:** a merchant rule's; else the LLM's suggestion, always to review.
- **Description:** the merchant and the LLM's summary (or items).
- `eval` scores recorded answers (`fixtures/private/llm/<name>.<model>.json`, written by
  `llm --record`) through `extract`, per field: **right**, **wrong but sent to review**, or
  **wrong and booked**; the last must stay at zero. Unit tests use answers built in code; no test
  calls an LLM.
- **Streaming** (`stream: true`, done): a thinking model sends nothing for minutes, which
  proxies cut off; streamed, the connection carries data all along, and the UI can show how far
  the model got. A reply the server cut off at its token limit is an error of its own.

**6c — Remove the rules (done):** `extract` with 9b books no wrong date, total or payment, so
the rule extraction is deleted (total selection, items, payment keywords, merchant guess, keyword
normalization), with the locale packs, `Config::locale_packs` (replaced by `Config::currency`,
for receipts that name none), the country hints and `zettel-scan-ocrs`. The country QR parsers
moved into the core (`qr::PARSERS`); all are tried, since a payload's format tells its country.

**Done when:** `scan <photo>` prints the LLM's extraction with its checks; `eval` scores it with
no wrong and booked field on the private fixtures (results in `docs/decisions.md`); the rule
extraction is removed.

### Phase 7 — Booking backends (sans-IO): trait, JSON-Lines, Firefly
Implement §4.4. Order matters: **trait + JSON-Lines first, Firefly second**, so the interface is
shaped by the simple case and Firefly cannot leak into it. With automatic booking on the server,
`find_duplicates` is part of the check before booking.

**7a — Shared plumbing (done)**: `flow` (above), `BookedReceipt::new` (a parsed receipt plus
`ReceiptEdits`; the account by card, else by payment method from `Config::accounts`), a scripted
test harness and the shared contract suite (`docs/backends.md`). HTTP joined `IoOp` with 7c:
- I/O types, as planned (HTTP with 7c; `HttpRequest` keeps an absolute `url`):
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

**7b — `JsonLinesBackend`** (module `backends::jsonl`) **(done)**. The booking id is the
platform's receipt id (the core has no id generator); `list_categories` gives the categories used
so far, for the LLM to choose from.
- `book`: one JSON object per line (`BookedReceipt` + generated `BookingId` (UUID/ULID) + schema
  version) via `AppendFile`; if `photo_dir` is set, `WriteBlob` the photo as `<id>.jpg` and store
  the relative path in the record.
- Capabilities: attachments = `photo_dir.is_some()`, categories = `FreeText`, accounts =
  `FreeText`, duplicate_search = true (reads the file), update = true (append a patch record
  referencing the id; readers apply patches in order), tags = true.
- Also `zettel-scan-cli export <file>` (done), which prints the JSONL as CSV (spreadsheet users).

**7c — `FireflyBackend`** (module `backends::firefly`) **(done**, checked against the API spec of
6.7.8; see `docs/backends.md`. Categories are `FreeText`: Firefly creates a category named in a
transaction. The booking id is the transaction's id; `update` reads its journal id first.**)**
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

**CLI**
- `scan <photo> --book [--dry-run] [--confirm]` (done): the whole flow from a photo to the
  backend configured in `[backend]`; `--dry-run` prints the writes (for Firefly the first request
  that writes). With `--book` the LLM chooses among the backend's categories. `backend` lists the
  backend's accounts and categories. A receipt not booked stays pending (saved with its photo);
  `book <id>` books it as reviewed, without running OCR or the LLM again. A receipt that needs
  review is booked only with `--confirm` (and `--merchant`/`--category` to correct).

**Done when:** both backends pass the same shared contract test suite (book → find_duplicates
finds it → update applies) using scripted I/O; Firefly error paths (401, 422 with message surfaced)
are tested; generated Firefly requests are snapshot-tested; `scan --book --backend jsonl` on a
photo appends the receipt to a JSONL file.

### Phase 8 — Server (`zettel-scan-server`)
- **Upload:** `POST` a photo (authenticated by a token); answers at once with a receipt id.
- **Job queue** (persistent, survives restarts): QR decoding, OCR, LLM, checks, rules, duplicate
  check; then, if `auto_book` and no blocking review reason, booking with the photo attached;
  else the receipt waits on the review list.
- **Review list API:** the receipts with their state (queued, processing, booked, needs review,
  failed), fields and review reasons; edit a receipt (booked ones through `LedgerBackend::update`),
  confirm one waiting for review, retry a failed one.
- **Notifications** when a receipt is booked or needs review: ntfy (self-hostable; one HTTP
  request) first, behind a small trait so that others (e-mail, push) can follow.
- Config and secrets (Firefly token, LLM key) on the server; the CLI's flows reused.

**Done when:** a photo uploaded with `curl` is booked into a JSONL file (and a test Firefly) and a
notification is sent; a doubtful one appears on the review list and is booked once confirmed.

### Phase 9 — Merchant rules learned from the review screen
Categories come from merchant rules, not from a classifier: most receipts are categorized by their
merchant alone (Billa → groceries), and a user who rarely corrects a category gives a classifier
too little to learn from. Each new merchant costs the user one choice; every later receipt of it
is categorized by the rule. The LLM's suggested category saves picking but never books on its own.

- **Rule keys:** a rule can be keyed by the merchant's **VAT id** (`ATU12345678`, `DE123456789`),
  the same for all stores of a chain, by the QR code's register id, or by the merchant name the
  LLM read (normalized). Matched in that order.
- **Learning a rule** (core, pure): `Config::remember_merchant(receipt: &ParsedReceipt, merchant,
  category)` adds a rule, or updates the one that matched, keyed by what identifies the merchant
  best: the VAT id if found, else the LLM's merchant name.
- **Training store, kept for later:** every booked receipt appends a `TrainingExample { merchant,
  items, category, booked_at }` to a training store on the server (JSON Lines). It is the data
  few-shot examples for the LLM or a classifier would need.

**Done when:** unit tests: a rule learned from a receipt with a VAT id matches another store's
receipt of the same chain; one learned from a receipt without matches the same merchant read with
other spacing or case; updating a matched rule changes it instead of adding one.

### Phase 10 — Web app (Dioxus, served by the server)
- Screens:
  - **Capture:** `<input type="file" accept="image/*" capture="environment">`, downscaled to
    ~2000 px long side + JPEG quality ~85, uploaded; done in seconds. Uploads that fail wait in a
    local queue (browser storage) and are retried.
  - **Receipts:** the review list, newest first: a summary per receipt (merchant, total, category,
    state), those needing review on top. Nothing disappears on a timer.
  - **Review:** the fields with source badges (QR / LLM / rule), editable, the photo beside them;
    booking or saving the edit.
    - **Merchant without a rule:** below merchant and category a checkbox, ticked by default,
      "Always use this for {merchant}"; booking saves the rule (`Config::remember_merchant`).
    - **Merchant with a rule, category changed:** a choice "Only this receipt" / "Update the
      rule", both plainly on the screen (nothing on a timer).
  - **Settings:** backend (Firefly URL + token, test connection; JSONL file + photo folder),
    accounts for cash/debit/credit (from the backend if `AccountMode::FromBackend`), card last-4
    mapping, LLM endpoint (URL, model, output mode with "test connection"; a hosted
    endpoint only after the warning of §4.5), notifications, auto-book toggle. **Merchants:**
    the list of merchant rules, to rename, change the category or delete.
  - The UI reads `capabilities()` and adapts: hide attachments/tags/duplicate warnings when
    unsupported; category picker vs free-text field.

**Done when:** on a phone's browser, a photo is taken and uploaded, its notification arrives, and
the receipt can be reviewed and edited in the list.

### Phase 11 — Native capture (Android, iOS)
Only the capture changes; everything else stays the web app's.
- The platforms' document scanners: ML Kit Document Scanner (Android; needs Google Play services,
  **VERIFY**) and VisionKit's document camera (iOS): automatic capture, cropped and straightened.
  QR codes are decoded from the scanned image, which is far easier than from a raw photo.
- A live QR scan before the photo only if QR codes are still often missed.

**Done when:** on a real device, a receipt is scanned, uploaded and booked; its QR code is read
from the scanned image.

### Phase 12 — Hardening
- Upload queue persistence and retry with backoff, on the phone and on the server.
- Error UX: backend error messages shown verbatim (e.g. Firefly 422); auth errors → settings.
- `zettel-scan-cli eval` over all collected fixtures; record per-model accuracy in `docs/decisions.md`.
- README with a privacy statement (photos, OCR and the LLM stay on the user's server).

## 6. Extension points to keep open (do NOT implement in v1)

- **Split transactions** by per-item category (the LLM can categorize items).
- **Few-shot examples** for the LLM from the training store (the user's own booked receipts).
- **Offline extraction on the phone** (a small on-device model) for users without a server.
- **More backends:** Actual Budget, hledger/beancount plain-text journals, Nextcloud WebDAV as a
  photo store for backends without attachments (record stores the link).
- **Other LLM APIs** than OpenAI-compatible ones, as a second request builder (§4.5).

Keep these possible by: never putting I/O in core, versioning `OcrResult`, keeping engine and
model selection data-driven, and keeping `FieldSource` open-ended.

## 7. Open questions for the user
1. ~~Firefly version~~: 6.7.17.
2. ~~Asset accounts and cards~~: answered (kept in the user's configuration, not here).
3. ~~Auto-book?~~ Start with review: `auto_book` off.
4. ~~Tag~~: `receipt-auto`.
5. Where should the JSON-Lines file and photo folder live by default on the server?
6. The server's CPU and RAM (decide the LLM's size)?
7. Notifications: a self-hosted ntfy, the public ntfy.sh, or something else?
