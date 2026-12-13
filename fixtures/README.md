# Fixtures

Receipts to test the pipeline on. Never commit a real receipt's photo or a real RKSV signature:
fixtures from real receipts go in `private/` (gitignored, same layout), which
`zettel-scan-cli eval` reads too.

- `ocr/<name>.<engine>.json`: an engine's `OcrResult` of receipt `<name>` (see `docs/ocr-json.md`);
  `synthetic` ones are made by hand. From a photo, with PaddleOCR (after
  `scripts/fetch-paddle-models.sh`):
  `zettel-scan-cli ocr <photo> > private/ocr/<name>.paddle.json`; `zettel-scan-cli qr <photo>`
  prints its QR payloads for the `expected` file.
- `llm/<name>.<model>.json`: an LLM's recorded answer (`LlmAnswer`) to the `paddle` OCR result
  of receipt `<name>`: `zettel-scan-cli llm private/ocr/<name>.paddle.json --llm-model <model>
  --llm-record private/llm/<name>.<model>.json` (`docs/llm.md`; a `:` in the model's name
  becomes `-`).
- `expected/<name>.expected.json`: what the pipeline gets besides the OCR result, and the fields
  it must find:

  ```json
  {
    "input": {
      "config": { "card_last4_map": {} },
      "today": "2026-12-10",
      "qr_payloads": [],
      "captured_at": "2026-12-09T07:48:03"
    },
    "expected": {
      "merchant": "Bäckerei Kornfeld",
      "date": "2026-12-09T07:48:03",
      "total": "6.90",
      "payment": "cash",
      "ledger": { "merchant": "Kornfeld", "category": "Groceries" }
    }
  }
  ```

  `config` is a `Config` (each of its fields may be left out); `today` is the date
  the receipt is parsed on, so that the result does not depend on when the tests run;
  `captured_at` may be `null`. `merchant`, `date` and `total` are `null` where the receipt has
  none; `payment` is `cash`, `debit_card`, `credit_card` or `unknown`. `ledger` (optional) is
  what the fake ledger next to the fixture gives: its merchant's name (`null`: a new one) and the
  category.
- `ledger.jsonl` (`private/` only, since its merchants tell where the user shops): a fake ledger
  in the JSON Lines backend's format, written by hand, never a real one: merchants named as a
  user or a bank import names them, with category histories, and some shops left out (new
  merchants).
- `llm-choice/<name>.<model>.<mode>.json`: the recorded second request (`docs/llm.md`) of a
  parse settled with `ledger.jsonl`: the model asked, the question and its answer. `eval
  --llm-model <model>` asks and records those missing, or whose question changed.

`zettel-scan-cli eval` runs every recorded LLM answer of a fixture with a `paddle` OCR result
(the private ones included) through `extract`, as the engine `paddle+<model>`, once with the
`qr_payloads` and once without (what the OCR alone gives), and prints which fields each got wrong
and how many each model got right. Besides the expected fields it checks the time (hour and
minute) apart from the day, and whether the items add up to the expected total. A merchant counts
as right if the expected name's words are in the extracted one (`HOFER` in `HOFER KG`, umlauts
as OCR reads them). The `synthetic` fixtures, made for the rule extraction that the LLM
replaced, have no recorded answers; they remain examples of OCR results.

Next to a `ledger.jsonl`, each parse is settled with it as `scan --book` does (the second request's
answer read from `llm-choice/`; one neither recorded nor asked shows as `choice unasked`), and
the ledger's merchant (column `ledger`) and the category are checked; the summary counts the
second requests and how many changed the first request's category, and for the parses whose
merchant was uncertain, how often the expected one was among the candidates (and how many there
were on average).

A wrong field counts as **caught** (`?`) if a blocking review reason sends the receipt to review,
else as **booked** (`✗`): the summary gives right/caught/booked per field. Without a ledger the
category's reasons do not count, since a ledger would settle it. Each row lists the reasons that send the
receipt to review; a receipt with every field (but the items) right that goes to review all the
same is a **false alarm**, counted per engine in the summary.
