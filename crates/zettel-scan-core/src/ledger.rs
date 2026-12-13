//! The ledger's merchants and their history: what identifies a receipt's merchant
//! ([`MerchantKey`]), which of the ledger's merchants it is, and how its bookings are categorized
//! (PLAN.md Phase 8).

use std::{collections::BTreeMap, fmt, str::FromStr};

use serde::{Deserialize, Serialize};

use crate::{
    backends::LedgerBackend,
    flow::{Flow, sequence},
    llm::{ChoiceAnswer, ChoiceInput},
    receipt::{Field, FieldSource, ParsedReceipt, ReviewReason},
};

mod similar;
pub mod vat;

pub use vat::VatId;

/// A merchant's name, normalized to compare names however printed: lower case, accents of Latin
/// letters dropped (`ö` as `o`, `ß` as `ss`, as OCR often reads them), its words separated by
/// single spaces; dots dropped (`Ges.m.b.H.` is one word), any other character but letters and
/// digits separating words; words with digits (branch numbers) and legal forms (`GmbH`, `AG`,
/// ..) dropped. Never empty.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct MerchantName(String);

/// Words naming a company's legal form, dropped from names. Not `as` or `spa`, which are words
/// of names too.
const LEGAL_FORMS: [&str; 24] = [
    "ab", "ag", "bv", "co", "cokg", "eu", "gbr", "gesmbh", "gmbh", "inc", "kg", "kgaa", "llc",
    "ltd", "mbh", "nv", "og", "ohg", "oy", "plc", "sa", "se", "sl", "srl",
];

impl MerchantName {
    /// `name` normalized; `None` if no word is left.
    pub fn new(name: &str) -> Option<MerchantName> {
        let lower: String = name
            .to_lowercase()
            .chars()
            .filter(|c| *c != '.')
            .flat_map(unaccented)
            .collect();
        let words: Vec<&str> = lower
            .split(|c: char| !c.is_alphanumeric())
            .filter(|word| {
                !word.is_empty()
                    && !word.chars().any(|c| c.is_numeric())
                    && !LEGAL_FORMS.contains(word)
            })
            .collect();
        (!words.is_empty()).then(|| MerchantName(words.join(" ")))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn words(&self) -> impl Iterator<Item = &str> {
        self.0.split(' ')
    }
}

/// `c` (lower case) without its accent; `ß` as `ss`, `æ` as `ae`, `œ` as `oe`.
fn unaccented(c: char) -> impl Iterator<Item = char> {
    let base = match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ą' | 'ă' => 'a',
        'ç' | 'ć' | 'č' => 'c',
        'ď' | 'đ' => 'd',
        'è' | 'é' | 'ê' | 'ë' | 'ę' | 'ě' => 'e',
        'ì' | 'í' | 'î' | 'ï' => 'i',
        'ł' | 'ľ' | 'ĺ' => 'l',
        'ñ' | 'ń' | 'ň' => 'n',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ő' => 'o',
        'ř' | 'ŕ' => 'r',
        'ś' | 'š' | 'ș' | 'ş' => 's',
        'ť' | 'ț' | 'ţ' => 't',
        'ù' | 'ú' | 'û' | 'ü' | 'ů' | 'ű' => 'u',
        'ý' | 'ÿ' => 'y',
        'ź' | 'ż' | 'ž' => 'z',
        'ß' => return ['s', 's'].into_iter().take(2),
        'æ' => return ['a', 'e'].into_iter().take(2),
        'œ' => return ['o', 'e'].into_iter().take(2),
        other => other,
    };
    [base, base].into_iter().take(1)
}

impl fmt::Display for MerchantName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// What identifies a receipt's merchant besides the name the ledger gives it. Ordered from the
/// most specific: a register id names one till, a name as read one way of printing it, a VAT id
/// a whole company (possibly several of the user's merchants).
///
/// Its text form, also in JSON, is `register: <id>`, `name: <name>` or `vat: <id>`
/// ([`FromStr`] normalizes a name and checks a VAT id).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(into = "String", try_from = "String")]
pub enum MerchantKey {
    /// The cash register id of the receipt's QR code.
    RegisterId(String),
    /// The merchant's name as read from the receipt.
    Name(MerchantName),
    VatId(VatId),
}

