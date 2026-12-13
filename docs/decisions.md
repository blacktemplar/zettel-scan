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

- **Core dependencies:** `serde`, `rust_decimal`, `jiff`, `regex` (approved by the user);
  `serde_json` only as a dev-dependency. `jiff` without its default features: those read the
  system's time zone database (I/O), and receipts need only civil (time-zone-less) date-times.
- **The trailing amount is a regex,** compiled once per decimal separator in a `LazyLock` with
  `expect()`: the user allowed `expect()` on regexes from literal patterns that a test runs (now
  in `AGENTS.md`), since handling an error that cannot happen would only burden callers.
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

## 2026-12-10: Locale packs (Phase 2)

- **The pack type lives in the core, the pack files in `zettel-scan-locales`.** The pipeline
  (Phase 4) works with `LocalePack`, so `zettel_scan_core::locale` defines it; it deserializes from
  any serde format through a private raw struct (`#[serde(try_from)]`), so an invalid pack cannot
  exist and the core needs no TOML parser. `zettel-scan-locales` embeds `packs/*.toml` and parses
  them with `toml` (new dependency there, with `thiserror`).
- **Validation on load:** unknown keys rejected (`deny_unknown_fields`, also in `[payment]`), all
  keys required; code two lowercase letters, currency three uppercase letters; at least one date
  format and one total keyword; each date format must print a probe date-time and read its date
  back with `jiff`'s strtime (so a format lacking the year or needing a time zone fails); card
  patterns must compile and have a capture group.
- **`PackError` has a hand-written `Display`** rather than `thiserror`, as `UnsupportedSchemaVersion`
  does, so that the core gains no dependency.
- **Normalizer** (`NormalizedText`): uppercase (so `ß` → `SS`); `Ä`/`AE`/`A` folded to `A` (likewise
  `Ö`, `Ü`), so the umlaut, its spelling and an umlaut whose dots OCR lost all match; `0` → `O`,
  `1`/`L` → `I` (`L` because uppercasing makes `l` one); anything not alphanumeric separates words.
  The folding is used for matching only.
- **Keywords match whole words** (a sequence of words for multi-word keywords), not substrings:
  `BAR` must not match `BARILLA`. Consequence: compounds (`GESAMTSUMME`) are listed on their own;
  `ZWISCHENSUMME` in `total_exclude` is then redundant but harmless. Letter-spaced labels
  (`S U M M E`) don't match yet; to be handled if real receipts need it.
- **Payment keywords:** card keywords win over cash keywords, since Austrian card receipts print
  `GEGEBEN BANKOMAT` or `RÜCKGELD 0,00`; debit and credit together (`Debit Mastercard`,
  `Visa Debit`) are `Ambiguous`, as the plan says (Phase 4 then prefers `card_last4_map`, else
  `Unknown` + `AmbiguousPayment`). The result is `PaymentMatch { NotFound, Found(PaymentClass),
  Ambiguous }`, so "found: unknown" cannot be expressed.
- **Card patterns** run on the recognized text, not the normalized one (normalizing folds `0` and
  `1`), case-insensitively; a match counts only if its first participating group is exactly four
  ASCII digits.
- **`DateFormat::parse_prefix`** reads a date at the start of a text and refuses one followed by a
  digit (`%d.%m.%y` would read `10.12.2026` as `10.12.20`). Whether a format has a time is
  decided by its hour, since `jiff` fills a missing time with midnight. Packs list formats with a
  time first.
- **Packs:** `at` as in the plan plus `GESAMTSUMME`, `UST`, `BARZAHLUNG`, `BANKOMATKARTE`, `VPAY`
  and the date format with seconds; `de` with `GIROCARD`, `EC KARTE`, `EC CASH`,
  `ELECTRONIC CASH`, `GESAMTBETRAG` and `ENDSUMME`. Both are starting points for real receipts to
  refine.
