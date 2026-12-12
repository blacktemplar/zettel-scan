# Fixtures

Receipts to test the pipeline on. Never commit a real receipt's photo or a real RKSV signature:
fixtures from real receipts go in `private/` (gitignored, same layout), which the golden tests skip
(their snapshots would be committed) and `zettel-scan-cli eval` reads.

- `ocr/<name>.<engine>.json`: an engine's `OcrResult` of receipt `<name>` (see `docs/ocr-json.md`);
  `synthetic` ones are made by hand. From a photo, with PaddleOCR (after
  `scripts/fetch-paddle-models.sh`; with `--engine ocrs` after `scripts/fetch-ocrs-models.sh`):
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
      "config": { "locale_packs": ["at"], "card_last4_map": {}, "merchant_map": [] },
      "today": "2026-12-10",
      "qr_payloads": [],
      "captured_at": "2026-12-09T07:48:03"
    },
    "expected": {
      "merchant": "Bäckerei Kornfeld",
      "date": "2026-12-09T07:48:03",
      "total": "6.90",
      "payment": "cash"
    }
  }
  ```

  `config` is a `Config` (`card_last4_map` and `merchant_map` may be left out); `today` is the date
  the receipt is parsed on, so that the result does not depend on when the tests run;
  `captured_at` may be `null`. `merchant`, `date` and `total` are `null` where the receipt has
  none; `payment` is `cash`, `debit_card`, `credit_card` or `unknown`.

The golden test (`crates/zettel-scan-locales/tests/golden.rs`) parses every receipt with an
`expected` file from each of its OCR results, checks the expected fields, and compares the whole
`ParsedReceipt` with its snapshot in `crates/zettel-scan-locales/tests/snapshots/`. After a
deliberate change, review the new snapshots and accept them (`cargo insta review`, or rerun with
`INSTA_UPDATE=always`).

`zettel-scan-cli eval` parses every fixture, the private ones included, with each engine's OCR
result, once with the `qr_payloads` and once without (what the OCR alone gives), and prints which
fields each parse got wrong and how many each engine got right. Besides the expected fields it
checks the time (hour and minute) apart from the day, and whether the items add up to the
expected total. A merchant counts as right if the expected name's words are in the parsed one
(`HOFER` in `HOFER KG`). Each recorded LLM answer is run through `extract` as the engine `paddle+<model>`.

A wrong field counts as **caught** (`?`) if a blocking review reason sends the receipt to review,
else as **booked** (`✗`): the summary gives right/caught/booked per field. The category's reasons
do not count, since the fixtures have no merchant rules.