impl fmt::Display for MerchantKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MerchantKey::RegisterId(id) => write!(f, "register: {id}"),
            MerchantKey::Name(name) => write!(f, "name: {name}"),
            MerchantKey::VatId(id) => write!(f, "vat: {id}"),
        }
    }
}

/// Why a text is no [`MerchantKey`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvalidMerchantKey(pub String);

impl fmt::Display for InvalidMerchantKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "no merchant key (`register: ..`, `name: ..`, `vat: ..`): {:?}",
            self.0
        )
    }
}

impl std::error::Error for InvalidMerchantKey {}

impl FromStr for MerchantKey {
    type Err = InvalidMerchantKey;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let invalid = || InvalidMerchantKey(text.to_owned());
        let (kind, value) = text.split_once(':').ok_or_else(invalid)?;
        let value = value.trim();
        match kind.trim() {
            "register" if !value.is_empty() => Ok(MerchantKey::RegisterId(value.to_owned())),
            "name" => MerchantName::new(value)
                .map(MerchantKey::Name)
                .ok_or_else(invalid),
            "vat" => VatId::new(value)
                .map(MerchantKey::VatId)
                .map_err(|_| invalid()),
            _ => Err(invalid()),
        }
    }
}

impl From<MerchantKey> for String {
    fn from(key: MerchantKey) -> Self {
        key.to_string()
    }
}

impl TryFrom<String> for MerchantKey {
    type Error = InvalidMerchantKey;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        text.parse()
    }
}

/// A merchant of the ledger: its id there, defined by the backend, and its name.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct MerchantRef {
    pub id: String,
    pub name: String,
}

/// A merchant of the ledger with the keys the user gave it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LedgerMerchant {
    pub merchant: MerchantRef,
    pub keys: Vec<MerchantKey>,
}

/// The merchant a receipt is booked to: one of the ledger's, or a new one by its name. In JSON
/// a new one is its name alone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Merchant {
    Existing(MerchantRef),
    New(String),
}

impl Merchant {
    pub fn name(&self) -> &str {
        match self {
            Merchant::Existing(merchant) => &merchant.name,
            Merchant::New(name) => name,
        }
    }
}

/// A booking of the ledger, as far as a merchant's history needs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PastBooking {
    pub merchant: MerchantRef,
    pub category: Option<String>,
}

/// A merchant's history counts its newest this many bookings.
pub const HISTORY_BOOKINGS: u32 = 100;

/// A category less common than this (percent) at a merchant goes to review.
pub const RARE_PERCENT: u32 = 5;

/// At most this many candidates are asked about.
pub const MAX_CANDIDATES: usize = 10;

/// Merchants less similar than this to the name read are no candidates.
const MIN_SIMILARITY: f64 = 0.25;

/// How a merchant's bookings are categorized: each category's count, the most common first
/// (then by name). Bookings without a category do not count.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shares {
    pub counts: Vec<CategoryCount>,
}

/// The number of bookings of a category.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CategoryCount {
    pub category: String,
    pub count: u32,
}

impl Shares {
    /// The shares of `bookings`' categories.
    pub fn of(bookings: &[PastBooking]) -> Shares {
        let mut counts: BTreeMap<&str, u32> = BTreeMap::new();
        for category in bookings
            .iter()
            .filter_map(|booking| booking.category.as_deref())
        {
            *counts.entry(category).or_default() += 1;
        }
        let mut counts: Vec<CategoryCount> = counts
            .into_iter()
            .map(|(category, count)| CategoryCount {
                category: category.to_owned(),
                count,
            })
            .collect();
        // stable: equal counts stay in the order of their names
        counts.sort_by_key(|count| std::cmp::Reverse(count.count));
        Shares { counts }
    }

    /// The number of bookings with a category.
    pub fn total(&self) -> u32 {
        self.counts.iter().map(|count| count.count).sum()
    }

    fn count(&self, category: &str) -> u32 {
        self.counts
            .iter()
            .find(|count| count.category == category)
            .map_or(0, |count| count.count)
    }

    /// Whether `category` is among the most common (no other is more common).
    pub fn is_most_common(&self, category: &str) -> bool {
        let count = self.count(category);
        count > 0
            && self
                .counts
                .first()
                .is_some_and(|first| first.count == count)
    }

    /// Whether `category` is less common than [`RARE_PERCENT`], or there are no bookings with a
    /// category.
    pub fn is_rare(&self, category: &str) -> bool {
        self.count(category) * 100 < RARE_PERCENT * self.total() || self.total() == 0
    }

