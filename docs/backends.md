# Booking backends

A booking backend is where receipts end up: a JSON Lines file, Firefly III, later perhaps Actual
Budget or a plain-text ledger. The core talks to all of them through one trait,
`backends::LedgerBackend`, and does no I/O itself: each method returns a **flow** that asks the
platform (CLI, server, app) for one I/O operation at a time.

## Flows (`flow`)

A `Flow<T>` is a value at its current step:

- `Io(op, next)`: perform `op` (an `IoOp`: read a file, append to one, write a blob such as the
  photo, send an HTTP request), then call `next.resume(result)` with its `IoResult`, which gives the next step;
- `Done(value)`;
- `Failed(error)`.

A flow can be resumed only after it asked for an operation, and only once. `Flow::run(perform)`
runs a flow to its end with a function doing the operations; the server can drive the steps
asynchronously instead. Flows are built from the primitives `read_file`, `append_file` and
`write_blob` with `and_then` and `map`.

The platform answers each operation with the result of its kind (`FileContents` or `FileMissing`
for a read, `FileWritten` for a write, `Http(response)` whatever its status) or
`Failed(message)`; another kind fails the flow.

## The trait

| method | does |
|---|---|
| `id` | a short name, such as `jsonl` |
| `capabilities` | what the backend supports (below) |
| `list_accounts` | the accounts receipts can be booked from (if `accounts: FromBackend`) |
| `list_categories` | the categories: the allowed ones (`Fixed`), those used so far (`FreeText`), or none |
| `find_duplicates` | bookings of the same day, amount and currency |
| `book` | books a `BookedReceipt`, with the photo if the backend keeps attachments |
| `update` | applies a `ReceiptPatch` to a booking |
| `list_merchants` | the ledger's merchants (`MerchantRef`: id and name), with the keys the user gave them |
| `bookings_of` | a merchant's newest bookings (by date), newest first: merchant and category |
| `bookings_with_key` | bookings of receipts with a merchant key, at least one per merchant they are booked to |

What the backend does not support fails with `FlowError::Unsupported` or yields nothing; the UI
reads `capabilities()` first and hides what is missing.

| capability | meaning |
|---|---|
| `attachments` | the photo is kept with the booking |
| `categories` | `Fixed` (only those listed), `FreeText`, or `None` |
| `accounts` | `FromBackend` (only those listed) or `FreeText` |
| `duplicate_search` | `find_duplicates` searches |
| `update` | `update` changes bookings |
| `tags` | the booking's tags are kept |
| `merchant_history` | the last three methods work: a receipt's merchant and category come from the ledger (PLAN.md Phase 8) |

A `BookedReceipt`'s merchant is one of the ledger's (`Merchant::Existing`, by its id) or a new one
by name (`Merchant::New`). Its `merchant_keys` (`ledger::MerchantKey`: `register: ..`,
`name: ..`, `vat: ..`) must be kept with the booking and found again by `bookings_with_key`, as a
whole: `name: spar` must not find a booking with `name: spar markt`.

