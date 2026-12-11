# Locale packs

A locale pack holds what is specific to one country's receipts: the currency, how dates are
printed, and the words that label the total and name the payment method. Packs are data (TOML),
so supporting a country needs no new parsing code. A country can also have its own receipt QR code
parser (Austria: RKSV, Germany: DSFinV-K); that one is code. Amounts need no pack key: `1,49` and
`1.49` are read in every locale.

The built-in packs are in `crates/zettel-scan-locales/packs/<code>.toml`.

## Format

```toml
code = "at"                 # ISO 3166-1 alpha-2, lowercase; also the file name
currency = "EUR"            # ISO 4217
# jiff strtime syntax (https://docs.rs/jiff/latest/jiff/fmt/strtime/); those with a time first
date_formats = ["%d.%m.%Y %H:%M:%S", "%d.%m.%Y %H:%M", "%d.%m.%Y", "%d.%m.%y"]
total_keywords = ["SUMME", "GESAMT", "ZU ZAHLEN"]   # label the total's row
total_exclude = ["ZWISCHENSUMME", "MWST"]           # rows with these are never the total
item_exclude = ["PFAND"]    # rows that are no items but part of the total, such as deposit
# regexes (case-insensitive) of header rows that are not the merchant's name
merchant_skip = ['\bATU\s?\d{8}\b', '\b(TEL|FAX)\b', '^\s*\d{4}\s+\p{L}']

[payment]
cash = ["BAR", "GEGEBEN", "RÜCKGELD"]
change = ["RÜCKGELD", "RESTGELD", "ZURÜCK"]   # label the change given back
debit = ["BANKOMAT", "MAESTRO"]
credit = ["VISA", "MASTERCARD"]
card_last4_patterns = ['\*{2,}\s?(\d{4})', 'X{4,}\s?(\d{4})']
```

Every key is required (write `[]` for an empty list), and unknown keys are rejected, so a typo
fails loudly instead of being ignored. Loading also checks that:

- `date_formats` is not empty, and each format prints a date and reads the full date back (a
  format without the year, or with a time zone, which receipts don't have, is rejected);
- `total_keywords` is not empty, and no keyword is without letters or digits;
- each `merchant_skip` pattern is a valid [regex](https://docs.rs/regex/latest/regex/#syntax);
- each card pattern is a valid [regex](https://docs.rs/regex/latest/regex/#syntax) with a capture
  group.

## How keywords match

Keywords and receipt text are both normalized before matching:

- case is ignored;
- `Ä`, `AE` and `A` are the same (likewise `Ö`/`OE`/`O`, `Ü`/`UE`/`U`), so `RÜCKGELD` matches
  `Rueckgeld` and `RUCKGELD` (OCR often loses umlaut dots); `ß` matches `SS`;
- `0` matches `O`, `1`, `I` and `l` match each other, and so do `M` and `N` (OCR confuses them);
- punctuation and spaces only separate words: `EC KARTE` matches `EC-Karte:`.
- a keyword word of five or more characters also matches with one character misread or missing
  (`SUMME` matches `SAMME` and `SMME`, not `SUMMEN`); shorter ones (`BAR`, `MWST`) match exactly;
- single letters separated by one space each are one word: `BAR` matches `B a r`, printed
  letter-spaced.

A keyword matches **whole words** only: `BAR` matches `BAR 20,00` but not `BARILLA`, and
`SUMME` does not match `ZWISCHENSUMME` (so list compound words such as `GESAMTSUMME` on their own).
A keyword of several words matches them in order: `ZU ZAHLEN` matches `Summe zu zahlen:`.

Writing keywords in uppercase with umlauts, as printed, is the convention.

**Payment method:** all rows of a receipt are searched. Debit and credit keywords both found (as in
`Debit Mastercard`) make the method ambiguous, so the receipt goes to review unless the card's last
digits map to an account. Card keywords win over cash keywords, because card receipts often print
cash words too (`Gegeben Bankomat`, `Rückgeld 0,00`); so a word that appears on card receipts of
the country belongs in neither list.

**Total from the payment:** if no total row is read (its label covered or misread), the total
is the first amount paid (a row with a cash, debit or credit keyword and no `change` keyword:
`ZAHLUNG BAR 41,22`) less the change in the three rows after it (`RÜCKGELD 10,00`), and goes to
review.

**Card digits** are searched in the text as recognized (not normalized), case-insensitively; the
first capture group that took part in the match must be exactly four ASCII digits.

**Dates** must stand at the start of the text tried and must not be followed by a digit. List
formats with a time before the date-only ones: `%d.%m.%Y` also reads the date of
`10.12.2026 14:30`, so the first format that matches should be the most complete. A date followed by a
digit is not read, unless a time starts there (`27.02.202613:49`). A year below 1000
is never read, so `%d.%m.%Y` leaves `27.10.25` to a later `%d.%m.%y`.

**Merchant:** without a rule of the user's merchant map, the merchant is guessed as the first of
the top rows that has a few letters, no amount and no date, and that no `merchant_skip` pattern
matches. Patterns match the text as recognized, ignoring case; list what heads receipts besides the
shop's name: VAT ids, phone numbers, streets, postcodes, greetings.

## Adding a country

1. Write `crates/zettel-scan-locales/packs/<code>.toml`. Start from the pack of a similar country
   and collect the words from real receipts: the total's label, the payment lines of cash, debit
   card and credit card receipts, how the card number is masked.
2. Add `<code>` to `BUILTIN` and to the `match` of `builtin()` in
   `crates/zettel-scan-locales/src/lib.rs` (a test fails until both list every file in `packs/`).
3. Add tests like those of `at` and `de` in `crates/zettel-scan-locales/src/tests.rs` with lines
   from real receipts (made up or anonymized: never commit real receipts).
4. If the country's receipts carry a machine-readable QR code with the total and the date,
   implement `zettel_scan_core::qr::ReceiptQrParser` for it in
   `crates/zettel-scan-locales/src/qr/<code>.rs` and return it from `qr::parser()`. It must return
   `None`, never panic, on anything that is not a well-formed code; test it with made-up payloads
   (never a real receipt's signature).