    /// The shares as text, with the number of bookings they are of, e.g. `19 purchases:
    /// Groceries 84%, Household 10%, Drugstore 5%`; the categories less common than
    /// [`RARE_PERCENT`] summed up as `others`.
    pub fn summary(&self) -> String {
        let total = self.total();
        if total == 0 {
            return "no bookings with a category".to_owned();
        }
        let percent = |count: u32| count * 100 / total;
        let (common, rare): (Vec<&CategoryCount>, Vec<&CategoryCount>) = self
            .counts
            .iter()
            .partition(|count| !self.is_rare(&count.category));
        let mut parts: Vec<String> = common
            .iter()
            .map(|count| format!("{} {}%", count.category, percent(count.count)))
            .collect();
        let others: u32 = rare.iter().map(|count| count.count).sum();
        if others > 0 {
            parts.push(format!("others {}%", percent(others)));
        }
        let purchases = if total == 1 { "purchase" } else { "purchases" };
        format!("{total} {purchases}: {}", parts.join(", "))
    }
}

/// Which of the ledger's merchants a receipt's is, as far as the ledger tells.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolution {
    /// Found by a key or by its name.
    Certain {
        merchant: MerchantRef,
        by: MatchedBy,
    },
    /// The merchants it may be, the likeliest first; none: a new one.
    Uncertain { candidates: Vec<MerchantRef> },
}

/// How a receipt's merchant was found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MatchedBy {
    /// Bookings (or the merchant itself) with this key of the receipt name this merchant alone.
    Key(MerchantKey),
    /// Its name is the one read.
    Name,
    /// The LLM picked it among the candidates.
    Llm,
    /// None is; it is a new merchant.
    New,
}

/// A merchant of the ledger with the shares of its newest bookings' categories.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct History {
    pub merchant: MerchantRef,
    pub shares: Shares,
}

/// What the ledger says of a receipt's merchant and category, see [`settle`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LedgerMatch {
    pub merchant: Merchant,
    pub by: MatchedBy,
    /// Of the merchant's bookings; empty for a new one.
    pub shares: Shares,
    /// The merchants it might have been, if it was not found by key or name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub candidates: Vec<MerchantRef>,
}

/// The merchant the receipt with the keys `keys` (most specific first) and the name read `name`
/// is, given the ledger's `merchants` and the bookings `by_key` with each key: the first that
/// holds of
/// 1. a key whose bookings (and merchants with the key) name one merchant;
/// 2. one merchant's name equal to the name read;
/// 3. else uncertain: the merchants of the keys that named several, and those most similar to
///    the name read, at most [`MAX_CANDIDATES`].
pub fn resolve(
    keys: &[MerchantKey],
    name: Option<&MerchantName>,
    merchants: &[LedgerMerchant],
    by_key: &[Vec<PastBooking>],
) -> Resolution {
    let mut candidates: Vec<MerchantRef> = Vec::new();
    for (key, bookings) in keys.iter().zip(by_key) {
        let mut named: BTreeMap<&str, &MerchantRef> = BTreeMap::new();
        for booking in bookings {
            named.insert(&booking.merchant.id, &booking.merchant);
        }
        for merchant in merchants
            .iter()
            .filter(|merchant| merchant.keys.contains(key))
        {
            named.insert(&merchant.merchant.id, &merchant.merchant);
        }
        match named.into_values().collect::<Vec<_>>().as_slice() {
            [merchant] => {
                return Resolution::Certain {
                    merchant: (*merchant).clone(),
                    by: MatchedBy::Key(key.clone()),
                };
            }
            several => add(&mut candidates, several.iter().copied()),
        }
    }
    let Some(name) = name else {
        return Resolution::Uncertain { candidates };
    };
    let equal: Vec<&MerchantRef> = merchants
        .iter()
        .filter(|merchant| MerchantName::new(&merchant.merchant.name).as_ref() == Some(name))
        .map(|merchant| &merchant.merchant)
        .collect();
    if let [merchant] = equal.as_slice() {
        return Resolution::Certain {
            merchant: (*merchant).clone(),
            by: MatchedBy::Name,
        };
    }
    add(&mut candidates, equal);
    let mut similar: Vec<(f64, &MerchantRef)> = merchants
        .iter()
        .map(|merchant| (similarity(name, merchant), &merchant.merchant))
        .filter(|(score, _)| *score >= MIN_SIMILARITY)
        .collect();
    // stable: equally similar ones stay in the ledger's order
    similar.sort_by(|a, b| b.0.total_cmp(&a.0));
    add(
        &mut candidates,
        similar.into_iter().map(|(_, merchant)| merchant),
    );
    candidates.truncate(MAX_CANDIDATES);
    Resolution::Uncertain { candidates }
}

