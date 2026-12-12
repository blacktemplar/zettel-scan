//! Locale packs: a country's currency, formats and receipt keywords, documented in
//! `docs/locale-packs.md`.

use std::{fmt, sync::LazyLock};

use jiff::{
    civil::{self, Date, Time},
    fmt::strtime::{self, BrokenDownTime},
};
use regex::{Regex, RegexBuilder};
use serde::Deserialize;

use crate::{
    normalize::{Keyword, NormalizedText},
    qr::ReceiptQrParser,
    receipt::{CardLast4, PaymentMethod},
};

/// A country's currency, formats and receipt keywords. Deserializing validates it (see
/// [`PackError`]) and rejects unknown keys.
#[derive(Debug, Clone, Deserialize)]
#[serde(try_from = "RawPack")]
pub struct LocalePack {
    code: String,
    currency: String,
    date_formats: Vec<DateFormat>,
    total_keywords: Vec<Keyword>,
    total_exclude: Vec<Keyword>,
    item_exclude: Vec<Keyword>,
    merchant_skip: Vec<Regex>,
    cash: Vec<Keyword>,
    change: Vec<Keyword>,
    debit: Vec<Keyword>,
    credit: Vec<Keyword>,
    card_last4_patterns: Vec<Regex>,
    payment_words: PaymentWords,
}

/// A pack's payment keywords as written in the pack (not normalized), e.g. to tell a model.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PaymentWords {
    pub cash: Vec<String>,
    /// Labels of the change given back.
    pub change: Vec<String>,
    pub debit: Vec<String>,
    pub credit: Vec<String>,
}

impl LocalePack {
    /// The pack's code: an ISO 3166-1 alpha-2 country code in lowercase, e.g. `at`.
    pub fn code(&self) -> &str {
        &self.code
    }

    /// The ISO 4217 code of the country's currency, e.g. `EUR`.
    pub fn currency(&self) -> &str {
        &self.currency
    }

    /// The payment keywords as written in the pack.
    pub fn payment_words(&self) -> &PaymentWords {
        &self.payment_words
    }

    /// The formats dates are printed in, at least one.
    pub fn date_formats(&self) -> &[DateFormat] {
        &self.date_formats
    }

    /// Whether `text` labels the total: it contains a total keyword and no excluded one (such as
    /// `ZWISCHENSUMME` or `MWST`).
    pub fn is_total_label(&self, text: &NormalizedText) -> bool {
        contains_any(text, &self.total_keywords) && !self.is_total_excluded(text)
    }

    /// Whether `text` contains a `total_exclude` keyword (such as `ZWISCHENSUMME` or `MWST`): its
    /// row is neither the total nor an item.
    pub fn is_total_excluded(&self, text: &NormalizedText) -> bool {
        contains_any(text, &self.total_exclude)
    }

    /// Whether `text` contains an `item_exclude` keyword (such as `PFAND`): its row is no item,
    /// though its amount is part of the total.
    pub fn is_item_excluded(&self, text: &NormalizedText) -> bool {
        contains_any(text, &self.item_exclude)
    }

    /// Whether `text` (as recognized, not normalized) is no merchant name: a `merchant_skip`
    /// pattern (such as a street or a VAT id) matches it.
    pub fn is_merchant_skipped(&self, text: &str) -> bool {
        self.merchant_skip
            .iter()
            .any(|pattern| pattern.is_match(text))
    }