- **`ReceiptQrParser` / `QrReceiptData`** are in `zettel_scan_core::qr`, as in the plan; how the
  pipeline is given the parsers (Phase 4's `LocaleSet`) is left to Phases 3 and 4.

## 2026-12-10: Receipt QR codes (Phase 3)

- **VERIFY, RKSV layout** (Anlage zur RKSV; BMF "Festlegungen zu Detailfragen der RKSV" V1.2):
  `_<Algorithmuskennzeichen>_<Kassen-ID>_<Belegnummer>_<Beleg-Datum-Uhrzeit>_<Betrag-Satz-Normal>_<Betrag-Satz-Ermaessigt-1>_<Betrag-Satz-Ermaessigt-2>_<Betrag-Satz-Null>_<Betrag-Satz-Besonders>_<Stand-Umsatz-Zaehler-AES256-ICM>_<Zertifikat-Seriennummer>_<Sig-Voriger-Beleg>_<Signaturwert>`,
  as the plan says. The identifier is `R1-AT<n>` (`AT0` closed systems, `AT1`… trust service
  providers). Amounts have a comma and two decimals, `0,00` for an unused rate, and are negative on
  a storno. The turnover counter field holds Base64 `TRA` (`VFJB`) on a training receipt and
  Base64 `STO` (`U1RP`) on a storno: both confirmed.
- **VERIFY, RKSV rates: the amount fields are rate slots, not rates.** Nominally Normal 20 %,
  Ermäßigt-1 10 %, Ermäßigt-2 13 %, Null 0 %, Besonders 19 %. But the BMF let registers book the
  COVID rate of 5 % (2020-07-01 to 2021-12-31) into Null, Besonders, Ermäßigt-1 or the item's old
  field, and since 2026-07-01 the 4.9 % food rate goes into Besonders together with the 19 % sales
  (BMF notice of 2026-03-13 in `BMF-RKSV-Technik/at-registrierkassen-mustercode`). Hence
  **`VatAmount::rate` became `Option<Decimal>`**: the parser gives the nominal rate only where the
  slot is unambiguous for the receipt's date, `None` otherwise.
- **`QrReceiptData` gained `kind`** (`Sale`, `Training`, `Cancellation`; Phase 4 flags the latter
  two for review) **and `payments`** (cash/non-cash amounts, which the German code has; empty for
  RKSV). Only non-zero amounts go into `vat`.
- **The parsers live in `zettel_scan_locales::qr`** (`RksvParser`, …), and
  `qr::parser(code)` gives a built-in locale's parser; how Phase 4's `LocaleSet` holds them is left
  to Phase 4. `zettel-scan-locales` now depends on `jiff` and `rust_decimal`.
- **The RKSV parser is strict:** exactly 13 fields after a leading `_` (so a `_` inside the
  register id makes the code invalid, as the spec forbids it); identifier `R1-AT<digits>`;
  date-time exactly `YYYY-MM-DDThh:mm:ss`; amounts exactly `-?digits,dd`; register id, receipt
  number and certificate non-empty; counter and both signatures non-empty Base64 (either
  alphabet). The signature is not verified (that needs the certificate or the registered key).
  Only the QR representation is parsed, not the OCR-code variant (Base32) or the URL variant.
- **Storno detection is the `STO` marker only;** a cancellation's amounts are negative, so is
  `total`.
- **VERIFY, German DSFinV-K code (Anhang I): it has amounts and the payment split, so `de` has
  a parser** (`DsfinvkParser`). 12 fields separated by `;`: `V0`, register serial,
  `Kassenbeleg-V1`, process data `<Vorgangstyp>^<gross 19 %>_<7 %>_<10.7 %>_<5.5 %>_<0 %>^<payments>`
  (payments `<amount>:Bar|Unbar[:<currency>]`, joined by `_`; amounts with a dot and two
  decimals), transaction number, signature counter, start and end time (ISO 8601 in UTC,
  `2019-07-10T18:41:04.000Z`, whatever the log time format field says), signature algorithm, log
  time format, signature, public key. DSFinV-K 3.0 (optional from 2028) brings a new version; to
  be added then.
- **German parser choices:** the receipt's date-time is the end time, converted to German time by
  the EU summer time rule as a POSIX TZ string (`CET-1CEST,M3.5.0,M10.5.0/3`), so `jiff` needs no
  time zone database. `Vorgangstyp` `Beleg` is a sale, `AVTraining` training, `AVBelegstorno` a
  cancellation; the others (transfers, orders, aborted receipts, invoices, ..) are not purchases
  paid at the till and give `None`. The process type ignores case (some registers print
  `KassenBeleg-V1`). The 19 % and 7 % slots get no rate from 2020-07-01 to 2020-12-31, when they
  held 16 % and 5 % (not verified which slot each went to).
## 2026-12-10: Desktop OCR with `ocrs` (plan change)

- **Phase 7 gets a desktop OCR engine:** a new crate `zettel-scan-ocrs` wraps `ocrs` (pure Rust)
  into an `OcrResult`, and the CLI gains `ocr <image>` and `scan <image>` (photo → parsed receipt,
  optionally booked). Before, only ML Kit and Apple Vision were planned, so nothing could read a
  photo before Phase 9 and the CLI only took saved OCR JSON. Now the whole flow runs on a desktop,
  and fixtures can come from photos without a phone. The Phase 8 desktop build can use it too.
- **German accuracy is not a criterion** (it was the plan's VERIFY for `ocrs`): it is a
  development engine, and its recognition errors give the parser useful edge cases.

## 2026-12-10: Field extraction pipeline (Phase 4)

- **Signature:** `pipeline::parse(input, cfg, locales, today)`. Beyond the plan's, it takes
  `today` (receipt-local): telling a future or over a year old date needs a reference, and the core
  reads no clock (sans-IO, and tests must not depend on the date). It takes no classifier: see
  *Categories by merchant rules, no classifier* below.
- **`LocaleSet`** (in `zettel_scan_core::locale`) holds `Locale`s: a pack and its country's QR
  parser (`Box<dyn ReceiptQrParser + Send + Sync>`; `&T` implements the trait too, for the
  `'static` built-in parsers). It is non-empty by construction (first + rest). The receipt is
  parsed with every locale and the best kept: the one whose QR parser read a code, else the fewest
  blocking reasons, else the fewest reasons, else the first in the user's order.
- **`Config`** has, for now, only what the pipeline uses: `locale_packs`, `card_last4_map`,
  `merchant_map`; `backend`, `accounts`, `auto_book` and `tag` come with Phase 6. A card maps to
  `CardAccount { kind: Debit | Credit, account }`, not just an `AccountRef` as the plan had: the
  card must decide the payment method (the plan's way out of `Debit Mastercard`), and an account
  alone does not say which. `MerchantRule` is keyed by `register_id` or a case-insensitive regex
  `pattern` (validated on load), with an optional category. Card digits are a type, `CardLast4`
  (four ASCII digits), also in `ParsedReceipt`.
- **Two new pack keys,** since what they hold is country-specific: `item_exclude` (keywords of rows
  that are no items but part of the total: deposit) and `merchant_skip` (regexes of header rows
  that are no merchant name: VAT ids, phone, street, postcode, greetings). `total_exclude` rows
  (subtotal, VAT) are neither total nor items.
- **Date:** QR code → printed → photo. Printed dates are read at each word start with the first
  format that reads one there; a date without a time gets the first time printed after it in the
  row (`Datum: 05.12.2026 Zeit: 14:30`), else midnight. The chosen date is the plausible one first,
  then the one nearest the top or bottom edge, then the topmost. An implausible date (after
  `today` or before a year ago) is kept and flagged `ImplausibleDate` rather than replaced by the
  photo's: a backlog of old receipts has correct old dates, and the flag blocks either way. The QR
  code's date gets the same check (a register's clock may be wrong). A date from the photo has the
  new source `FieldSource::Photo`.
- **Total:** QR code → printed. The printed total is, of the rows with a total label and a positive
  amount, the largest (the lowest row on a tie). The plan's "that also appears near the bottom" is
  dropped: on a short receipt the total row is often in the top half (long footer, card slip), and
  the same amount repeated on the card slip is a tie anyway. The items' sum (all amount rows above
  the total except `total_exclude` ones; deposit included) within ±0.05 raises the confidence to
  at least 0.95 and suppresses `LowConfidenceTotal`; otherwise a row confidence below 0.8 flags
  it, and so does a missing one (an engine without confidences cannot vouch for the total).
- **Line items:** rows with an amount above the total row, except total-labeled, `total_exclude`
  and `item_exclude` rows, and quantity rows printed above their item, whose amount is the unit
  price (label a count, optional unit, multiplication sign: `2 x 0,89`). A row whose label has no
  word of letters (`2 x 0,79   1,58`, quantity below the name) takes the text of the row above it
  if that has no amount. Without a printed total row there are no items
  (nothing delimits them).
- **Payment:** a card of `card_last4_map` → the QR code's payments (only cash → cash; partly cash
  → `AmbiguousPayment`; non-cash → the card keywords, else `UnknownPayment`) → keywords. No method
  found is `Some(PaymentMethod::Unknown)` with confidence 0, plus the review reason.
- **Merchant:** rule by the QR code's register id → rule by pattern on the top 5 rows (rules in
  config order) → guess: the first of the top 8 rows, above the first with an amount, with at
  least 3 letters, no date, and no `merchant_skip` match, whitespace collapsed (always
  `MerchantGuess`, also when nothing is found).
- **Category:** the merchant rule's → none (`NoCategory`, blocking: a receipt is not booked
  without a category). `FieldSource::Classifier` is gone.
- **Description:** `"{merchant}: {items}"`, items the 3 most expensive without repeats, each of
  its words with at least two letters and no digit (dropping quantities and sizes like `3,5%` or
  `500g`), title-cased, cut to 20 characters; the whole cut to 100 characters, ending in `…` if
  cut.
- **New review reasons** `TrainingReceipt` and `CancellationReceipt` (both blocking), from the QR
  code's kind; `ParsedReceipt::needs_review()` tells whether any reason is blocking. Reasons are
  listed in pipeline order: kind, date, total, payment, merchant, category.
- **Confidences** are rough for now: QR code and rules 1.0, keyword payment 0.8, merchant guess at
  most 0.5, photo date 0.3, OCR values the row's lowest fragment confidence (0.5 without one).
- **Golden tests** are in `zettel-scan-locales` (`tests/golden.rs`), since they need the real
  packs and QR parsers, which the core cannot depend on. `zettel_scan_locales::builtin_set(codes)`
  builds the `LocaleSet`. A receipt's `expected/<name>.expected.json` holds, besides the expected
  merchant, date, total and payment, the pipeline's other input (config, `today`, QR payloads,
  photo time), which belongs to the receipt, not to an engine; the format is in
  `fixtures/README.md`. `insta` (with `json`) is a dev-dependency there. Seven synthetic fixtures,
  generated by a throwaway script: a QR code each of RKSV (debit card, deposit, merchant by
  register id) and DSFinV-K (picks `de` out of `at`, `de`), a credit card by its digits with
  subtotal and VAT rows, a photo date, an ambiguous `Debit Mastercard` with a low-confidence total,
  a training receipt, and the skewed grocery receipt of Phase 1. Private fixtures are not
  golden-tested: their snapshots would be committed.

## 2026-12-10: Categories by merchant rules, no classifier (plan change)

- **No trained classifier in v1:** Phase 5 was a Naive Bayes classifier over item texts, trained
  on the user's corrections. Most receipts are categorized by their merchant alone, and a user who
  rarely corrects a category gives it little to learn from; with few examples it mostly learns the
  merchant's tokens, which a merchant rule does exactly and explainably. Phase 5 now learns
  merchant rules from the review screen instead. The training store stays, as data for a later
  LLM enricher or classifier.
- **A missing category blocks:** a receipt is not booked without a category, also with
  `auto_book`. With rules learned on the review screen this stops only a new merchant's first
  receipt, which is the moment the user's choice is needed. A `require_category` option for users
  who don't need categories can come when someone asks.
- **Rules keyed by VAT id:** a rule learned from a receipt is keyed by the merchant's VAT id if the
  receipt shows one, else by a pattern of its merchant row; not by the QR code's register id,
  which names a single till.
