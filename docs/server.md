# The server

`zettel-scan-server` takes photos of receipts, reads them (QR codes, OCR, the LLM, the checks,
the ledger), books those with nothing doubtful if `auto_book` is on, and keeps the others on a
review list until the user confirms them. It tells the user of each receipt read through ntfy.

```sh
ZETTEL_SCAN_TOKEN=$(openssl rand -hex 32) \
ZETTEL_SCAN_FIREFLY_TOKEN=... \
zettel-scan-server --config config.toml --data /var/lib/zettel-scan \
    --models ~/.cache/zettel-scan/paddle --listen 127.0.0.1:8080 \
    --url https://receipts.example.org
```

- `--config`: the configuration, the same TOML as the CLI's (`docs/backends.md`, `docs/llm.md`);
  the server needs `[backend]` and `[llm]`.
- `--data`: where the receipts are kept, a directory per receipt in `receipts/`: the photo as
  uploaded (`upload`), the receipt cut from it (`receipt.jpg`) and its record (`receipt.json`).
- `--models`: PaddleOCR's models (`scripts/fetch-paddle-models.sh`).
- `--listen`: default `127.0.0.1:8080`. The server speaks plain HTTP: put it behind a reverse
  proxy with TLS (Caddy, nginx) before it is reached from beyond the machine, since every
  request carries the token.
- `--url`: its address as the phone reaches it, for links in notifications.
- `--llm-timeout`: seconds to wait for the LLM's reply to start, then for each piece (600).

The receipts survive restarts: one being read when the server stopped is read again; one being
booked fails with a note that it may have been booked (retrying it checks for a duplicate).

## Configuration and secrets

Beside the CLI's settings, the configuration has:

```toml
auto_book = true      # default false: every receipt waits for review

[notify]
kind = "ntfy"
url = "https://ntfy.sh"   # or a self-hosted ntfy
topic = "..."             # on a public server, whoever knows the topic reads the notifications
```

Secrets are never in the configuration; the server reads them from the environment:

| variable | |
|---|---|
| `ZETTEL_SCAN_TOKEN` | the API's bearer token, at least 16 characters (required) |
| `ZETTEL_SCAN_FIREFLY_TOKEN` | Firefly's personal access token, for the `firefly` backend |
| `ZETTEL_SCAN_LLM_API_KEY` | the LLM API's key, if it needs one |
| `ZETTEL_SCAN_NTFY_TOKEN` | ntfy's access token, if the topic needs one |

## A receipt's states

| state | |
|---|---|
| `queued` | uploaded, waiting to be read (one at a time, oldest first) |
| `reading` | being read |
| `needs_review` | read, waiting for the user: a blocking review reason, a possible duplicate, or `auto_book` off |
| `booking` | being booked |
| `booked` | in the ledger: `booking` is the backend's id, `booked` what it holds |
| `failed` | reading or booking failed: `error` says why; `read` if it was read |

## The API

Every route is under `/api` and needs `Authorization: Bearer <ZETTEL_SCAN_TOKEN>`. Errors are
`{"error": "..."}` with their status.

| request | does |
|---|---|
| `POST /api/receipts` | takes a photo, the body a JPEG or PNG (at most 32 MiB): `202` with the receipt, `queued` |
| `GET /api/receipts` | the receipts, newest first, each summed up: state, merchant, date, total, currency, category (edits applied), the blocking review reasons, the error |
| `GET /api/receipts/{id}` | the receipt with everything read (`read.parsed`), the user's edits (`read.edits`), the booking |
| `GET /api/receipts/{id}/photo` | the photo: cut to the paper once read, else as uploaded |
| `PUT /api/receipts/{id}/edits` | replaces the user's edits (`ReceiptEdits` as JSON: `merchant`, `date`, `total`, `payment`, `account`, `category`, `description`); a booked receipt's booking is changed with them (`409` if the backend cannot) |
| `POST /api/receipts/{id}/book` | books a receipt waiting for review or failed, as the user confirmed it (`422` if a value it needs is missing) |
| `POST /api/receipts/{id}/retry` | tries a failed receipt again: reads it again if it was not read, else books it if it may be |

A merchant in the edits is one of the ledger's, `{"id": "..", "name": ".."}`, or a new one's
name, `"Bäckerei Muster"`.

```sh
curl -H "Authorization: Bearer $ZETTEL_SCAN_TOKEN" --data-binary @receipt.jpg \
    https://receipts.example.org/api/receipts
curl -H "Authorization: Bearer $ZETTEL_SCAN_TOKEN" https://receipts.example.org/api/receipts
curl -X POST -H "Authorization: Bearer $ZETTEL_SCAN_TOKEN" \
    https://receipts.example.org/api/receipts/20261213T101500.123Z/book
```

## Notifications

When a receipt is read, the user is told whether it was booked, waits for review (with why) or
failed. Behind the `Notifier` trait; the first is ntfy: a JSON message posted to the server's root URL
(`{"topic", "title", "message", "click"}`), the link `<--url>/receipts/<id>`. A failed
notification is logged, nothing more. Receipts the user books or edits are not notified.
