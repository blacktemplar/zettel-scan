//! Extracts a receipt's fields from its OCR rows and QR codes.

use std::sync::LazyLock;

use jiff::{
    ToSpan,
    civil::{Date, DateTime, Time},
};
use regex::Regex;
use rust_decimal::Decimal;

use crate::{
    config::{Config, MerchantKey, MerchantRule},
    locale::{self, Locale, LocalePack, LocaleSet, PaymentClass, PaymentMatch},
    normalize::NormalizedText,
    qr::{QrPaymentMethod, QrReceiptData, QrReceiptKind},
    receipt::{
        CardLast4, Field, FieldSource, LineItem, ParsedReceipt, PaymentMethod, ReceiptInput,
        ReviewReason,
    },
    rows::{self, Row},
};

/// The confidence of a value read from OCR text whose engine gives no confidence.
const UNKNOWN_OCR_CONFIDENCE: f32 = 0.5;

/// An OCR-only total read with a lower confidence goes to review, unless the items add up to it.
const MIN_TOTAL_CONFIDENCE: f32 = 0.8;

/// The confidence of a total the items add up to.
const CORROBORATED_TOTAL_CONFIDENCE: f32 = 0.95;

/// How far the items' sum may be off the total and still corroborate it.
const ITEM_SUM_TOLERANCE: Decimal = Decimal::from_parts(5, 0, 0, false, 2);

/// The confidence of a total derived from the payment rows: always below
/// [`MIN_TOTAL_CONFIDENCE`], so that it goes to review unless the items add up to it.
const PAYMENT_TOTAL_CONFIDENCE: f32 = 0.5;

/// The change is looked for in this many rows after the payment.
const CHANGE_MAX_ROWS: usize = 3;

/// The confidence of a payment method found by keywords.
const KEYWORD_PAYMENT_CONFIDENCE: f32 = 0.8;

/// The confidence of a date taken from the photo.
const PHOTO_DATE_CONFIDENCE: f32 = 0.3;

/// The confidence of a merchant guessed from the receipt's text.
const MERCHANT_GUESS_CONFIDENCE: f32 = 0.5;

/// Merchant patterns are tried on this many top rows.
const MERCHANT_PATTERN_ROWS: usize = 5;

/// The merchant is guessed from this many top rows.
const MERCHANT_GUESS_ROWS: usize = 8;

/// A merchant guess needs at least this many letters.
const MERCHANT_MIN_LETTERS: usize = 3;

/// The description lists this many items, the most expensive.
const DESCRIPTION_ITEMS: usize = 3;

/// An item's text in the description is cut to about this many characters.
const DESCRIPTION_ITEM_CHARS: usize = 20;

/// The description's maximum length in characters.
pub(crate) const DESCRIPTION_MAX_CHARS: usize = 100;

/// Extracts the fields of the receipt in `input`, with the locale of `locales` that reads it
/// best: the one whose QR parser reads a QR code, else the one with the fewest blocking review
/// reasons, else with the fewest reasons, else the first.
///
/// `today` is the date the receipt is parsed on (receipt-local), to tell implausible dates.
pub fn parse(
    input: &ReceiptInput,
    cfg: &Config,
    locales: &LocaleSet,
    today: Date,
) -> ParsedReceipt {
    let rows = rows::rebuild(&input.ocr);
    let parse = |locale| {
        let (qr_read, receipt) = parse_with(locale, &rows, input, cfg, today);
        (Score::of(qr_read, &receipt), receipt)
    };
    let mut best = parse(locales.first());
    for locale in locales.iter().skip(1) {
        let candidate = parse(locale);
        // Strictly better only, so that the first of equals wins.
        if candidate.0 < best.0 {
            best = candidate;
        }
    }
    best.1
}

/// Orders parses of a receipt with different locales: the smallest is the best.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Score {
    qr_unread: bool,
    blocking: usize,
    reasons: usize,
}

impl Score {
    fn of(qr_read: bool, receipt: &ParsedReceipt) -> Self {
        Score {
            qr_unread: !qr_read,
            blocking: receipt
                .review_reasons
                .iter()
                .filter(|reason| reason.is_blocking())
                .count(),
            reasons: receipt.review_reasons.len(),
        }
    }
}