A `BookedReceipt` is made from a parsed receipt and the user's edits by `BookedReceipt::new`: it
needs a merchant, date, total and account (the edited one, else the card's from
`card_last4_map`, else the payment method's from `accounts`). Whether a receipt that needs review
may be booked is the caller's decision: the server books automatically only without blocking
review reasons, and only if `find_duplicates` finds nothing (else `PossibleDuplicate`).

Nothing outside a backend's module knows its types, endpoints or ids: a `BookingId` is an opaque
string.

## JSON Lines (`backends::jsonl`)

```toml
[backend]
kind = "json_lines"
path = "receipts.jsonl"
photo_dir = "photos"      # optional: without it, photos are not kept
```

One JSON object per line, only ever appended:

```json
{"type":"booking","schema_version":1,"id":"20261212T153012.123Z","receipt":{...},"photo":"photos/20261212T153012.123Z.jpg"}
{"type":"patch","schema_version":1,"id":"20261212T153012.123Z","patch":{"category":"Groceries"}}
```

A booking's id is the platform's receipt id; its photo is written first, so a booking never
points to a photo that is missing. A merchant's id is its name; merchants have no keys of their
own, a booking's are in its `merchant_keys`. A booking written before merchant keys has none, its
merchant a new one by name. A patch changes the fields it names; `jsonl::bookings` reads a
file and applies the patches in order. `zettel-scan-cli export receipts.jsonl` prints the bookings
as CSV.

## Firefly III (`backends::firefly`)

```toml
[backend]
kind = "firefly"
base_url = "https://firefly.example.org"
```

The personal access token (Firefly: Options → Profile → OAuth → Personal access tokens) is a
secret: the CLI reads it from `ZETTEL_SCAN_FIREFLY_TOKEN`. `zettel-scan-cli backend --config ..`
lists the asset accounts (with the ids `accounts` and `card_last4_map` need) and the categories,
reading only.

- `book`: `POST /api/v1/transactions`, a withdrawal from the account (`source_id`) to the merchant
  (an existing expense account by `destination_id`, a new one by `destination_name`, which
  Firefly creates), with the category by name (created if new), the tags, the items, the merchant
  keys and what read the receipt in the notes, and the receipt id as
  `external_id`; `error_if_duplicate_hash`, so a repeated request is refused, and the user's rules
  applied. Then the photo: `POST /api/v1/attachments` for the new journal, and
  `POST /api/v1/attachments/{id}/upload` with the JPEG. If attaching fails, the flow fails with
  `NotAttached`, carrying the booking's id: the receipt is booked.
- A booking's id is the transaction's (group) id.
- `find_duplicates`: `GET /api/v1/search/transactions` with
  `type:withdrawal date_on:.. amount:.. currency_is:..`.
- `update`: reads the transaction for its journal id (404: `UnknownBooking`), then
  `PUT /api/v1/transactions/{id}` with the changed fields.
- `list_accounts` (asset accounts) and `list_categories` read every page.
- Merchants are the expense accounts (`list_merchants`: `GET /api/v1/accounts?type=expense`,
  every page). Merchant keys are lines `zettel-scan <key>` in the notes: a booking's, written with
  it, and an expense account's, written by the user (e.g. `zettel-scan name: XY Gastronomie
  GmbH`, `zettel-scan vat: ATU13585627`); other lines are ignored.
- `bookings_of`: `GET /api/v1/accounts/{id}/transactions?type=withdrawal&limit=..`, which gives
  the newest first (checked on 6.7.17).
- `bookings_with_key`: `GET /api/v1/search/transactions` with `type:withdrawal
  notes_contains:"zettel-scan <key>"`, at most 100; the search finds the text inside longer lines
  too, so only bookings with the whole line count.
- A refusal is `FlowError::Rejected` with Firefly's message and the validation errors per field
  (422); 401 says to check the token.

Tests against the dev container's dummy Firefly III (`.devcontainer/README.md`, seeded by
`scripts/seed-firefly-dev.py`) are ignored by default: `cargo test -p zettel-scan-cli --
--ignored`.

`scan --book --dry-run` performs the reads (the duplicate search) and prints the first request
that writes, without its headers; it stops there, as the next ones need its response.

A check (`scripts/check-firefly-confined.sh`, a hook) fails if Firefly is mentioned outside its
module, the backend selection (`config.rs`, `backends.rs`, the CLI's `book.rs`) and docs.

## Booking from the CLI

`scan <photo> --book` saves the extracted receipt and its photo as pending
(`$XDG_DATA_HOME/zettel-scan/pending/<id>.json` and `.jpg`, or `--pending <dir>`), then tries to
book it. A receipt with a blocking review reason or a possible duplicate stays pending, and so
does one of a dry run; the output says how to book it:

```sh
zettel-scan-cli book                      # the pending receipts and why they wait
zettel-scan-cli book <id> --config c.toml --dry-run --confirm --category Drugstore
zettel-scan-cli book <id> --config c.toml --confirm --merchant BIPA --category Drugstore
```

`book <id>` books the saved receipt as it was reviewed: no OCR or LLM runs again. `--merchant`,
`--category`, `--payment` and `--total` correct it (and settle the review reasons about them);
`--confirm` books it despite the others. Once booked, the pending files are removed.

## Writing a backend

1. A module under `crates/zettel-scan-core/src/backends/` with a type implementing
   `LedgerBackend`, built from its part of `BackendConfig` (secrets such as tokens come from the
   platform, never from `Config`).
2. If it needs an operation that `IoOp` lacks, add it to `IoOp` and
   `IoResult`, with a primitive flow in `flow`, and teach the platforms to perform it.
3. Its tests: `backends::tests::contract(&backend, perform)` (book, find the booking as a
   duplicate, update it), and with `merchant_history` also `history_contract` (a booking's
   merchant listed, its booking found by merchant and by whole key), with `perform` simulating the backend's storage (as
   `test_support::MemoryFiles` does for files); `test_support::run_scripted` runs a flow
   against a fixed list of results, to test the operations it asks for and its error paths.
