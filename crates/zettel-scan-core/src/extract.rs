//! Extracts a receipt's fields from an LLM's answer and its QR codes, checking the answer against
//! the receipt's text (PLAN.md Phase 6b). The ledger is asked later ([`crate::ledger`]).

use std::sync::LazyLock;

use jiff::{
    ToSpan,
    civil::{Date, DateTime, Time},
};
use regex::Regex;
use rust_decimal::Decimal;

use crate::{
    config::{Config, Currency},
    ledger::{MerchantKey, MerchantName, VatId, vat},
    llm::{LlmAnswer, PaymentAnswer},
    qr::{QrPaymentMethod, QrReceiptData, QrReceiptKind, ReceiptQrParser},
    receipt::{
        CardLast4, Field, FieldSource, LineItem, ParsedReceipt, PaymentMethod, ReceiptInput,
        ReviewReason,
    },
    rows::{self, Row},
};

/// A description is cut to this many characters.
pub(crate) const DESCRIPTION_MAX_CHARS: usize = 100;

/// The confidence of an LLM's value that passed its checks.
const CHECKED_CONFIDENCE: f32 = 0.9;

/// The confidence of an LLM's value that failed a check, or could not be checked.
const UNCHECKED_CONFIDENCE: f32 = 0.5;

/// The confidence of a total derived from the amount handed over and the change.
const DERIVED_CONFIDENCE: f32 = 0.5;