/// Parses the receipt with one locale; also whether its QR parser read a QR code.
fn parse_with(
    locale: &Locale,
    rows: &[Row],
    input: &ReceiptInput,
    cfg: &Config,
    today: Date,
) -> (bool, ParsedReceipt) {
    let receipt = Receipt::new(locale.pack(), rows);
    let qr = locale.qr_parser().and_then(|parser| {
        input
            .qr_payloads
            .iter()
            .find_map(|payload| parser.parse(payload))
    });
    let mut reviews = Vec::new();

    match qr.as_ref().map(|qr| qr.kind) {
        Some(QrReceiptKind::Training) => reviews.push(ReviewReason::TrainingReceipt),
        Some(QrReceiptKind::Cancellation) => reviews.push(ReviewReason::CancellationReceipt),
        Some(QrReceiptKind::Sale) | None => {}
    }
    let date = receipt.date(qr.as_ref(), input.captured_at, today, &mut reviews);
    let ocr_total = receipt
        .ocr_total(qr.as_ref().map(|qr| qr.total))
        .or_else(|| receipt.payment_total());
    let mut items = receipt.items(ocr_total.as_ref().map(|total| total.row));
    if let Some(total) = ocr_total.as_ref().filter(|total| total.from_payment) {
        // A row with the total's amount is the total row whose label was not read.
        items.retain(|item| item.line_item.amount != Some(total.amount));
    }
    let total = total(qr.as_ref(), ocr_total.as_ref(), &items, &mut reviews);
    let card_last4 = receipt.card_last4();
    let payment = receipt.payment(card_last4.as_ref(), qr.as_ref(), cfg, &mut reviews);
    let (merchant, rule) = receipt.merchant(qr.as_ref(), cfg, &mut reviews);
    let line_items: Vec<LineItem> = items
        .iter()
        .filter(|item| item.is_line_item)
        .map(|item| item.line_item.clone())
        .collect();
    let category = category(rule, &mut reviews);
    let description = description(merchant.value.as_deref(), &line_items);

    let parsed = ParsedReceipt {
        merchant,
        date,
        total,
        currency: locale.pack().currency().to_owned(),
        payment,
        card_last4,
        line_items,
        vat_breakdown: qr.as_ref().map(|qr| qr.vat.clone()).unwrap_or_default(),
        category,
        description,
        review_reasons: reviews,
    };
    (qr.is_some(), parsed)
}

impl<T> Field<T> {
    pub(crate) fn new(value: T, source: FieldSource, confidence: f32) -> Self {
        Field {
            value: Some(value),
            source,
            confidence,
        }
    }

    pub(crate) fn none(source: FieldSource) -> Self {
        Field {
            value: None,
            source,
            confidence: 0.0,
        }
    }
}

/// The rows of a receipt with what one locale pack needs of them.
struct Receipt<'a> {
    pack: &'a LocalePack,
    rows: &'a [Row],
    normalized: Vec<NormalizedText>,
}

/// A date printed in a row.
struct DateCandidate {
    row: usize,
    datetime: DateTime,
}

/// The row of the total and its amount.
#[derive(Clone)]
struct OcrTotal {
    row: usize,
    amount: Decimal,
    confidence: Option<f32>,
    /// Whether it was derived from the payment rows, not read from a total row.
    from_payment: bool,
}

/// A row with an amount above the total.
struct ItemRow {
    line_item: LineItem,
    /// Whether it is an item, not a deposit; subtotal and VAT rows are left out altogether.
    is_line_item: bool,
}

impl<'a> Receipt<'a> {
    fn new(pack: &'a LocalePack, rows: &'a [Row]) -> Self {
        let normalized = rows
            .iter()
            .map(|row| NormalizedText::new(row.text()))
            .collect();
        Receipt {
            pack,
            rows,
            normalized,
        }
    }

    fn confidence(&self, row: usize) -> f32 {
        self.rows[row]
            .min_confidence()
            .unwrap_or(UNKNOWN_OCR_CONFIDENCE)
    }