/// How similar the name read is to `merchant`'s name or the names among its keys.
fn similarity(read: &MerchantName, merchant: &LedgerMerchant) -> f64 {
    let keys = merchant.keys.iter().filter_map(|key| match key {
        MerchantKey::Name(name) => Some(name.clone()),
        MerchantKey::RegisterId(_) | MerchantKey::VatId(_) => None,
    });
    MerchantName::new(&merchant.merchant.name)
        .into_iter()
        .chain(keys)
        .map(|name| similar::similarity(read, &name))
        .fold(0.0, f64::max)
}

/// Appends `merchants` to `candidates`, those not in it yet.
fn add<'a>(
    candidates: &mut Vec<MerchantRef>,
    merchants: impl IntoIterator<Item = &'a MerchantRef>,
) {
    for merchant in merchants {
        if !candidates.iter().any(|other| other.id == merchant.id) {
            candidates.push(merchant.clone());
        }
    }
}

/// Reads what [`resolve`] needs of `backend` for the receipt with the keys `keys` (most specific
/// first) and the name read `name`, and resolves its merchant. The backend must have
/// [`merchant_history`](crate::backends::Capabilities::merchant_history).
pub fn look_up(
    backend: &dyn LedgerBackend,
    keys: Vec<MerchantKey>,
    name: Option<MerchantName>,
) -> Flow<Resolution> {
    let by_key = sequence(
        keys.iter()
            .map(|key| backend.bookings_with_key(key))
            .collect(),
    );
    backend.list_merchants().and_then(move |merchants| {
        by_key.map(move |by_key| resolve(&keys, name.as_ref(), &merchants, &by_key))
    })
}

/// The histories of the merchants of `resolution`: the certain one, or the candidates.
pub fn histories(backend: &dyn LedgerBackend, resolution: &Resolution) -> Flow<Vec<History>> {
    let merchants: Vec<MerchantRef> = match resolution {
        Resolution::Certain { merchant, .. } => vec![merchant.clone()],
        Resolution::Uncertain { candidates } => candidates.clone(),
    };
    let bookings = sequence(
        merchants
            .iter()
            .map(|merchant| backend.bookings_of(merchant, HISTORY_BOOKINGS))
            .collect(),
    );
    bookings.map(move |bookings| {
        merchants
            .into_iter()
            .zip(bookings)
            .map(|(merchant, bookings)| History {
                merchant,
                shares: Shares::of(&bookings),
            })
            .collect()
    })
}

/// The merchants to ask the LLM about (their histories), if a second request can change the
/// receipt: the candidates of an uncertain merchant; a certain one with a history if the
/// receipt's category is not its most common. `None`: nothing to ask.
pub fn question<'a>(
    parsed: &ParsedReceipt,
    resolution: &Resolution,
    histories: &'a [History],
) -> Option<&'a [History]> {
    match resolution {
        Resolution::Certain { .. } => {
            let shares = &histories.first()?.shares;
            let common = parsed
                .category
                .value
                .as_deref()
                .is_some_and(|category| shares.is_most_common(category));
            (shares.total() > 0 && !common).then_some(histories)
        }
        Resolution::Uncertain { .. } => (!histories.is_empty()).then_some(histories),
    }
}

/// What the LLM answered to the [`question`]: the merchant (one of the merchants asked about)
/// and the category it chose.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Choice {
    pub merchant: Option<MerchantRef>,
    pub category: Option<String>,
}

/// At most this many of the receipt's top rows are shown in the second request.
const TOP_ROWS: usize = 6;

/// The second request about `histories` (the [`question`]) for `parsed`, whose OCR rows begin
/// with `rows`, offering the user's `categories`.
pub fn choice_input(
    parsed: &ParsedReceipt,
    rows: &[&str],
    histories: &[History],
    categories: &[String],
) -> ChoiceInput {
    let mut receipt = vec![format!(
        "merchant as read: {}",
        parsed.merchant.value.as_deref().unwrap_or("?")
    )];
    receipt.push("top rows:".to_owned());
    receipt.extend(rows.iter().take(TOP_ROWS).map(|row| format!("  {row}")));
    receipt.push(format!("bought: {}", parsed.description));
    if let Some(total) = parsed.total.value {
        receipt.push(format!("total: {total} {}", parsed.currency));
    }
    ChoiceInput {
        receipt: receipt.join("\n"),
        candidates: histories
            .iter()
            .map(|history| (label(history, histories), history.shares.summary()))
            .collect(),
        categories: categories.to_vec(),
    }
}