- **Deferred:** item keyword rules and a table of known chains in the locale packs (chain →
  neutral shop type → the user's category); added if real receipts show the need.

## 2026-12-10: Rows by their fragments' mean center

- **Found on a real receipt** (photo, ocrs): tightly spaced lines (about one box height apart) and
  price boxes spanning two or three lines, where the detector read stacked prices as one word.
  A fragment used to join a row if it overlapped the row's extent so far by half its height, and
  joining grew the extent: such a tall box stretched the row into the next line, which then
  joined too, and so on (three item lines and their prices ended up in one row).
- **Now** a fragment joins the row if its (de-skewed) center is at most half a median fragment
  height from the mean center of the row's fragments. A tall box joins one of the lines it spans
  and no longer merges them. The test uses the boxes of that receipt with neutral texts.

## 2026-12-10: Amounts with a comma or a dot, in every locale

- **Found on a real receipt:** an Austrian supermarket (Sutterlüty) prints `7.99`, not `7,99`; the
  `at` pack's `decimal_separator = ","` made every amount on it unreadable, so there was no total
  and no item. The pack key is removed: a trailing amount has either separator, in every locale. A
  separator followed by exactly two digits is never a thousands separator, so this is unambiguous
  (thousands separators stay unsupported).
- **One space after the separator** is accepted (`54. 13`): ocrs reads the dot of receipt fonts
  like that. Not a space instead of the separator (`1 99`), which would read item counts as amounts.
- `DecimalSeparator` stays for the QR parsers, whose formats fix the separator. The CLI's `rows`
  loses `--decimal-separator`.
- The synthetic fixture `electronics-ambiguous-card` misread an amount as `19.99` so that the items
  would not add up; that is now a valid amount, so the misread became `1999`.

## 2026-12-10: Receipts from photos as a phase of their own (plan change)

- **New Phase 5, before merchant rules:** desktop OCR (`zettel-scan-ocrs`), QR decoding
  (`zettel-scan-qr`) and the CLI's `ocr`, `qr`, `parse` and `scan` (without booking) move out of
  the CLI phase, so that the extraction is checked on real receipts, and fixtures made of them,
  before more is built on top. Booking from the CLI and `eval` stay in the CLI phase.
- **Phases from 5 on are renumbered by one:** merchant rules 6, backends 7, CLI 8, app shell 9,
  Android 10, iOS 11, hardening 12. Earlier entries here keep the numbers of their time.
- The optional `training_examples()` import flow in the Firefly backend is dropped; it pointed to
  the classifier phase, which no longer has it.

## 2026-12-10: Receipts from photos on the desktop (Phase 5)

- **VERIFY ocrs's output:** `ocrs` 0.14 gives text lines, split into words at spaces, with a box
  per character, and **no confidence**. Its default alphabet is ASCII plus `€`: no umlauts or `ß`.
  Accepted, as planned for a development engine.
- **Fragments are words** with their bounding boxes, the finest boxes ocrs gives;
  `rows::rebuild` joins them into rows. Lines of a single character are dropped as noise, like
  ocrs's own example does. The confidence is `None`, so every OCR-only total is `LowConfidenceTotal` unless the items
  add up to it.
- **`zettel-scan-ocrs`** (`Ocrs::load(models_dir)`, `recognize(&DynamicImage) -> OcrResult`):
  the models are not committed; `scripts/fetch-ocrs-models.sh` downloads them from ocrs's host
  (`ocrs-models.s3-accelerate.amazonaws.com`, now in the dev container's allow-list) into the
  CLI's default directory, `$XDG_CACHE_HOME/zettel-scan/ocrs` (else `~/.cache/zettel-scan/ocrs`).
  ocrs and its runtime `rten` are optimized in dev builds too (`[profile.dev.package.*]`):
  unoptimized they take minutes per photo.
- **`zettel-scan-qr`:** `decode(bytes)` and `decode_image(&DynamicImage)` with `rqrr`, payloads
  in the order found, undecodable codes left out. Tested on QR codes generated with `qrcode`
  (dev-dependency).
- **Images:** `image` with only JPEG and PNG. The CLI turns photos upright by their EXIF
  orientation before OCR (phones often store them sideways). HEIC (iPhone default) is not read;
  convert first.
- **CLI:** `ocr`, `qr`, `parse` (`--qr` repeatable) and `scan`; `parse` and `scan` take
  `--config` (TOML `Config`; default the packs `at` and `de`) and `--today` (default today in UTC:
  the CLI has no time zone database, see the jiff features). The photo's time (`captured_at`) is
  not read yet; that needs an EXIF reader.
- **Not verified in the session:** a scan of a real photo; the dev container's proxy refused the
  models' host until restarted.

## 2026-12-10: QR codes in uneven light

- **Found on a real receipt photo:** rqrr found no code in the whole photo, only in a crop around
  the code. rqrr thresholds each pixel against a running average over an eighth of the image's
  width (375 px here), about the size of the code, so light falling off across the code (the
  shadow of a hand) turns white modules black.
- **Now** `decode_image` tries rqrr's own preparation first and, if it finds nothing, binarizes
  itself: each pixel against the mean of a square window around it, a fortieth of the image's
  longer side (15 to 255 px), and hands rqrr the binary image (`without_preparation`). On the
  photo this finds the RKSV code in about 0.25 s. Searching windows of the photo with rqrr's own
  preparation also found it, but only with windows of 750 px (70 of them).
- **Not solved:** heavily blurred codes (about 6 px per module and a blur of 3 px) are read by
  neither.
- `image` and `zettel-scan-qr` are optimized in dev builds too, like ocrs: the tests decode
  photo-sized images.

## 2026-12-10: ocrs on receipt photos

Measured on one real receipt photo (3000 × 4000, the receipt a third of its width): ocrs's
default result had no total, no date and no item amount.

- **ocrs resizes the whole image to its detection model's input (600 × 800), ignoring the
  aspect ratio:** the receipt's text ends up a few pixels high, words are missed or cut (prices
  lost their `1.`) and boxes are off. Now a first pass at that size only finds the text region
  (from 2 % to 98 % of the words' left and right edges, so stray detections on the table don't
  widen it; padded by 5 %); the region is scaled to the model's input width and detected in
  strips of its input height, overlapping by 100 px, each word kept by the strip whose core holds
  its center. Recognition still reads the full-resolution image. The model's input size is read
  from the model. Tiling the whole photo in tiles of the model's size also worked but took 30 s
  instead of about 4.
- **The detection threshold is 0.5, not ocrs's 0.2** (`detect_text_pixels`, then ocrs's own steps
  to boxes): at 0.2 the digits of prices printed directly above each other merge into one box
  over several lines, which recognition cannot read. On the photo, the item amounts found went
  from 0 to 5 at 0.2, 11 at 0.35, 13 at 0.5 and 10 at 0.65.
- With the row and amount fixes above, the photo now gives total, date and payment right and
  about half of the 23 item amounts; the rest are misread characters in the price column
  (`1 99`, `Ao 89`), which vary with small changes of the geometry. Good enough for a development
  engine; not tuned further on one receipt.

## 2026-12-10: ocrs turns photos upright

- **Found on real receipt photos:** two of three were taken sideways (stored landscape, without
  an EXIF orientation), and ocrs reads horizontal text only: their OCR result was a few garbled
  words.
- **The shape of the word boxes does not tell the orientation:** ocrs's first pass squeezes the
  whole photo to the detection model's size, and on an upright receipt photo turned by 90° the
  boxes still came out wider than tall.
- **So `recognize` reads the photo in all four turns with ocrs's own (fast) pass** and keeps the
  turn whose words read best: the most words of three or more letters, or numbers. On the three
  photos the right turn scored 145, 56 and 124 against at most 91, 32 and 56 for the others.
  The full detection (in strips) then runs once, on that turn. The result describes the turned
  image (its size and boxes). This takes the four first passes on top of the detection, about
  1 s each.
- **QR codes:** rqrr reads codes in any rotation. On the third photo (crumpled, faded print, a
  fold across the code) neither rqrr (with or without the local binarization) nor ZXing's Rust
  port `rxing` reads it; rqrr did in one of 70 windows of 750 px, by luck of the offset. Not
  pursued: `rxing` reads nothing rqrr does not here, and would bring `chrono`.