    /// The date: the QR code's, else the printed one (plausible first, then nearest the top or
    /// bottom edge, then the topmost), else the photo's.
    fn date(
        &self,
        qr: Option<&QrReceiptData>,
        captured_at: Option<DateTime>,
        today: Date,
        reviews: &mut Vec<ReviewReason>,
    ) -> Field<DateTime> {
        let is_plausible = |date: Date| date <= today && date >= today.saturating_sub(1.year());
        let field = if let Some(qr) = qr {
            Field::new(qr.datetime, FieldSource::QrCode, 1.0)
        } else if let Some(candidate) = self.dates().min_by_key(|candidate| {
            let edge = candidate.row.min(self.rows.len() - 1 - candidate.row);
            (
                !is_plausible(candidate.datetime.date()),
                edge,
                candidate.row,
            )
        }) {
            Field::new(
                candidate.datetime,
                FieldSource::Ocr,
                self.confidence(candidate.row),
            )
        } else if let Some(captured_at) = captured_at {
            reviews.push(ReviewReason::DateFromPhoto);
            return Field::new(captured_at, FieldSource::Photo, PHOTO_DATE_CONFIDENCE);
        } else {
            reviews.push(ReviewReason::MissingDate);
            return Field::none(FieldSource::Ocr);
        };
        if field.value.is_some_and(|value| !is_plausible(value.date())) {
            reviews.push(ReviewReason::ImplausibleDate);
        }
        field
    }