    /// The payment method `texts` (typically all rows of a receipt) name.
    ///
    /// Card keywords win over cash keywords, since card receipts often print cash words too
    /// (`GEGEBEN BANKOMAT`, `RÜCKGELD 0,00`). Debit and credit keywords both found (as in
    /// `VISA DEBIT`) make the match [`PaymentMatch::Ambiguous`].
    pub fn payment<'a>(&self, texts: impl IntoIterator<Item = &'a NormalizedText>) -> PaymentMatch {
        let (mut cash, mut debit, mut credit) = (false, false, false);
        for text in texts {
            cash |= contains_any(text, &self.cash);
            debit |= contains_any(text, &self.debit);
            credit |= contains_any(text, &self.credit);
        }
        match (cash, debit, credit) {
            (_, true, true) => PaymentMatch::Ambiguous,
            (_, true, false) => PaymentMatch::Found(PaymentClass::DebitCard),
            (_, false, true) => PaymentMatch::Found(PaymentClass::CreditCard),
            (true, false, false) => PaymentMatch::Found(PaymentClass::Cash),
            (false, false, false) => PaymentMatch::NotFound,
        }
    }

    /// Whether `text` names a payment: it contains a cash, debit or credit keyword, and no change
    /// keyword (`ZAHLUNG BAR`, `Gegeben Bankomat`; not `Rückgeld`).
    pub fn is_payment_label(&self, text: &NormalizedText) -> bool {
        [&self.cash, &self.debit, &self.credit]
            .into_iter()
            .any(|keywords| contains_any(text, keywords))
            && !self.is_change_label(text)
    }

    /// Whether `text` contains a change keyword (`RÜCKGELD`): its amount is the change given back.
    pub fn is_change_label(&self, text: &NormalizedText) -> bool {
        contains_any(text, &self.change)
    }

    /// The last four digits of the card printed in `text` (as recognized, not normalized), by the
    /// first card pattern whose first participating group captures exactly four ASCII digits.
    pub fn card_last4(&self, text: &str) -> Option<CardLast4> {
        self.card_last4_patterns.iter().find_map(|pattern| {
            pattern.captures_iter(text).find_map(|captures| {
                CardLast4::new(captures.iter().skip(1).flatten().next()?.as_str())
            })
        })
    }
}

/// A locale pack with the parser of its country's receipt QR code, if it has one.
pub struct Locale {
    pack: LocalePack,
    qr: Option<Box<dyn ReceiptQrParser + Send + Sync>>,
}

impl Locale {
    pub fn new(pack: LocalePack, qr: Option<Box<dyn ReceiptQrParser + Send + Sync>>) -> Self {
        Locale { pack, qr }
    }

    pub fn pack(&self) -> &LocalePack {
        &self.pack
    }

    pub fn qr_parser(&self) -> Option<&(dyn ReceiptQrParser + Send + Sync)> {
        self.qr.as_deref()
    }
}

impl fmt::Debug for Locale {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Locale")
            .field("pack", &self.pack.code)
            .field("qr", &self.qr.is_some())
            .finish()
    }
}

/// The locales a receipt may be from, at least one, in order of preference.
#[derive(Debug)]
pub struct LocaleSet {
    first: Locale,
    rest: Vec<Locale>,
}

impl LocaleSet {
    /// The set of `locales`; `None` if there are none.
    pub fn new(locales: Vec<Locale>) -> Option<Self> {
        let mut locales = locales.into_iter();
        Some(LocaleSet {
            first: locales.next()?,
            rest: locales.collect(),
        })
    }

    /// The most preferred locale.
    pub fn first(&self) -> &Locale {
        &self.first
    }

    /// The locales in order of preference; never empty.
    pub fn iter(&self) -> impl Iterator<Item = &Locale> {
        std::iter::once(&self.first).chain(&self.rest)
    }
}

fn contains_any(text: &NormalizedText, keywords: &[Keyword]) -> bool {
    keywords.iter().any(|keyword| text.contains(keyword))
}

/// A payment method a pack's keywords name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PaymentClass {
    Cash,
    DebitCard,
    CreditCard,
}

impl From<PaymentClass> for PaymentMethod {
    fn from(class: PaymentClass) -> Self {
        match class {
            PaymentClass::Cash => PaymentMethod::Cash,
            PaymentClass::DebitCard => PaymentMethod::DebitCard,
            PaymentClass::CreditCard => PaymentMethod::CreditCard,
        }
    }
}

/// What [`LocalePack::payment`] found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PaymentMatch {
    /// No payment keyword.
    NotFound,
    Found(PaymentClass),
    /// Both debit and credit keywords.
    Ambiguous,
}

/// The time of day (`13:49`, `9:05`, without seconds) at the start of `text`, whatever follows.
pub(crate) fn time_at_start(text: &str) -> Option<Time> {
    let captures = TIME_START.captures(text)?;
    let number = |name| -> Option<i8> { captures.name(name)?.as_str().parse().ok() };
    Time::new(number("hour")?, number("minute")?, 0, 0).ok()
}

static TIME_START: LazyLock<Regex> = LazyLock::new(|| {
    // Allowed by AGENTS.md: the pattern is a literal and the tests run it.
    Regex::new(r"^(?<hour>[01]?[0-9]|2[0-3]):(?<minute>[0-5][0-9])")
        .expect("the time pattern is valid")
});

/// The earliest year a printed date is read with.
const MIN_YEAR: i16 = 1000;