/// Extracts the fields of the receipt in `input` from the LLM's `answer` and the QR codes any of
/// `qr_parsers` reads (in production [`qr::PARSERS`](crate::qr::PARSERS)), with the user's cards
/// and currency of `cfg`. `today` (receipt-local) tells implausible dates.
pub fn extract(
    input: &ReceiptInput,
    answer: &LlmAnswer,
    cfg: &Config,
    qr_parsers: &[&(dyn ReceiptQrParser + Sync)],
    today: Date,
) -> ParsedReceipt {
    let rows = rows::rebuild(&input.ocr);
    let printed = Printed::new(&rows);
    let qr = qr_parsers.iter().find_map(|parser| {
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
    let date = date(
        answer,
        qr.as_ref(),
        input.captured_at,
        &printed,
        today,
        &mut reviews,
    );
    let total = total(answer, qr.as_ref(), &printed, &mut reviews);
    let card_last4 = answer
        .card_last4
        .as_deref()
        .and_then(last4)
        .filter(|card| printed.text.contains(card.as_str()));
    let payment = payment(answer, card_last4.as_ref(), qr.as_ref(), cfg, &mut reviews);
    let merchant = merchant(answer, &mut reviews);
    let merchant_keys = merchant_keys(answer, qr.as_ref(), &printed.text);
    let category = category(answer, &mut reviews);
    let line_items: Vec<LineItem> = answer
        .items
        .iter()
        .map(|item| LineItem {
            text: item.name.clone(),
            amount: item.amount.as_deref().and_then(amount),
        })
        .collect();
    let description = description(merchant.value.as_deref(), answer);
    let currency = answer
        .currency
        .as_deref()
        .and_then(|code| Currency::new(code.trim()))
        .unwrap_or_else(|| cfg.currency.clone())
        .into();
    ParsedReceipt {
        merchant,
        merchant_keys,
        date,
        total,
        currency,
        payment,
        card_last4,
        line_items,
        vat_breakdown: qr.as_ref().map(|qr| qr.vat.clone()).unwrap_or_default(),
        category,
        description,
        ledger: None,
        review_reasons: reviews,
    }
}

/// What is printed on the receipt, to check the LLM's answer against.
struct Printed {
    /// The rows' texts, one per line.
    text: String,
    /// Every amount (digits, a decimal comma or dot, two digits) in the text.
    amounts: Vec<Decimal>,
    /// Every pair of numbers that may be a date's day and month (or month and day), as printed:
    /// `29.06.`, `12/09/20`, `2026-06-29`.
    day_months: Vec<(i8, i8)>,
    /// The numbers (runs of digits) of each line, for dates whose month is a word: `29. Nov.
    /// 2025`, `Nov 29, 2025`.
    line_numbers: Vec<Vec<u32>>,
}

/// An amount anywhere in a text. `[0-9]`, not `\d`, which also matches non-ASCII digits.
static AMOUNT: LazyLock<Regex> = LazyLock::new(|| {
    // Allowed by AGENTS.md: the pattern is a literal and the tests run the regex.
    Regex::new(r"(?:^|[^0-9.,])(-?)([0-9]{1,5})[.,] ?([0-9]{2})(?:[^0-9]|$)")
        .expect("the amount pattern is valid")
});

/// Two numbers of a date, day and month in either order, separated by `.`, `/` or `-`.
static DAY_MONTH: LazyLock<Regex> = LazyLock::new(|| {
    // Allowed by AGENTS.md: the pattern is a literal and the tests run the regex.
    Regex::new(r"(?:^|[^0-9])([0-9]{1,2}) ?[./-] ?([0-9]{1,2})(?:[^0-9]|$)")
        .expect("the day-month pattern is valid")
});

/// An ISO date's month and day.
static ISO_DATE: LazyLock<Regex> = LazyLock::new(|| {
    // Allowed by AGENTS.md: the pattern is a literal and the tests run the regex.
    Regex::new(r"[0-9]{4}-([0-9]{1,2})-([0-9]{1,2})").expect("the ISO date pattern is valid")
});

impl Printed {
    fn new(rows: &[Row]) -> Self {
        let text = rows.iter().map(Row::text).collect::<Vec<_>>().join("\n");
        let mut amounts = Vec::new();
        let mut day_months = Vec::new();
        let mut line_numbers = Vec::new();
        for line in text.lines() {
            line_numbers.push(
                line.split(|c: char| !c.is_ascii_digit())
                    .filter_map(|run| run.parse().ok())
                    .collect(),
            );
            // Overlapping matches (`1,00 2,00`) share the space between them, so each line is
            // searched from every match's end minus one.
            let mut start = 0;
            while let Some(captures) = line.get(start..).and_then(|rest| AMOUNT.captures(rest)) {
                let (Some(whole), Some(units), Some(cents)) =
                    (captures.get(0), captures.get(2), captures.get(3))
                else {
                    break;
                };
                let value = format!("{}.{}", units.as_str(), cents.as_str());
                if let Ok(mut value) = value.parse::<Decimal>() {
                    if captures.get(1).is_some_and(|minus| !minus.is_empty()) {
                        value = -value;
                    }
                    amounts.push(value);
                }
                start += whole.end().saturating_sub(1).max(1);
            }
            let mut start = 0;
            while let Some(captures) = line.get(start..).and_then(|rest| DAY_MONTH.captures(rest)) {
                let (Some(whole), Some(first), Some(second)) =
                    (captures.get(0), captures.get(1), captures.get(2))
                else {
                    break;
                };
                if let (Ok(first), Ok(second)) = (first.as_str().parse(), second.as_str().parse()) {
                    day_months.push((first, second));
                }
                start += whole.end().saturating_sub(1).max(1);
            }
            for captures in ISO_DATE.captures_iter(line) {
                if let (Some(month), Some(day)) = (captures.get(1), captures.get(2))
                    && let (Ok(month), Ok(day)) = (month.as_str().parse(), day.as_str().parse())
                {
                    day_months.push((day, month));
                }
            }
        }
        Printed {
            text,
            amounts,
            day_months,
            line_numbers,
        }
    }

    fn has_amount(&self, amount: Decimal) -> bool {
        self.amounts.contains(&amount)
    }

    /// Whether `date` is printed: its day and month as numbers together, in either order, or
    /// its day and four-digit year on one line, whatever its month looks like (a word in any
    /// language). A two-digit year alone would match too much (`4,25`).
    fn has_date(&self, date: Date) -> bool {
        let (day, month) = (date.day(), date.month());
        let numeric = self
            .day_months
            .iter()
            .any(|&pair| pair == (day, month) || pair == (month, day));
        let (day, year) = (
            u32::from(day.unsigned_abs()),
            u32::from(date.year().unsigned_abs()),
        );
        numeric
            || self
                .line_numbers
                .iter()
                .any(|numbers| numbers.contains(&day) && numbers.contains(&year))
    }
}

/// The amount of an LLM's `text` (`12,34`, `12.34`, `€ 1.234,56`, `-0,50`): its digits, the last
/// `,` or `.` followed by one or two digits the decimal separator, any other a thousands
/// separator; `None` without digits.
fn amount(text: &str) -> Option<Decimal> {
    let kept: String = text
        .chars()
        .filter(|c| c.is_ascii_digit() || matches!(c, ',' | '.' | '-'))
        .collect();
    let negative = kept.contains('-');
    let kept = kept.replace('-', "");
    let decimal_at = kept
        .rfind([',', '.'])
        .filter(|&at| (1..=2).contains(&(kept.len() - at - 1)));
    let digits: String = match decimal_at {
        Some(at) => {
            let units: String = kept[..at].chars().filter(char::is_ascii_digit).collect();
            format!("{units}.{}", &kept[at + 1..])
        }
        None => kept.chars().filter(char::is_ascii_digit).collect(),
    };
    let value: Decimal = digits.parse().ok()?;
    Some(if negative { -value } else { value })
}

/// The date of an LLM's `text`: `YYYY-MM-DD`, else `DD.MM.YYYY` or `DD/MM/YYYY` (two-digit years
/// are of this century).
fn parse_date(text: &str) -> Option<Date> {
    let numbers: Vec<i16> = text
        .split(|c: char| !c.is_ascii_digit())
        .filter(|part| !part.is_empty())
        .filter_map(|part| part.parse().ok())
        .collect();
    let (year, month, day) = match numbers[..] {
        [year, month, day] if year >= 1000 => (year, month, day),
        [day, month, year] if year >= 1000 => (year, month, day),
        [day, month, year] if year < 100 => (2000 + year, month, day),
        _ => return None,
    };
    Date::new(year, i8::try_from(month).ok()?, i8::try_from(day).ok()?).ok()
}

/// The time of an LLM's `text`: `hh:mm`, with or without seconds.
fn parse_time(text: &str) -> Option<Time> {
    let mut parts = text.trim().split(':').map(|part| part.trim().parse::<i8>());
    let (Some(Ok(hour)), Some(Ok(minute))) = (parts.next(), parts.next()) else {
        return None;
    };
    Time::new(hour, minute, 0, 0).ok()
}

/// The last four digits of an LLM's `text`, if it has at least four.
fn last4(text: &str) -> Option<CardLast4> {
    let digits: String = text.chars().filter(char::is_ascii_digit).collect();
    CardLast4::new(digits.get(digits.len().checked_sub(4)?..)?)
}

fn date(
    answer: &LlmAnswer,
    qr: Option<&QrReceiptData>,
    captured_at: Option<DateTime>,
    printed: &Printed,
    today: Date,
    reviews: &mut Vec<ReviewReason>,
) -> Field<DateTime> {
    let is_plausible = |date: Date| date <= today && date >= today.saturating_sub(1.year());
    if let Some(qr) = qr {
        if !is_plausible(qr.datetime.date()) {
            reviews.push(ReviewReason::ImplausibleDate);
        }
        return Field::new(qr.datetime, FieldSource::QrCode, 1.0);
    }
    if let Some(date) = answer.date.as_deref().and_then(parse_date) {
        let time = answer
            .time
            .as_deref()
            .and_then(parse_time)
            .unwrap_or(Time::midnight());
        let mut confidence = CHECKED_CONFIDENCE;
        if !printed.has_date(date) {
            reviews.push(ReviewReason::DateNotPrinted);
            confidence = UNCHECKED_CONFIDENCE;
        }
        if !is_plausible(date) {
            reviews.push(ReviewReason::ImplausibleDate);
            confidence = UNCHECKED_CONFIDENCE;
        }
        return Field::new(date.to_datetime(time), FieldSource::Llm, confidence);
    }
    if let Some(captured_at) = captured_at {
        reviews.push(ReviewReason::DateFromPhoto);
        return Field::new(captured_at, FieldSource::Photo, UNCHECKED_CONFIDENCE);
    }
    reviews.push(ReviewReason::MissingDate);
    Field::none(FieldSource::Llm)
}

fn total(
    answer: &LlmAnswer,
    qr: Option<&QrReceiptData>,
    printed: &Printed,
    reviews: &mut Vec<ReviewReason>,
) -> Field<Decimal> {
    let llm_total = answer.total.as_deref().and_then(amount);
    if let Some(qr) = qr {
        if let Some(llm_total) = llm_total.filter(|&total| total != qr.total) {
            reviews.push(ReviewReason::TotalMismatch {
                qr: qr.total,
                ocr: llm_total,
            });
        }
        return Field::new(qr.total, FieldSource::QrCode, 1.0);
    }
    let given = answer.amount_given.as_deref().and_then(amount);
    // Some receipts print the change negative (`ZURÜCK -15,01`), and models copy the sign.
    let change = answer
        .change
        .as_deref()
        .and_then(amount)
        .map(|change| change.abs());
    let paid = given.map(|given| given - change.unwrap_or_default());
    match (llm_total, paid) {
        (Some(total), paid) => {
            let mut confidence = CHECKED_CONFIDENCE;
            if !printed.has_amount(total) {
                reviews.push(ReviewReason::TotalNotPrinted);
                confidence = UNCHECKED_CONFIDENCE;
            }
            if let Some(paid) = paid.filter(|&paid| paid != total) {
                reviews.push(ReviewReason::PaymentMismatch { paid, total });
                confidence = UNCHECKED_CONFIDENCE;
            }
            Field::new(total, FieldSource::Llm, confidence)
        }
        (None, Some(paid)) => {
            reviews.push(ReviewReason::TotalFromPayment);
            Field::new(paid, FieldSource::Llm, DERIVED_CONFIDENCE)
        }
        (None, None) => {
            reviews.push(ReviewReason::MissingTotal);
            Field::none(FieldSource::Llm)
        }
    }
}

/// The payment method: the user's card's, else the QR code's, else the LLM's, else cash if
/// change was given back.
fn payment(
    answer: &LlmAnswer,
    card: Option<&CardLast4>,
    qr: Option<&QrReceiptData>,
    cfg: &Config,
    reviews: &mut Vec<ReviewReason>,
) -> Field<PaymentMethod> {
    if let Some(account) = card.and_then(|card| cfg.card_last4_map.get(card)) {
        return Field::new(account.kind.into(), FieldSource::Rule, 1.0);
    }
    let qr_payments = qr.map(|qr| qr.payments.as_slice()).unwrap_or_default();
    let qr_cash = qr_payments
        .iter()
        .any(|payment| payment.method == QrPaymentMethod::Cash);
    let qr_non_cash = qr_payments
        .iter()
        .any(|payment| payment.method == QrPaymentMethod::NonCash);
    let llm = match answer.payment {
        Some(PaymentAnswer::Cash) => Some(PaymentMethod::Cash),
        Some(PaymentAnswer::DebitCard) => Some(PaymentMethod::DebitCard),
        Some(PaymentAnswer::CreditCard) => Some(PaymentMethod::CreditCard),
        Some(PaymentAnswer::Other) | None => None,
    };
    let change_given = answer
        .change
        .as_deref()
        .and_then(amount)
        .is_some_and(|change| change > Decimal::ZERO);
    let unknown = |reviews: &mut Vec<ReviewReason>, reason| {
        reviews.push(reason);
        Field::new(PaymentMethod::Unknown, FieldSource::Llm, 0.0)
    };
    match (qr_cash, qr_non_cash, llm) {
        (true, true, _) => unknown(reviews, ReviewReason::AmbiguousPayment),
        (true, false, _) => Field::new(PaymentMethod::Cash, FieldSource::QrCode, 1.0),
        (false, true, Some(PaymentMethod::Cash)) => {
            unknown(reviews, ReviewReason::AmbiguousPayment)
        }
        (false, true, None) => unknown(reviews, ReviewReason::UnknownPayment),
        (false, _, Some(method)) => Field::new(method, FieldSource::Llm, CHECKED_CONFIDENCE),
        (false, false, None) if change_given => {
            Field::new(PaymentMethod::Cash, FieldSource::Rule, CHECKED_CONFIDENCE)
        }
        (false, false, None) => unknown(reviews, ReviewReason::UnknownPayment),
    }
}

/// The merchant: the LLM's, a guess until the ledger is asked.
fn merchant(answer: &LlmAnswer, reviews: &mut Vec<ReviewReason>) -> Field<String> {
    reviews.push(ReviewReason::MerchantGuess);
    let merchant = answer
        .merchant
        .as_deref()
        .map(collapse_spaces)
        .filter(|name| !name.is_empty());
    match merchant {
        Some(name) => Field::new(name, FieldSource::Llm, UNCHECKED_CONFIDENCE),
        None => Field::none(FieldSource::Llm),
    }
}

/// What identifies the merchant besides its name, most specific first: the QR code's register
/// id, the name read, and the VAT ids printed (of the countries whose check is implemented),
/// else the LLM's if valid and its number (without the country prefix) is printed.
fn merchant_keys(
    answer: &LlmAnswer,
    qr: Option<&QrReceiptData>,
    printed: &str,
) -> Vec<MerchantKey> {
    let mut keys: Vec<MerchantKey> = Vec::new();
    let register = qr
        .and_then(|qr| qr.register_id.as_deref())
        .map(str::trim)
        .filter(|id| !id.is_empty());
    keys.extend(register.map(|id| MerchantKey::RegisterId(id.to_owned())));
    let name = answer.merchant.as_deref().and_then(MerchantName::new);
    keys.extend(name.map(MerchantKey::Name));
    let mut vat_ids = vat::find(printed);
    if vat_ids.is_empty() {
        let compact: String = printed
            .chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_uppercase)
            .collect();
        let answered = answer.vat_id.as_deref().and_then(|id| VatId::new(id).ok());
        // the number, since receipts often print it without the country prefix (`CIF B..`)
        vat_ids.extend(answered.filter(|id| compact.contains(&id.as_str()[2..])));
    }
    keys.extend(vat_ids.into_iter().map(MerchantKey::VatId));
    keys.sort();
    keys.dedup();
    keys
}

/// The category: the LLM's suggestion, to review until the ledger is asked.
fn category(answer: &LlmAnswer, reviews: &mut Vec<ReviewReason>) -> Field<String> {
    match answer.category.clone() {
        Some(category) => {
            reviews.push(ReviewReason::CategorySuggested);
            Field::new(category, FieldSource::Llm, UNCHECKED_CONFIDENCE)
        }
        None => {
            reviews.push(ReviewReason::NoCategory);
            Field::none(FieldSource::Llm)
        }
    }
}

/// `"{merchant}: {summary}"`, the summary being the LLM's, else its items' names; at most
/// [`DESCRIPTION_MAX_CHARS`] characters.
fn description(merchant: Option<&str>, answer: &LlmAnswer) -> String {
    let summary = match answer.summary.as_deref().map(str::trim) {
        Some(summary) if !summary.is_empty() => summary.to_owned(),
        _ => answer
            .items
            .iter()
            .map(|item| item.name.trim())
            .filter(|name| !name.is_empty())
            .collect::<Vec<_>>()
            .join(", "),
    };
    let description = match (merchant, summary.is_empty()) {
        (Some(merchant), false) => format!("{merchant}: {summary}"),
        (Some(merchant), true) => merchant.to_owned(),
        (None, _) => summary,
    };
    truncate(&description, DESCRIPTION_MAX_CHARS)
}

/// `text`, or its first `max - 1` characters and `…` if it is longer than `max`.
fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut truncated: String = text.chars().take(max - 1).collect();
    truncated.truncate(truncated.trim_end().len());
    truncated.push('…');
    truncated
}

/// `text` trimmed, with each run of whitespace replaced by one space.
fn collapse_spaces(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests;