    /// The dates printed in the rows, top to bottom.
    fn dates(&self) -> impl Iterator<Item = DateCandidate> + '_ {
        self.rows.iter().enumerate().flat_map(move |(row, text)| {
            self.dates_in(text.text())
                .map(move |datetime| DateCandidate { row, datetime })
        })
    }

    /// The dates in `text`, each read at the start of a word with the first format that reads
    /// one there. A date without a time gets the time printed right after it (also without a
    /// space, `27.02.202613:49`) or later in `text`, else midnight.
    fn dates_in<'t>(&'t self, text: &'t str) -> impl Iterator<Item = DateTime> + 't {
        word_starts(text).filter_map(move |start| {
            let rest = &text[start..];
            let (printed, len) = self
                .pack
                .date_formats()
                .iter()
                .find_map(|format| format.parse_prefix(rest))?;
            let time = printed
                .time
                .or_else(|| locale::time_at_start(&rest[len..]))
                .or_else(|| time_in(&rest[len..]))
                .unwrap_or(Time::midnight());
            Some(printed.date.to_datetime(time))
        })
    }

    /// The total's row, of the rows with a total label and a positive amount: the one whose
    /// amount is `qr_total`, else the topmost the items above it add up to, else the one with the
    /// largest amount, the topmost on a tie.
    fn ocr_total(&self, qr_total: Option<Decimal>) -> Option<OcrTotal> {
        // Topmost first: amounts repeated below the total (card slip, tax refund forms) must not
        // move the end of the items down.
        let candidates: Vec<OcrTotal> = self.total_rows().collect();
        qr_total
            .and_then(|qr_total| candidates.iter().find(|total| total.amount == qr_total))
            .or_else(|| {
                candidates
                    .iter()
                    .find(|total| adds_up(&self.items(Some(total.row)), total.amount))
            })
            .or_else(|| {
                candidates
                    .iter()
                    .min_by_key(|total| (std::cmp::Reverse(total.amount), total.row))
            })
            .cloned()
    }

    /// The rows with a total label and a positive amount, top to bottom. A label without an
    /// amount takes that of the row directly above it, else below it, if that row has nothing
    /// else (as receipts print a large total half a line above its label); the total's row is
    /// then the upper of the two.
    fn total_rows(&self) -> impl Iterator<Item = OcrTotal> + '_ {
        self.rows.iter().enumerate().filter_map(|(row, text)| {
            let (amount_row, amount, label) = match text.trailing_amount() {
                Some(found) => (row, found.amount, found.label),
                None => {
                    let (amount_row, amount) = self.lone_amount_beside(row)?;
                    (amount_row, amount, text.text())
                }
            };
            let is_total =
                amount > Decimal::ZERO && self.pack.is_total_label(&NormalizedText::new(label));
            let confidences = [
                text.min_confidence(),
                self.rows[amount_row].min_confidence(),
            ];
            is_total.then_some(OcrTotal {
                row: row.min(amount_row),
                amount,
                confidence: confidences.into_iter().flatten().reduce(f32::min),
                from_payment: false,
            })
        })
    }

    /// The total of a receipt whose total row was not read, from its payment rows: the first
    /// positive amount paid (`ZAHLUNG BAR 41,22`) less the change in the [`CHANGE_MAX_ROWS`] rows
    /// after it (`RÜCKGELD 10,00`), if that leaves a positive amount; with the payment's row and
    /// [`PAYMENT_TOTAL_CONFIDENCE`].
    fn payment_total(&self) -> Option<OcrTotal> {
        let (paid_row, paid) = self.rows.iter().enumerate().find_map(|(row, text)| {
            let found = text.trailing_amount()?;
            let is_paid = found.amount > Decimal::ZERO
                && self
                    .pack
                    .is_payment_label(&NormalizedText::new(found.label));
            is_paid.then_some((row, found.amount))
        })?;
        let change = self.rows[paid_row + 1..]
            .iter()
            .take(CHANGE_MAX_ROWS)
            .find_map(|text| {
                let found = text.trailing_amount()?;
                self.pack
                    .is_change_label(&NormalizedText::new(found.label))
                    // Printed as `-15,01` too.
                    .then_some(found.amount.abs())
            })
            .unwrap_or(Decimal::ZERO);
        let amount = paid - change;
        (amount > Decimal::ZERO).then_some(OcrTotal {
            row: paid_row,
            amount,
            confidence: Some(PAYMENT_TOTAL_CONFIDENCE),
            from_payment: true,
        })
    }

    /// The amount of the row directly above `row`, else below it, if that row has nothing else;
    /// with that row.
    fn lone_amount_beside(&self, row: usize) -> Option<(usize, Decimal)> {
        [row.checked_sub(1), Some(row + 1)]
            .into_iter()
            .flatten()
            .find_map(|beside| {
                let found = self.rows.get(beside)?.trailing_amount()?;
                found.label.is_empty().then_some((beside, found.amount))
            })
    }

    /// The rows with an amount above the total's row (none without one), except those labeled
    /// as total or excluded by `total_exclude`, and quantity rows above their item whose amount is
    /// the unit price (`2 x 0,89`). A row whose label has no word of letters (such
    /// as `2 x 1,49`) takes the text of the row above if that has no amount.
    fn items(&self, total_row: Option<usize>) -> Vec<ItemRow> {
        let Some(total_row) = total_row else {
            return Vec::new();
        };
        let mut items = Vec::new();
        for (index, row) in self.rows[..total_row].iter().enumerate() {
            let Some(found) = row.trailing_amount() else {
                continue;
            };
            let label = NormalizedText::new(found.label);
            if self.pack.is_total_label(&label)
                || self.pack.is_total_excluded(&label)
                || UNIT_PRICE_LABEL.is_match(found.label)
            {
                continue;
            }
            let mut text = found.label.to_owned();
            if !has_word(found.label)
                && let Some(above) = index.checked_sub(1).map(|above| &self.rows[above])
                && above.trailing_amount().is_none()
            {
                text = format!("{} {}", above.text(), found.label)
                    .trim()
                    .to_owned();
            }
            items.push(ItemRow {
                is_line_item: !self.pack.is_item_excluded(&label),
                line_item: LineItem {
                    text,
                    amount: Some(found.amount),
                },
            });
        }
        items
    }

    /// The first card number's last four digits printed.
    fn card_last4(&self) -> Option<CardLast4> {
        self.rows
            .iter()
            .find_map(|row| self.pack.card_last4(row.text()))
    }

    /// The payment method: by the card's digits in the user's cards, else by the QR code's
    /// payments, else by keywords.
    fn payment(
        &self,
        card: Option<&CardLast4>,
        qr: Option<&QrReceiptData>,
        cfg: &Config,
        reviews: &mut Vec<ReviewReason>,
    ) -> Field<PaymentMethod> {
        if let Some(account) = card.and_then(|card| cfg.card_last4_map.get(card)) {
            return Field::new(account.kind.into(), FieldSource::Rule, 1.0);
        }
        let keywords = self.pack.payment(&self.normalized);
        let qr_payments = qr.map(|qr| qr.payments.as_slice()).unwrap_or_default();
        let cash = qr_payments
            .iter()
            .any(|payment| payment.method == QrPaymentMethod::Cash);
        let non_cash = qr_payments
            .iter()
            .any(|payment| payment.method == QrPaymentMethod::NonCash);
        let unknown = |reviews: &mut Vec<ReviewReason>, reason| {
            reviews.push(reason);
            Field::new(PaymentMethod::Unknown, FieldSource::Rule, 0.0)
        };
        match (cash, non_cash, keywords) {
            (true, false, _) => Field::new(PaymentMethod::Cash, FieldSource::QrCode, 1.0),
            (true, true, _) | (_, _, PaymentMatch::Ambiguous) => {
                unknown(reviews, ReviewReason::AmbiguousPayment)
            }
            (false, _, PaymentMatch::Found(class)) if !non_cash || class != PaymentClass::Cash => {
                Field::new(class.into(), FieldSource::Rule, KEYWORD_PAYMENT_CONFIDENCE)
            }
            (false, _, PaymentMatch::Found(_) | PaymentMatch::NotFound) => {
                unknown(reviews, ReviewReason::UnknownPayment)
            }
        }
    }

    /// The merchant and the merchant rule that named it: a rule by the QR code's register id,
    /// else a rule by pattern on the top rows, else a guess.
    fn merchant(
        &self,
        qr: Option<&QrReceiptData>,
        cfg: &'a Config,
        reviews: &mut Vec<ReviewReason>,
    ) -> (Field<String>, Option<&'a MerchantRule>) {
        let register_id = qr.and_then(|qr| qr.register_id.as_deref());
        let by_register = cfg.merchant_map.iter().find(|rule| {
            matches!(&rule.key, MerchantKey::RegisterId(id) if Some(id.as_str()) == register_id)
        });
        let top = &self.rows[..self.rows.len().min(MERCHANT_PATTERN_ROWS)];
        let rule = by_register.or_else(|| {
            cfg.merchant_map.iter().find(|rule| match &rule.key {
                MerchantKey::Pattern(pattern) => top.iter().any(|row| pattern.is_match(row.text())),
                MerchantKey::RegisterId(_) => false,
            })
        });
        if let Some(rule) = rule {
            return (
                Field::new(rule.merchant.clone(), FieldSource::MerchantMap, 1.0),
                Some(rule),
            );
        }
        reviews.push(ReviewReason::MerchantGuess);
        let guess = self.merchant_guess().map_or_else(
            || Field::none(FieldSource::Ocr),
            |row| {
                let confidence = self.confidence(row).min(MERCHANT_GUESS_CONFIDENCE);
                Field::new(
                    collapse_spaces(self.rows[row].text()),
                    FieldSource::Ocr,
                    confidence,
                )
            },
        );
        (guess, None)
    }

    /// The first of the top rows, above the first with an amount, that has some letters, no date
    /// and no `merchant_skip` pattern.
    fn merchant_guess(&self) -> Option<usize> {
        self.rows
            .iter()
            .take(MERCHANT_GUESS_ROWS)
            .take_while(|row| row.trailing_amount().is_none())
            .position(|row| {
                let text = row.text();
                text.chars().filter(|c| c.is_alphabetic()).count() >= MERCHANT_MIN_LETTERS
                    && self.dates_in(text).next().is_none()
                    && !self.pack.is_merchant_skipped(text)
            })
    }
}