/// A validated `jiff` strtime format of a printed date, possibly with a time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DateFormat {
    format: String,
    has_time: bool,
}

impl DateFormat {
    /// The format, e.g. `%d.%m.%Y`.
    pub fn as_str(&self) -> &str {
        &self.format
    }

    /// Whether the format includes a time of day.
    pub fn has_time(&self) -> bool {
        self.has_time
    }

    /// The date (and time, if the format has one) at the start of `text`, with the length of the
    /// text it was read from; `None` if `text` does not start with a valid date in this format
    /// or a digit follows it that does not start a time (so `%d.%m.%y` does not read `10.12.2026`
    /// as `10.12.20`, but `%d.%m.%Y` reads `27.02.202613:49`, as OCR reads a lost space), or the
    /// year is below 1000 (so `%d.%m.%Y` does not read `27.10.25` as the year 25).
    pub fn parse_prefix(&self, text: &str) -> Option<(PrintedDate, usize)> {
        let (parsed, len) = BrokenDownTime::parse_prefix(&self.format, text).ok()?;
        let rest = text.get(len..)?;
        if rest.starts_with(|c: char| c.is_ascii_digit()) && time_at_start(rest).is_none() {
            return None;
        }
        let date = parsed.to_date().ok()?;
        // `%Y` also reads a year of one to three digits.
        if date.year() < MIN_YEAR {
            return None;
        }
        let time = if self.has_time {
            Some(parsed.to_time().ok()?)
        } else {
            None
        };
        Some((PrintedDate { date, time }, len))
    }
}

impl TryFrom<String> for DateFormat {
    type Error = PackError;

    /// Accepts a format that prints a date-time and reads the date back from it.
    fn try_from(format: String) -> Result<Self, Self::Error> {
        // A day, month and year that cannot be mixed up, in the range of two-digit years.
        let probe = civil::date(2034, 11, 28).at(23, 59, 58, 0);
        let parsed = strtime::format(&format, probe)
            .and_then(|printed| BrokenDownTime::parse(&format, printed));
        let parsed = match parsed {
            Ok(parsed) => parsed,
            Err(error) => return Err(PackError::DateFormat { format, error }),
        };
        if parsed.to_date().ok() != Some(probe.date()) {
            return Err(PackError::DateFormatLosesDate(format));
        }
        // `to_time` defaults to midnight, so whether the format has an hour decides.
        let has_time = parsed.hour().is_some() && parsed.to_time().is_ok();
        Ok(DateFormat { format, has_time })
    }
}

/// A date as printed on a receipt, with the time of day if printed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PrintedDate {
    pub date: Date,
    pub time: Option<Time>,
}

/// Why a locale pack is invalid.
#[derive(Debug, Clone)]
pub enum PackError {
    /// The code is not two lowercase ASCII letters.
    Code(String),
    /// The currency is not three uppercase ASCII letters.
    Currency(String),
    NoDateFormats,
    /// `jiff` cannot print a date-time in the format or read it back.
    DateFormat {
        format: String,
        error: jiff::Error,
    },
    /// The format does not give back the date it printed (e.g. it lacks the year).
    DateFormatLosesDate(String),
    NoTotalKeywords,
    /// A keyword has no alphanumeric character.
    EmptyKeyword {
        list: &'static str,
        keyword: String,
    },
    InvalidCardPattern {
        pattern: String,
        error: regex::Error,
    },
    InvalidMerchantSkipPattern {
        pattern: String,
        error: regex::Error,
    },
    /// A card pattern has no capture group for the digits.
    CardPatternWithoutGroup(String),
}

impl fmt::Display for PackError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PackError::Code(code) => {
                write!(f, "code {code:?} is not two lowercase ASCII letters")
            }
            PackError::Currency(currency) => {
                write!(
                    f,
                    "currency {currency:?} is not three uppercase ASCII letters"
                )
            }
            PackError::NoDateFormats => write!(f, "date_formats is empty"),
            PackError::DateFormat { format, error } => {
                write!(f, "date format {format:?} is unusable: {error}")
            }
            PackError::DateFormatLosesDate(format) => {
                write!(f, "date format {format:?} does not contain a full date")
            }
            PackError::NoTotalKeywords => write!(f, "total_keywords is empty"),
            PackError::EmptyKeyword { list, keyword } => {
                write!(f, "keyword {keyword:?} in {list} has no letter or digit")
            }
            PackError::InvalidCardPattern { pattern, error } => {
                write!(f, "card pattern {pattern:?} is invalid: {error}")
            }
            PackError::InvalidMerchantSkipPattern { pattern, error } => {
                write!(f, "merchant_skip pattern {pattern:?} is invalid: {error}")
            }
            PackError::CardPatternWithoutGroup(pattern) => {
                write!(f, "card pattern {pattern:?} has no capture group")
            }
        }
    }
}

