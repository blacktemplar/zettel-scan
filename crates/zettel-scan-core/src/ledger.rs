//! The ledger's merchants and their history: what identifies a receipt's merchant
//! ([`MerchantKey`]), which of the ledger's merchants it is, and how its bookings are categorized
//! (PLAN.md Phase 8).

use std::{fmt, str::FromStr};

use serde::{Deserialize, Serialize};

pub mod vat;

pub use vat::VatId;

/// A merchant's name, normalized to compare names however printed: lower case, its words
/// separated by single spaces; dots dropped (`Ges.m.b.H.` is one word), any other character but
/// letters and digits separating words; words with digits (branch numbers) and legal forms
/// (`GmbH`, `AG`, ..) dropped. Never empty.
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
        let lower = name.to_lowercase().replace('.', "");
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

#[cfg(test)]
mod tests;