/// The total: the QR code's, else the printed one. Flags a mismatch of both, and a printed total
/// read with low confidence that the items' sum does not corroborate.
fn total(
    qr: Option<&QrReceiptData>,
    ocr: Option<&OcrTotal>,
    items: &[ItemRow],
    reviews: &mut Vec<ReviewReason>,
) -> Field<Decimal> {
    if let Some(qr) = qr {
        if let Some(ocr) = ocr
            && ocr.amount != qr.total
        {
            reviews.push(ReviewReason::TotalMismatch {
                qr: qr.total,
                ocr: ocr.amount,
            });
        }
        return Field::new(qr.total, FieldSource::QrCode, 1.0);
    }
    let Some(ocr) = ocr else {
        reviews.push(ReviewReason::MissingTotal);
        return Field::none(FieldSource::Ocr);
    };
    let confidence = ocr.confidence.unwrap_or(UNKNOWN_OCR_CONFIDENCE);
    if adds_up(items, ocr.amount) {
        return Field::new(
            ocr.amount,
            FieldSource::Ocr,
            confidence.max(CORROBORATED_TOTAL_CONFIDENCE),
        );
    }
    if confidence < MIN_TOTAL_CONFIDENCE {
        reviews.push(ReviewReason::LowConfidenceTotal);
    }
    Field::new(ocr.amount, FieldSource::Ocr, confidence)
}

/// Whether there are `items` and they add up to `total`, within [`ITEM_SUM_TOLERANCE`].
fn adds_up(items: &[ItemRow], total: Decimal) -> bool {
    let sum: Decimal = items.iter().filter_map(|item| item.line_item.amount).sum();
    !items.is_empty() && (sum - total).abs() <= ITEM_SUM_TOLERANCE
}

/// The category: the merchant rule's, else none.
fn category(rule: Option<&MerchantRule>, reviews: &mut Vec<ReviewReason>) -> Field<String> {
    match rule.and_then(|rule| rule.category.clone()) {
        Some(category) => Field::new(category, FieldSource::MerchantMap, 1.0),
        None => {
            reviews.push(ReviewReason::NoCategory);
            Field::none(FieldSource::MerchantMap)
        }
    }
}

