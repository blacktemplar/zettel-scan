# Booking backends

A booking backend is where receipts end up: a JSON Lines file, Firefly III, later perhaps Actual
Budget or a plain-text ledger. The core talks to all of them through one trait,
`backends::LedgerBackend`, and does no I/O itself: each method returns a **flow** that asks the
platform (CLI, server, app) for one I/O operation at a time.

## Flows (`flow`)

A `Flow<T>` is a value at its current step:

- `Io(op, next)`: perform `op` (an `IoOp`: read a file, append to one, write a blob such as the
  photo), then call `next.resume(result)` with its `IoResult`, which gives the next step;
- `Done(value)`;
- `Failed(error)`.

A flow can be resumed only after it asked for an operation, and only once. `Flow::run(perform)`
runs a flow to its end with a function doing the operations; the server can drive the steps
asynchronously instead. Flows are built from the primitives `read_file`, `append_file` and
`write_blob` with `and_then` and `map`.

The platform answers each operation with the result of its kind (`FileContents` or `FileMissing`
for a read, `FileWritten` for a write) or `Failed(message)`; another kind fails the flow.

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
points to a photo that is missing. A patch changes the fields it names; `jsonl::bookings` reads a
file and applies the patches in order. `zettel-scan-cli export receipts.jsonl` prints the bookings
as CSV.

## Writing a backend

1. A module under `crates/zettel-scan-core/src/backends/` with a type implementing
   `LedgerBackend`, built from its part of `BackendConfig` (secrets such as tokens come from the
   platform, never from `Config`).
2. If it needs an operation that `IoOp` lacks (HTTP for a server), add it to `IoOp` and
   `IoResult`, with a primitive flow in `flow`, and teach the platforms to perform it.
3. Its tests: `backends::tests::contract(&backend, perform)` (book, find the booking as a
   duplicate, update it), with `perform` simulating the backend's storage (as
   `test_support::MemoryFiles` does for files); `test_support::run_scripted` runs a flow
   against a fixed list of results, to test the operations it asks for and its error paths.