## 2026-12-10: Which total row, on receipts with more than one

- **Found on a real receipt (Hofer):** a tax refund form for Swiss customers below the total has
  rows labeled `Summe` and `Gesamt` (the gross amount, the VAT); and the amount rows between the
  total and such a row became items whenever that row was taken as the total.
- **The printed total is now, of the total-labeled rows with a positive amount:** the one with the
  QR code's total; else the topmost the items above it add up to (±0.05); else the largest, the
  **topmost** on a tie (it was the lowest). The row marks the end of the items, and amounts
  repeated below the total (card slip, refund forms) are no items.
- **Dates:** jiff's `%Y` also reads a two-digit year, so `27.10.25` was the year 25 with the
  four-digit formats listed first; a year below 1000 is now never read.
- **Letter-spaced words** (`B a r`): single letters separated by one character each are one word
  for keyword matching. ocrs reads such a word as `Bar` anyway; other engines report the letters.

## 2026-12-10: `eval` before Phase 8, to compare OCR engines

- **`zettel-scan-cli eval` is built now rather than in Phase 8:** choosing a better desktop OCR
  engine needs a measure over many receipts rather than tuning on one. It parses each fixture
  with each engine's OCR result **with and without its QR payloads**: with them, the QR code
  gives the date and total and hides how well the OCR read them.
- **Checked fields:** merchant (the expected name's words in the parsed one, since merchants will
  come from rules and the guess only needs to contain the name), day and time apart (printed times
  have no seconds; a time missing on the receipt should not hide a right day), total, payment,
  and whether the items add up to the expected total (a measure of the price column; receipts
  with deposit rows fail it for every engine alike).
- The fixture format is read by both the golden test and `eval`, each with its own few structs:
  a shared module would put test tooling into a library crate.

## 2026-12-10: What the parser tolerates of real OCR output

Found with `eval` on 16 receipt photos, read by ocrs and PaddleOCR:

- **Amounts:** a tax class letter directly after the amount (`2,99A`, as PaddleOCR reads most
  Austrian prices) and a `*` directly before it (`*61,40`, a German restaurant's receipt) are
  accepted.
- **Keywords of five or more characters tolerate one misread or missing character** (`SAMME`,
  `SMME`, `ENDSUNME`, `PUCKGELD` on the photos), not an extra one, so `SUMMEN` still is no
  `SUMME`. Shorter keywords (`BAR`, `VISA`, `MWST`) match exactly: one edit is too much of them.
- **A date may be followed by its time without a space** (`27.02.202613:49`, OCR losing the
  space): a digit after a date still rejects it unless a time starts there, so `%d.%m.%y` still
  does not read `10.12.2026` as `10.12.20`.
- **A total label without an amount takes the amount-only row directly above it, else below.**
  Spar prints the total large, half a line above `SUMME:`, so the two become rows of their own.
  The total's row, where the items end, is the upper of the two.
- **`M` and `N` are folded together** for keyword matching, like `1`/`I`/`l`: PaddleOCR read
  Bipa's `SUMME` as `Sunne`, two characters off. No keyword pair of the packs differs only there.
- **Without a total row, the total is the amount paid less the change** (`ZAHLUNG BAR 41,22`,
  `RÜCKGELD 10,00`), or the amount paid alone without a change row (a German restaurant prints
  only `Zwischensumme` and `Bar 61,40`). Packs get a `payment.change` list for this. Such a total
  has confidence 0.5, so it goes to review unless the items add up to it. Found on photos whose
  total label a thumb covered.

## 2026-12-11: PaddleOCR instead of ocrs on the desktop (VERIFY)

`eval` on 16 receipt photos (13 shops, sideways and crumpled ones, thumbs, keyboards around them),
OCR only (without the QR codes), with the parser of this date; right of 16:

| engine | merchant | date | time | total | payment |
|---|---|---|---|---|---|
| ocrs | 7 | 4 | 3 | 6 | 12 |
| PaddleOCR PP-OCRv4 (Chinese/English) | 7 | 10 | 7 | 14 | 13 |
| PP-OCRv5 mobile detection, Latin recognition | 7 | 13 | 12 | 13 | 13 |
| the same on the photo cut to the paper | 9 | 13 | 12 | 13 | 13 |
| PP-OCRv5 server detection (88 MB instead of 5) | 9 | 13 | 12 | 13 | 13 |

- **PP-OCRv5 with the Latin recognition model** (umlauts, `ß`, `€`; confidences per line) is the
  desktop engine. It keeps the spaces in a line, which v4 dropped (`27.02.202613:49`).
- **The photo is cut to the paper first:** the largest bright, unsaturated region. Text around the
  receipt (keyboards, `Logitech`) became the merchant and mixed into rows. Where the paper merges
  with a white wall, the cut keeps the whole photo, which costs nothing.
- **The mobile detection model,** since the server one reads no more.
- What is still wrong: a Spanish receipt and a train ticket (no pack reads them), totals and
  payments under a thumb, a date with a lost dot. Items add up on few receipts (prices in tightly
  stacked columns), which matters least.
- Both models run in rten (ocrs's runtime, pure Rust), which loads ONNX directly; the models come
  from PaddleX (`paddle-model-ecology.bj.bcebos.com`) and are converted to ONNX with `paddle2onnx`.
- **`zettel-scan-paddle` runs the models in Rust** (rten, which loads ONNX), with RapidOCR's
  pre- and post-processing (detection at 2000 px, threshold 0.3, box score 0.5, unclip 1.6;
  recognition 48 px high, greedy CTC; lines below confidence 0.5 dropped). Turning upright:
  whether lines run across or down from a detection at 960 px, and whether they are upside down
  from the confidence of the ten widest lines read both ways, instead of four full passes. On the
  16 photos it reads as well as the Python prototype (merchant 11, date 13, time 12, total 13,
  payment 13 of 16), in about 3.5 s a photo (release build).
- `scripts/fetch-paddle-models.sh` converts the models with `paddle2onnx` through `uv`: PaddleX
  publishes them in Paddle's format only. Its host is slow and drops connections; `curl` retries
  and resumes.

## 2026-12-11: An LLM extracts, a server does the work, a web app first

- **An LLM reads the receipt instead of hand-written rules.** Each real photo needed new rules
  (glued tax markers, fuzzy keywords, totals from paid less change), and the rules only grow; a
  Spanish receipt would need a pack of its own. A small model (3–8B, CPU only) gets the OCR rows
  as text and answers in a JSON schema. Deterministic code checks the answer (total and date in
  the OCR text, QR agreement, items sum, paid less change), and a failed check means review. QR
  codes stay the exact source of date and total.
- **No rule-based fallback:** two extractors would double the maintenance. The rules stay frozen
  until `eval` shows the LLM at least as good on the fixtures, then they are deleted, the locale
  packs shrink to country, currency, date order and QR parser, and `zettel-scan-ocrs` goes.
- **Pluggable:** any OpenAI-compatible chat API (llama.cpp's server, Ollama, a hosted one if the
  user wants). The core builds the request and checks the answer (sans-IO); tests use recorded
  answers, never a live model.
- **Asynchronous:** OCR and an LLM on a CPU take seconds to minutes, too long to wait for in the
  app. The app uploads the photo; the server reads it, books it unless something is doubtful,
  and notifies the user; doubtful receipts wait on a review list, where booked ones can also be
  edited. OCR moves from the phone to the server (PaddleOCR), so ML Kit and Vision are not needed.
- **Web app first** (served by the server, the browser's camera); native apps later only for the
  platforms' document scanners, which crop and straighten the receipt and make its QR code
  readable. No live video OCR: it adds complexity for little gain over one good capture.
- **The LLM's category is only a suggestion:** a receipt with it goes to review; merchant rules
  learned there categorize later receipts.
- **The developer workflow comes first:** `zettel-scan-cli scan <photo>` with OCR and LLM,
  printing each stage and its time, before backends, server or app.
- **Any OpenAI-compatible endpoint, configured, not coded** (PLAN.md §4.5): users may reuse a model
  they already host. Servers differ in how they enforce JSON output, so the mode is configurable
  (`json_schema`, `json_object`, prompt only), the schema is always in the prompt, and the answer
  is always validated; an invalid answer means review. A hosted (non-private) endpoint is allowed
  but discouraged: the server calls it only after the user confirmed a warning about what is sent
  (the OCR text, never the photo).

## 2026-12-11: First LLM measurements (VERIFY)

`zettel-scan-cli llm` on the PaddleOCR text of 17 receipt photos (14 shops, one Spanish, a train
ticket, a debit card receipt; without their QR codes), Ollama on a laptop CPU, no thinking
(`reasoning_effort: none`), temperature 0, `json_schema` output, a summary instead of the items;
right of 17:

| extractor | merchant | date | time | total | payment | per receipt |
|---|---|---|---|---|---|---|
| the rules | 12 | 13 | 13 | 13 | 13 | < 1 s |
| qwen3.5:4b | 16 | 17 | 17 | 16 | 11 | ~40 s |
| qwen3.5:9b | 16 | 17 | 17 | 15 | 14 | ~75 s |

- **Both models beat the rules** on merchant, date, time and total, also where the rules failed:
  a Spanish receipt, a total label covered by a thumb, `04.09 2025`, a discount between two
  `SUMME` rows, merchants the rules took from the background.
- **Thinking off.** With it, qwen3.5:4b thought for 3,400 tokens (858 s) on one receipt; without
  it, 80–150 tokens. **Items off by default:** listing them made the answer ~700 tokens (~230 s on
  4b). The prompt (~700–1,800 tokens: instruction, schema, receipt) costs the rest; times varied
  2–4× with the laptop's load.
- **The wrong totals contradict the text or themselves,** so the checks of Phase 6b catch them: a
  train ticket's price plus its VAT (4,36, printed nowhere), a VAT base where the total label is
  covered (73,51, but handed over 73,51 less change 0,72 is not 73,51).
- **Payment is the weak field:** the small models miss `Bar` (German for cash) without words of
  that language in the prompt, and call a Debit Mastercard a credit card. To do: change printed
  means cash (no language needed); the card's last four digits decide through the card map; the
  locale packs' payment words as hints (data, for the user's countries only); one universal line
  that a card named Debit is a debit card.
- **The instruction names no words of any language** (no `Summe`, no `Bankomat`): it must serve
  receipts of every language alike; the measurements decide where hints from the locale packs are
  needed.

## 2026-12-12: No language selection: one universal request (VERIFY)

The same 17 photos, with a line that a card named debit is a debit card and the rule "change
printed means cash" (simulated); right of 17, mean time per receipt:

| hints | model | merchant | date | time | total | payment | time |
|---|---|---|---|---|---|---|---|
| none | qwen3.5:4b | 16 | 15 | 17 | 16 | 12 | 36 s |
| none | qwen3.5:9b | 16 | 17 | 17 | 15 | 15 | 65 s |
| the country's, asked first in the same conversation | qwen3.5:4b | 15 | 16 | 17 | 15 | 13 | 33 s |
| the same | qwen3.5:9b | 16 | 17 | 17 | 14 | 13 | 73 s |
| the country's, asked first in a request of its own | qwen3.5:4b | 16 | 16 | 17 | 17 | 14 | 49 s |

- **The user selects no languages or countries, and the model is not asked for one:** the
  country's hints (date order, payment words) did not help; even told that `BAR` means cash, both
  models left a Hofer receipt's `Bar` empty. Without hints, 4b misread two dates (both printed
  nowhere or implausible, so the checks catch them); 9b read all. Differences between the runs
  of 1–2 receipts are noise of small samples.
- **Asking first costs almost nothing in one conversation:** the country took 2 tokens, and the
  server reused the conversation's start (`cached_tokens`); in a request of its own, ~15 s more.
  Servers also cache the fixed instruction across receipts (495 tokens), so it comes first.
- **qwen3.5:9b is the default:** fewer errors are worth ~1 minute per receipt in an asynchronous
  workflow. Its remaining errors (a payment left empty, two totals) all fail a check and go to
  review.
- **Locale packs keep only their QR parsers;** all are tried, since a QR payload's format tells
  its country.
- Thinking (qwen3.5:9b on its 4 errors) is not measured yet: the answers came back empty.

## 2026-12-12: The checks catch every wrong total, date and payment of qwen3.5:9b (VERIFY)

`eval` on the recorded answers without hints (the 2026-12-12 run above) through `extract`, OCR
only; right/caught/booked of 17 (caught: a blocking review reason other than the category's):

| extractor | merchant | date | time | total | payment |
|---|---|---|---|---|---|
| the rules | 12/2/3 | 13/4/0 | 13/4/0 | 13/4/0 | 13/4/0 |
| qwen3.5:4b + checks | 15/0/2 | 15/2/0 | 17/0/0 | 16/1/0 | 12/4/1 |
| qwen3.5:9b + checks | 15/1/1 | 17/0/0 | 17/0/0 | 15/2/0 | 15/2/0 |

- With 9b no wrong total, date or payment would be booked; its two wrong totals fail "printed
  nowhere" and "handed over less change", its empty payment is unknown. Its one booked error is
  a merchant misread by OCR (`SPARO`), which a merchant rule fixes for good.
- 4b books one wrong payment (a Debit Mastercard as credit card): 9b stays the default.
- The rules book no wrong total either, but get 4 fewer right.

## 2026-12-12: Why thinking answered nothing: Ollama's context length (VERIFY)

The thinking runs (qwen3.5 with `reasoning_effort` unset) returned empty answers. Streamed, the
Hofer receipt on qwen3.5:4b shows why: 1463 prompt and 2633 completion tokens, together exactly
4096, `finish_reason: length`, all of it thinking. Ollama's default context length (4096 on
machines without much GPU memory; the model supports 262144) cut the reply off before the
answer. Small requests with thinking answer right in both JSON modes.

- **A reply cut off at the token limit is its own error** (`AnswerError::CutOff`), naming
  Ollama's `OLLAMA_CONTEXT_LENGTH`; the request cannot raise it (Ollama's OpenAI-compatible API
  takes no `num_ctx`).
- **Requests are streamed:** squid cut off a thinking model's silent connection after 15 minutes
  (`read_timeout`, raised to 60 minutes in the dev container); streamed, data flows all along and
  the CLI shows the tokens of thinking and answer so far.
- Thinking on the four receipts 9b got wrong is still to be measured, with a larger context
  length; at ~5 tokens/s (4b) to ~1 token/s (9b) on the laptop's CPU, thinking costs 10 to 60
  minutes per receipt.
## 2026-12-12: The rules removed (Phase 6c)

- **Deleted:** the rule extraction (`pipeline`, `normalize`, `amount`, the locale packs with
  their keywords and date formats, `zettel-scan-locales`), the golden test with its snapshots
  (it parsed with the rules; `eval` scores `extract` on recorded answers, unit tests cover its
  checks), `zettel-scan-ocrs`, and the CLI's `parse` and `--llm-country`. `eval` with the
  recorded answers gives the same table as before.
- **The QR parsers moved into the core** (`qr::{RksvParser, DsfinvkParser, PARSERS}`): they are
  pure code with the core's dependencies, and with the packs gone `zettel-scan-locales` held
  nothing else. `extract` still takes the parsers, so that tests pass a fake one.
- **`Config::currency`** (`Currency`, three uppercase letters, default `EUR`) replaces
  `locale_packs`: it is the currency of a receipt whose answer names none.
- **The merchant check of `eval`** compares uppercase words with umlauts folded (`Sutterlüty`
  in `SUTTERLUTY Dornbirn`), instead of the packs' keyword normalization.
- **`scan` and `llm` need an LLM**: without the rules, nothing else extracts. The synthetic
  fixtures, made for the rules, have no recorded answers and stay as examples of OCR results.

## 2026-12-12: The model's temperature, not 0