/// `"{merchant}: {items}"`: the most expensive items' texts, abbreviated, without repeats; at
/// most [`DESCRIPTION_MAX_CHARS`] characters.
fn description(merchant: Option<&str>, items: &[LineItem]) -> String {
    let mut by_amount: Vec<&LineItem> = items.iter().collect();
    // Stable, so equal amounts stay in receipt order.
    by_amount.sort_by_key(|item| std::cmp::Reverse(item.amount));
    let mut items: Vec<String> = Vec::new();
    for text in by_amount.into_iter().map(|item| abbreviate(&item.text)) {
        if items.len() == DESCRIPTION_ITEMS {
            break;
        }
        if !text.is_empty() && !items.contains(&text) {
            items.push(text);
        }
    }
    let description = match (merchant, items.is_empty()) {
        (Some(merchant), false) => format!("{merchant}: {}", items.join(", ")),
        (Some(merchant), true) => merchant.to_owned(),
        (None, _) => items.join(", "),
    };
    truncate(&description, DESCRIPTION_MAX_CHARS)
}

/// `text`'s words with at least two letters and no digit (so no quantities or sizes),
/// title-cased, cut to [`DESCRIPTION_ITEM_CHARS`] characters.
fn abbreviate(text: &str) -> String {
    let words: Vec<String> = text
        .split_whitespace()
        .filter(|word| {
            word.chars().filter(|c| c.is_alphabetic()).count() >= 2
                && !word.chars().any(|c| c.is_numeric())
        })
        .map(|word| {
            let mut chars = word.chars();
            chars
                .next()
                .into_iter()
                .flat_map(char::to_uppercase)
                .chain(chars.flat_map(char::to_lowercase))
                .collect()
        })
        .collect();
    truncate(&words.join(" "), DESCRIPTION_ITEM_CHARS)
}

/// `text`, or its first `max - 1` characters and `…` if it is longer than `max`.
pub(crate) fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut truncated: String = text.chars().take(max - 1).collect();
    truncated.truncate(truncated.trim_end().len());
    truncated.push('…');
    truncated
}

/// `text` trimmed, with each run of whitespace replaced by one space.
pub(crate) fn collapse_spaces(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Whether `text` has a word of at least two letters.
fn has_word(text: &str) -> bool {
    text.split(|c: char| !c.is_alphabetic())
        .any(|word| word.chars().count() >= 2)
}

/// The byte offsets of `text`'s word starts: an ASCII digit or letter after a non-alphanumeric
/// character or the start.
fn word_starts(text: &str) -> impl Iterator<Item = usize> + '_ {
    let mut previous_alphanumeric = false;
    text.char_indices().filter_map(move |(index, c)| {
        let start = !previous_alphanumeric && c.is_ascii_alphanumeric();
        previous_alphanumeric = c.is_alphanumeric();
        start.then_some(index)
    })
}

/// A time of day (`14:30` or `14:30:05`) in `text`, not part of a longer number.
fn time_in(text: &str) -> Option<Time> {
    let captures = TIME.captures(text)?;
    let number = |name| -> Option<i8> { captures.name(name)?.as_str().parse().ok() };
    Time::new(
        number("hour")?,
        number("minute")?,
        number("second").unwrap_or(0),
        0,
    )
    .ok()
}

/// The label of a quantity row whose amount is the unit price: a count, an optional unit and a
/// multiplication sign (`2 x`, `3 Stk *`, `0,5 kg x`).
static UNIT_PRICE_LABEL: LazyLock<Regex> = LazyLock::new(|| {
    // Allowed by AGENTS.md: the pattern is a literal and the tests run it.
    Regex::new(r"^[0-9]+(?:[.,][0-9]+)?\s*(?:\p{L}{1,3}\.?\s*)?[xX*×]$")
        .expect("the unit price pattern is valid")
});

static TIME: LazyLock<Regex> = LazyLock::new(|| {
    // Allowed by AGENTS.md: the pattern is a literal and the tests run it.
    Regex::new(
        r"(?x)
        (?:^|[^0-9:])
        (?<hour>[01]?[0-9]|2[0-3]) : (?<minute>[0-5][0-9]) (?: : (?<second>[0-5][0-9]) )?
        (?:$|[^0-9:])",
    )
    .expect("the time pattern is valid")
});

#[cfg(test)]
mod tests;