impl std::error::Error for PackError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            PackError::DateFormat { error, .. } => Some(error),
            PackError::InvalidCardPattern { error, .. }
            | PackError::InvalidMerchantSkipPattern { error, .. } => Some(error),
            _ => None,
        }
    }
}

/// A pack as written, before validation.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPack {
    code: String,
    currency: String,
    date_formats: Vec<String>,
    total_keywords: Vec<String>,
    total_exclude: Vec<String>,
    item_exclude: Vec<String>,
    merchant_skip: Vec<String>,
    payment: RawPayment,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPayment {
    cash: Vec<String>,
    change: Vec<String>,
    debit: Vec<String>,
    credit: Vec<String>,
    card_last4_patterns: Vec<String>,
}

impl TryFrom<RawPack> for LocalePack {
    type Error = PackError;

    fn try_from(raw: RawPack) -> Result<Self, Self::Error> {
        if !(raw.code.len() == 2 && raw.code.bytes().all(|b| b.is_ascii_lowercase())) {
            return Err(PackError::Code(raw.code));
        }
        if !(raw.currency.len() == 3 && raw.currency.bytes().all(|b| b.is_ascii_uppercase())) {
            return Err(PackError::Currency(raw.currency));
        }
        if raw.date_formats.is_empty() {
            return Err(PackError::NoDateFormats);
        }
        if raw.total_keywords.is_empty() {
            return Err(PackError::NoTotalKeywords);
        }
        let payment = raw.payment;
        let payment_words = PaymentWords {
            cash: payment.cash.clone(),
            change: payment.change.clone(),
            debit: payment.debit.clone(),
            credit: payment.credit.clone(),
        };
        Ok(LocalePack {
            code: raw.code,
            currency: raw.currency,
            date_formats: raw
                .date_formats
                .into_iter()
                .map(DateFormat::try_from)
                .collect::<Result<_, _>>()?,
            total_keywords: keywords("total_keywords", raw.total_keywords)?,
            total_exclude: keywords("total_exclude", raw.total_exclude)?,
            item_exclude: keywords("item_exclude", raw.item_exclude)?,
            merchant_skip: raw
                .merchant_skip
                .into_iter()
                .map(merchant_skip_pattern)
                .collect::<Result<_, _>>()?,
            cash: keywords("payment.cash", payment.cash)?,
            change: keywords("payment.change", payment.change)?,
            debit: keywords("payment.debit", payment.debit)?,
            credit: keywords("payment.credit", payment.credit)?,
            card_last4_patterns: payment
                .card_last4_patterns
                .into_iter()
                .map(card_pattern)
                .collect::<Result<_, _>>()?,
            payment_words,
        })
    }
}

fn keywords(list: &'static str, texts: Vec<String>) -> Result<Vec<Keyword>, PackError> {
    texts
        .into_iter()
        .map(|text| {
            Keyword::new(&text).ok_or(PackError::EmptyKeyword {
                list,
                keyword: text,
            })
        })
        .collect()
}

/// Compiles a `merchant_skip` pattern, case-insensitively.
fn merchant_skip_pattern(pattern: String) -> Result<Regex, PackError> {
    match RegexBuilder::new(&pattern).case_insensitive(true).build() {
        Ok(regex) => Ok(regex),
        Err(error) => Err(PackError::InvalidMerchantSkipPattern { pattern, error }),
    }
}

/// Compiles a card pattern, case-insensitively (`xxxx1234` as well as `XXXX1234`).
fn card_pattern(pattern: String) -> Result<Regex, PackError> {
    let regex = match RegexBuilder::new(&pattern).case_insensitive(true).build() {
        Ok(regex) => regex,
        Err(error) => return Err(PackError::InvalidCardPattern { pattern, error }),
    };
    // The implicit group of the whole match counts too.
    if regex.captures_len() < 2 {
        return Err(PackError::CardPatternWithoutGroup(pattern));
    }
    Ok(regex)
}

#[cfg(test)]
mod tests;