/// `history`'s merchant's name, with its id if another of `histories` has the same.
fn label(history: &History, histories: &[History]) -> String {
    let merchant = &history.merchant;
    let twins = histories
        .iter()
        .filter(|other| other.merchant.name == merchant.name)
        .count();
    if twins > 1 {
        format!("{} ({})", merchant.name, merchant.id)
    } else {
        merchant.name.clone()
    }
}

/// The [`Choice`] of the LLM's `answer` to the [`choice_input`] about `histories`: a merchant it
/// was asked about, by its label; a category if any.
pub fn choice(answer: &ChoiceAnswer, histories: &[History]) -> Choice {
    let merchant = answer.merchant.as_deref().and_then(|chosen| {
        histories
            .iter()
            .find(|history| label(history, histories) == chosen)
            .map(|history| history.merchant.clone())
    });
    let category = answer
        .category
        .as_deref()
        .map(str::trim)
        .filter(|category| !category.is_empty())
        .map(str::to_owned);
    Choice { merchant, category }
}

/// Sets `parsed`'s merchant ([`ParsedReceipt::ledger`]) and category from the ledger:
/// - the merchant: the certain one; else the one the LLM chose (`MerchantSuggested`, to review);
///   else a new one named as read (`NewMerchant`, to review);
/// - the category: the LLM's choice, else the receipt's; to review (`CategorySuggested`) if
///   [rare](Shares::is_rare) at the merchant, `NoCategory` without one.
///
/// Replaces the review reasons of merchant and category the extraction gave.
pub fn settle(
    parsed: &mut ParsedReceipt,
    resolution: Resolution,
    histories: Vec<History>,
    choice: Option<Choice>,
) {
    parsed.review_reasons.retain(|reason| {
        !matches!(
            reason,
            ReviewReason::MerchantGuess
                | ReviewReason::CategorySuggested
                | ReviewReason::NoCategory
        )
    });
    let choice = choice.unwrap_or_default();
    let shares_of = |merchant: &MerchantRef| {
        histories
            .iter()
            .find(|history| history.merchant.id == merchant.id)
            .map(|history| history.shares.clone())
            .unwrap_or_default()
    };
    let (merchant, by, shares, candidates) = match resolution {
        Resolution::Certain { merchant, by } => {
            let shares = shares_of(&merchant);
            (Some(Merchant::Existing(merchant)), by, shares, Vec::new())
        }
        Resolution::Uncertain { candidates } => {
            let chosen = choice
                .merchant
                .filter(|chosen| candidates.iter().any(|other| other.id == chosen.id));
            match chosen {
                Some(chosen) => {
                    parsed.review_reasons.push(ReviewReason::MerchantSuggested);
                    let shares = shares_of(&chosen);
                    (
                        Some(Merchant::Existing(chosen)),
                        MatchedBy::Llm,
                        shares,
                        candidates,
                    )
                }
                None => {
                    parsed.review_reasons.push(ReviewReason::NewMerchant);
                    let merchant = parsed.merchant.value.clone().map(Merchant::New);
                    (merchant, MatchedBy::New, Shares::default(), candidates)
                }
            }
        }
    };
    let category = choice.category.or_else(|| parsed.category.value.clone());
    match &category {
        None => parsed.review_reasons.push(ReviewReason::NoCategory),
        Some(category) if shares.is_rare(category) => {
            parsed.review_reasons.push(ReviewReason::CategorySuggested);
        }
        Some(_) => {}
    }
    parsed.category = match category {
        Some(category) => {
            let confidence = if shares.is_rare(&category) { 0.5 } else { 0.9 };
            Field::new(category, FieldSource::Ledger, confidence)
        }
        None => Field::none(FieldSource::Ledger),
    };
    parsed.ledger = merchant.map(|merchant| LedgerMatch {
        merchant,
        by,
        shares,
        candidates,
    });
}

#[cfg(test)]
mod tests;