At the model's default temperature (Ollama's qwen3.5: 1), qwen3.5:9b read the SPAR receipt's
"Debit Mastercard" as a credit card in one run and as a debit card in the recorded one; at 0 it
answered debit card twice, in half the time (the prompt cached). But at 0 it repeated itself on
the BIPA receipt until the token limit, twice (16 minutes each; Qwen's model card warns against
greedy decoding for this reason), while a slightly different request of the same receipt
answered in 150 tokens. So the CLI sends no temperature unless configured (the model's default)
and, without a configuration, `reasoning_effort: none`. A wrong card kind is harmless once the
user's card is in `card_last4_map`, which decides the payment.

- **Open:** a cap on the answer's tokens (`max_tokens`), so that a repeating model fails in
  seconds instead of filling the context; it must leave room for thinking where that is on.

## 2026-12-12: The photo with the text (VERIFY)

qwen3.5:9b (thinking off, the model's temperature) on the 17 private receipts, with the receipt
cut from the photo, upright, scaled to 1 megapixel (`scan --llm-image 1`), besides the OCR text;
`eval`, right/caught/booked:

| input | merchant | date | time | total | payment | time per receipt |
|---|---|---|---|---|---|---|
| text | 15/1/1 | 17/0/0 | 17/0/0 | 15/2/0 | 15/2/0 | ~65 s |
| text and photo | 17/0/0 | 17/0/0 | 17/0/0 | 17/0/0 | 14/3/0 | ~130 s |

- **The photo fixes what OCR got wrong:** the merchant `SPARO` (the one booked error), both wrong
  totals (ÖBB 4.36, SPAR 73.51), Hofer's `Bar` read as cash, the Debit Mastercard as debit card.
- **Its payment errors are all caught:** a Hofer receipt's `Bar` as `other`, a SPAR payment left
  empty (both unknown, to review), a cash payment on the ÖBB ticket that prints none (the
  receipt goes to review for its unchecked total anyway).
- **It costs ~1000 tokens and ~1 minute more** per receipt on the laptop's CPU (the image encoder
  and the longer prompt); a repeated photo is cached like text (37 s).
- So: the photo goes with the text where the endpoint is local; the checks keep comparing with
  the OCR text. For a hosted endpoint the photo stays off (it shows more than the text).

## 2026-12-12: Thinking does not pay on a CPU (VERIFY)

qwen3.5:9b with thinking (`reasoning_effort: medium`, Ollama's context raised to 16384), text
only, on the four receipts it got wrong without thinking:

| receipt | without thinking | with thinking | time, tokens with thinking | with the photo, no thinking |
|---|---|---|---|---|
| Hofer 2025-10-27 | payment empty | all right | 26 min, 5500 | all right, 2.4 min |
| ÖBB 2025-11-29 | total 4.36 | total right, payment cash (not printed) | 64 min, 12480 | the same, 1.9 min |
| SPAR 2026-06-06 | total 73.51 | total empty | 65 min, 12275 | total right, payment empty, 2.4 min |
| SPAR 2026-06-29 | debit read as credit (once) | all right | 38 min, 7749 | all right |

- Thinking fixes about as much as the photo does, at 10–30 times the time, and needs a context
  far beyond Ollama's default. Its errors would be caught too (an empty total goes to review).
- So thinking stays off; the photo is the cheaper way to more right answers. It may be worth
  another look on a GPU, where thousands of tokens take seconds.

## 2026-12-12: False alarms of the checks (VERIFY)

`eval` now counts false alarms: receipts with every field (but the items) right that a check
sends to review all the same. With the photo, 9b had 3 of 17: the ÖBB ticket's date printed as
`29. Nov. 2025` (the check knew numeric dates only), and two receipts whose change the model
copied with its printed minus (`-15,01`), so handed over less change was not the total.

- **A date is printed** also if its day and four-digit year are on one line, whatever the month
  looks like (`29. Nov. 2025`, `Nov 29, 2025`, `29 novembre 2025`): no month words of any
  language. A two-digit year alone would match too much (`4,25`).
- **The change counts without its sign.**
- Now no false alarm with the photo (0 of 15), none for 9b text only (0 of 13); 4b keeps one
  where OCR read `50,00` as `500` and it copied that: the receipt's numbers do not add up, so
  review is right.

## 2026-12-12: Thinking off by default in the configuration too

A configuration's `[llm]` without `reasoning_effort` sent none, so Qwen thought: booking one
receipt took 31 minutes and 4431 tokens instead of 2 minutes. Only the CLI without a
configuration turned thinking off. Now `reasoning_effort` defaults to `none` everywhere; an
empty value sends none (the server's default), since TOML has no null.

## 2026-12-12: Booking backends: flows as values, the JSON Lines backend (Phase 7a, 7b)

- **A flow is a value** (`Flow::Io(op, next) | Done | Failed`), not the planned trait with
  `next_op`/`handle`: with the trait, calling `handle` before `next_op` (or twice) is a runtime
  error; with the value, only the step that asked for an operation can be resumed, once.
  `and_then`/`map` compose flows from three primitives (read, append, write a blob), so the
  backends need no hand-written state machines. Flows are `Send`, for the server.
- **The booking id of the JSON Lines backend is the platform's receipt id** (the CLI takes the
  time to the millisecond): ids need randomness or a clock, which the core has not, and a
  UUID crate in the core is a dependency not needed otherwise.
- **The account** is the card's (from `card_last4_map`) if paid by card, else the payment
  method's from the new `Config::accounts` (cash included); an edited payment method or account
  overrides. A receipt without merchant, date, total or account cannot be booked.
- **Duplicates** are bookings of the same day, amount and currency, not the same merchant: the
  same receipt read twice may get its merchant spelled differently, and two purchases of the
  same amount on one day only cost a review (`PossibleDuplicate`, blocking).
- **The JSON Lines backend's categories** are those booked so far, so the LLM can be offered
  them (`list_categories`), though any are taken.
- `scan --book` refuses a receipt with a blocking review reason (or a possible duplicate) unless
  `--confirm` is given, with `--merchant`/`--category` to correct those; `--dry-run` prints what
  would be written.

## 2026-12-12: The Firefly backend (Phase 7c; VERIFY against the API spec)

The user runs Firefly III 6.7.17; the newest API spec published (`firefly-iii/api-docs`,
`dist/firefly-iii-v6.7.8-v1.yaml`) and the search docs (`firefly-iii/docs`) were checked,
fetched through GitHub's API (docs.firefly-iii.org answers the proxy with 403).

- **The plan's field names hold:** `type`, `date` (date-time; a receipt's local time is sent
  without offset), `amount`, `description`, `source_id`, `destination_name`, `category_name`,
  `tags`, `notes`; the response's `data.id` and `data.attributes.transactions[0].
  transaction_journal_id`; attachments with `filename`, `attachable_type: TransactionJournal`,
  `attachable_id`, and the raw bytes to `/attachments/{id}/upload` (204).
- **Also sent:** `currency_code`, `external_id` (the receipt id, to find a booking by its
  receipt), `error_if_duplicate_hash: true` (a request repeated after a lost response is refused
  rather than booked twice), `apply_rules: true` (the user's Firefly rules still apply).
- **The booking id is the transaction (group) id**, which `PUT /transactions/{id}` takes; its
  split must name its `transaction_journal_id`, so `update` reads the transaction first (a 404
  there is an unknown booking). Encoding both ids in the booking id would save the read but
  leak Firefly's structure into an id meant to be opaque.
- **Categories are free text**, not fixed as planned: Firefly creates a category named in a
  transaction. `list_categories` still gives the existing ones, and `scan --book` offers them to
  the LLM.
- **Duplicates** are searched with `type:withdrawal date_on:YYYY-MM-DD amount:X currency_is:C`.
  Whether `amount:` matches a withdrawal's amount as booked is to be seen on the real instance:
  `scan --book --dry-run` runs that search.
- **Photo failures:** a booking whose photo could not be attached fails with `NotAttached`
  carrying the booking id, so that the server can retry the attachment alone (Phase 8).
- **Dry run:** reads are performed, the first request that writes is printed (without the
  token) and the flow stops, as the attachment needs the created journal's id.
- The token comes from `ZETTEL_SCAN_FIREFLY_TOKEN` in the CLI, never from the configuration.
- Firefly is confined to its module by a hook (`scripts/check-firefly-confined.sh`).
- The user's answers: start with review (no automatic booking); tag `receipt-auto`; the account
  ids and cards are in their configuration, not in the repository.

## 2026-12-12: Booking what was reviewed (CLI)

`scan --book --confirm` after a dry run read the receipt anew: the LLM may answer otherwise
the second time (it read a Debit Mastercard once as debit, once as credit card), so what was
booked was not what had been checked. Now `scan --book` saves the extracted receipt with its
photo as pending, and `book <id>` books that, with the corrections and `--confirm`, as the
server's review list will (Phase 8). An edited merchant also replaces the merchant read at the
start of the description (Firefly shows it as the transaction's title).

## 2026-12-13: Categories from the ledger's history, not merchant rules (plan change)

The user's proposal: no merchant map; a receipt's category comes from how the ledger's earlier
bookings at the same merchant are categorized. Phase 9 (merchant rules learned on review) is
replaced by Phase 8, before the server, since it changes the trait and the pipeline the server
runs.

- **Shares for the LLM, not a rule:** the merchant's newest 100 categorized bookings give the
  shares of its categories (at least 5% by name, the rest as "others"); a second, short LLM
  request (text only) picks the category of this purchase from them, the summary and the total.
  A category with a share under 5%, or a merchant without a categorized booking, goes to
  review. A merchant the user bought from before is known from the first receipt, also from
  bookings made by hand or by a bank import, and a correction in the ledger counts at once;
  merchant rules would learn only from zettel-scan's own reviews.
- **A second request only where it can change something** (the user's idea): the merchant is
  known only after the first request, which reads it, so the shares can only go to a second
  one. The first still picks a category without them; if that is the merchant's most common
  one, purchase and history agree and it stands. Without history the second request has nothing
  to add. For the category it runs only when the first's category is not the most common one (it
  also runs when the merchant is uncertain, see below); `eval` shows
  whether it then changes enough to stay.
- **A fresh request, not the first chat continued:** continuing would send the photo and the OCR
  text again, the bulk of the first request's time, unless the server reuses its prompt cache
  (llama.cpp does; not every server, so nothing relies on it). The second request sees only the
  summary; if that proves too little, continuing on a caching server can be measured.
- **Identifying the merchant before the first request** (by VAT id or register id from the OCR
  text and QR code) could put the shares into it, but only for receipts with such a key: a second
  way through the pipeline for little gain.
- **Merchant keys in the ledger instead of merchant rules:** every booking stores its receipt's
  register id, name as read (normalized) and VAT id; resolution tries them before the name. So a
  merchant confirmed once is found again, also when misread the same way (`SPARO`) or named after
  a franchisee's company, and the user's corrections in the ledger move the keys with the
  bookings. The cost: switching ledgers loses the keys (the new ledger has no history either).
- **Most specific key first:** register id (one till), name as read, VAT id (a company: Spar,
  Eurospar and Interspar may share one). A key whose bookings name more than one merchant decides
  nothing.
- **Without keys, the LLM picks the merchant** (the user's point): the VAT id needs a check per
  country, so it will not cover every receipt, and a register id needs a QR code. Without a key,
  similarity only gathers candidates (at most 10) and the second request picks one or none: a
  franchisee's name or a chain's format is judgement, not character overlap. The second request
  then answers merchant and category together, with each candidate's shares; with a certain
  merchant it has one candidate. The pick is confirmed on review once; the name as read, stored
  with the booking, finds it next time without the LLM.
- **Keys on merchants, in the ledger** (the user's idea, for the first receipt of a merchant no
  text measure finds): lines `zettel-scan name: ..`/`zettel-scan vat: ..` in the merchant's
  notes. In Firefly an expense account's notes can be set through the API and the UI and come
  with the account list (tried on the dummy instance; the account search does not look into
  them, which resolution does not need). In the ledger rather than in our configuration: they
  stay with their merchant through a rename and are edited where merchants are. Keys learned on
  review stay on the bookings, which follow the user's corrections, and leave the user's
  accounts untouched.
- **A merchant found only by similarity goes to review,** as does a new one: a wrong merchant
  brings a wrong history and so a wrong category that would not be flagged.
- **VAT ids found in the OCR text, checked by their check digit:** on the first end-to-end test
  (a Spar receipt, qwen3.5:9b with the photo) the LLM answered no `vat_id` although OCR read
  the merchant's VAT id without error. Nearly every EU VAT id has a check digit (Austria: a weighted digit
  sum mod 10; Germany: ISO 7064 MOD 11,10; Italy: Luhn; Belgium, Netherlands, France: mod 97 or
  mod 11), and all 9 Austrian ids of the private receipts pass Austria's. The check detects a
  misread (any single digit, most swaps) but cannot correct one: trying OCR's usual confusions
  would let about one in ten wrong candidates through, so a failing id is dropped. The LLM's
  `vat_id` stays as a fallback for countries without an implemented check, if printed and valid.
- **The training store goes:** the ledger holds the booked receipts (merchant, category, items in
  the notes), so few-shot examples can come from it.
- **Open:** how the user's Firefly names its expense accounts (one per merchant, or one per
  bank-import string and store), which decides how hard resolution step 3 has to work; the
  Firefly endpoints and the notes search (**VERIFY**).

## 2026-12-13: Merchants and categories from the ledger, built (Phase 8; VERIFY results)

- **Firefly, checked on the dev container's dummy 6.7.17:** `GET /accounts?type=expense` gives the
  expense accounts with their `notes`; `GET /accounts/{id}/transactions?type=withdrawal&limit=N`
  gives the newest first, each split with `destination_id`, `destination_name`, `category_name`
  and `notes`; `notes_contains:"..."` in the search finds a phrase anywhere in the notes (so
  `name: spar` also finds `name: spar supermarkt`, and only bookings with the whole line count).
  The account search does not look into notes, which nothing needs.
- **Keys in the notes** as lines `zettel-scan <key>`: a key's text form (`register: ..`,
  `name: ..`, `vat: ..`) is also its JSON, so JSON Lines stores the same. A key that cannot be
  searched as a phrase (with `"`) finds nothing.
- **A booking goes to an existing merchant by id** (Firefly: `destination_id`), so that a rename
  of the name read cannot create a second expense account; a new one by name. `--merchant NAME`
  takes the ledger's merchant of that name, ignoring case.
- **VAT ids:** Austria and Germany checked (algorithms checked against python-stdnum's examples
  and the 9 Austrian ids of the private receipts); other countries by shape only, from the LLM,
  if their number is printed: receipts print the national number without the country prefix
  (Spain: `CIF B12345678` for `ESB12345678`).
- **`merchant_map` is gone**; a configuration with it is refused (not ignored), so that a user
  notices. `FieldSource::MerchantMap` became `Ledger`; new blocking reasons `MerchantSuggested`,
  `NewMerchant`; `MerchantGuess` (informational) now means the ledger was not asked.
- **Candidates by a baseline measure:** the higher of shared words (also inside longer ones, from
  4 characters) and trigram Dice, at least 0.25, at most 10. The ideation the plan asks for
  compares others with `eval` once it has its fake ledger.
- **If the second request fails** the receipt is settled without it: an uncertain merchant is
  then new, to review; a certain one keeps the first request's category, checked as usual.
- **End to end** (the Spar receipt, qwen3.5:9b with the photo, the dummy ledger): the LLM read
  the franchisee's name (`SPAR-Supermarkt Anna Muster`) and again no VAT id, which the
  OCR text gave. Candidates Interspar, Spar, dm (`markt` in `supermarkt`); the
  second request (17 s, 372 + 20 tokens) chose Spar and Groceries, to review once. Booked, its
  keys in the notes; the same photo again found Spar by the name read, sent no second request
  and needed no review but for the duplicate it was.
- **Development and tests on fake ledgers only** (the user's call): no snapshot of the user's
  ledger, as the plan had it. `eval` gets a hand-written fake ledger in `fixtures/private/`
  (private, since the private receipts' shops tell where the user shops) shaped like real ones
  (clean names, bank-import names, one chain as several merchants, merchants without
  categories, shops missing); the dummy Firefly tests the Firefly backend. The risk, names that
  flatter the matching, is met by naming merchants as a user or bank would, and by the user's
  manual tests on their own ledger.

## 2026-12-13: `eval` on a fake ledger; choosing the candidates (Phase 8)

- **`eval` settles with a fake ledger:** next to a `ledger.jsonl` (`fixtures/private/`: 138
  bookings, 15 merchants named as users and bank imports name them, one chain as three
  merchants; three of the receipts' shops left out), each parse is settled as `scan --book`
  does. The second request's answers are recorded per answer set and mode in `llm-choice/`, with
  the question, and asked again with `--llm-model` when the question changes. New columns:
  the ledger's merchant and the category; the summary counts the second requests and how often
  an uncertain merchant had the right one among its candidates.
- **Choosing the candidates, ideation:** measured in a prototype on the 30 names the recorded
  answers read (with no keys: the path without a QR code or VAT id), against the fake ledger and
  against it with 80 generic merchants added. The baseline (shared words or trigram Dice, at
  least 0.25, at most 10) missed two: `OBB` (OCR without the umlaut's dots, ledger `ÖBB-..`) and
  a petrol station's franchisee company (the known gap, only keys cover it). **Accents are now dropped
  in the normalized name** (a table of our own; `unicode-normalization`/`deunicode` would add a
  crate for the same); `OBB Personenverkehr AG` is then found by its name. Folding umlauts to
  `ae`/`oe`/`ue` did not help (OCR drops the dots). Jaro-Winkler per word missed 5. With 95
  merchants the baseline brought 5.4 candidates on average, 4.4 at a threshold of 0.35 with
  nothing missed; 0.25 stays, since recall matters more than prompt tokens. So no crate.
- **The second request now says how many purchases the shares are of** (`33 purchases:
  Groceries 90%, ..`), and the prompt prefers the merchant bought from more often among equally
  fitting ones: of 40 questions about Spar receipts (4 answer sets, 5 receipts, 2 modes) the
  model picked `SPAR Gourmet` (2 bookings, Groceries 100%) over `Spar` (33) in 14 before, 6
  after (2 none). Single samples at the model's default temperature: the same question got
  different answers in the two modes.
- **Result** (qwen3.5:9b, its first request offered the ledger's categories; 17 receipts, with
  and without QR codes): the ledger's merchant right in 33 of 34 parses, the category in 34 of
  34; the right merchant was among the candidates whenever the merchant was uncertain (10 of
  10 per mode, 2.0 candidates); the second request ran for 11 of 17 receipts and changed the
  category once. Nothing wrong would have been booked: every miss went to review. The price is
  review: a merchant picked among candidates is always reviewed (10 of 13 otherwise right
  receipts went to review), once per name, since the name read is then a key.
- **An expected value corrected:** the dm receipt (food pouches, chocolate) is Groceries, as the
  model said, not dm's usual Drugstore: what was bought decides.

## 2026-12-13: The server (Phase 9; VERIFY axum, ntfy)

- **axum 0.8.9** (VERIFY, docs.rs): current (released 2026-04), maintained, no advisories
  (`cargo audit`). Paths are `/{id}`. Its extractors take at most 2 MB by default
  (`DefaultBodyLimit`), too little for a phone's photo: the upload route takes 32 MiB.
- **`zettel-scan-io`**, a crate of its own: the CLI's I/O (photos decoded upright and encoded,
  the LLM's streamed requests, flows run on files and HTTP, the configured backend, the ledger
  look-up) moved there, so that CLI and server run the same code; library errors as a
  `thiserror` enum. The CLI keeps its dry run as a wrapper around the shared executor.
- **Blocking I/O on threads, not async flows:** one worker thread reads the receipts, one at a
  time, oldest first (OCR and the LLM each take the CPU); booking, edits and retries run on
  tokio's blocking threads, so the API answers them with the result (booked, or the backend's
  error). Backend writes take a lock, so that a duplicate check sees the booking before it. The
  blocking HTTP clients are built and dropped outside the runtime.
- **Receipts as files, no database:** a directory per receipt (`upload`, `receipt.jpg`,
  `receipt.json`), the record replaced atomically (written aside, renamed). A user has hundreds
  of receipts a year; the list reads every record (an index when that gets slow). After a stop,
  a receipt being read is read again; one being booked fails ("may have been booked"), and
  booking it again checks for a duplicate.
- **States:** queued, reading, needs review, booking, booked, failed. A failed receipt keeps
  what was read, so that it can be edited and booked, or retried (read again if it was not
  read, else booked if it may be). A receipt goes to review with a blocking reason, a booking
  of the same day and amount (unless confirmed), or `auto_book` off; confirming books it
  whatever its reasons. A value missing for the booking (such as no account for the payment
  method) fails it when read and refuses its confirmation (`422`).
- **Configuration:** `auto_book` (default off) and `notify` join `Config`: settings of the user,
  which the web app's settings (Phase 10) will edit. Where the server listens, its data, the
  models and its address are command-line options. **Secrets** come from the environment, the
  CLI's names plus `ZETTEL_SCAN_TOKEN` (the API) and `ZETTEL_SCAN_NTFY_TOKEN`; writable secret
  storage comes when the settings edit them.
- **Authentication:** one bearer token (at least 16 characters, compared in constant time);
  plain HTTP, behind a reverse proxy with TLS. A browser's login (Phase 10) is decided then.
- **ntfy** (VERIFY, docs.ntfy.sh, "Publish as JSON", "Access tokens"): a JSON message
  (`topic`, `title`, `message`, `click`) posted to the server's root URL with its slash, not to
  the topic's; an access token as `Authorization: Bearer`. JSON, since a title with umlauts in
  a header needs RFC 2047 encoding where a client sends no UTF-8. Tested against a fake
  listener only, not a real ntfy.
  Only receipts the worker read are notified, not the user's own actions.
- **Not yet:** an LLM answer that does not parse fails the receipt (retry asks
  again) instead of `LlmAnswerInvalid`. The ledger's merchants, categories and accounts for the
  review screen come with Phase 10.
- **End to end** (qwen3.5:9b on the host's CPU, minutes per receipt under load; photos posted
  with `curl`, a fake ntfy): into a JSON Lines copy of the fake ledger, a Spar receipt went to
  review (the LLM picked `SPAR Gourmet` among the candidates), was corrected to `Spar` and
  booked once confirmed, with its keys and photo; the next receipt of that shop was found by its
  key and booked by itself; a Hofer receipt whose year was misread (2027) went to review. Into
  the dummy Firefly: two receipts booked by themselves with their photos attached, a booked
  one's category edited (Firefly changed), a Hofer receipt over a year old to review and booked
  once confirmed. Each receipt read was notified.

## 2026-12-13: Hosted LLM endpoints refused unless accepted (§4.5)

- `LlmConfig` gains `hosted` (the user accepts that receipt text goes to an endpoint not on a
  private network) and `hosted_photo` (the photo too). Without `hosted` such an endpoint is
  refused when the LLM is set up, so by the CLI and the server alike (`zettel-scan-io`); a
  hosted endpoint without `hosted_photo` gets the text only.
- **Private** by the host's text (core, pure): loopback, RFC 1918, link-local, IPv6 unique
  local, Tailscale's 100.64.0.0/10, IPv4-mapped IPv6 by its IPv4; `localhost`, names without a
  dot (a container's, the LAN's search domain), and `.local`, `.localhost`, `.internal`,
  `.lan`, `.home.arpa`, `.ts.net` (Tailscale's MagicDNS). Any other name is resolved, private
  if all its addresses are, so that a user's own domain on the LAN needs no `hosted`. A name
  that does not resolve is refused, since it cannot be told, unless `hosted`. A guard against
  sending receipts somewhere by mistake, not against an attacker's DNS.
- WireGuard has no range of its own; its usual addresses are RFC 1918 ones.
- The warning before setting `hosted` belongs to the settings screen (Phase 10); until then
  the error says what is sent and how to accept it.
