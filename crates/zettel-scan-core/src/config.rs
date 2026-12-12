//! The user's configuration, serializable so that platforms can store it.

use std::{collections::BTreeMap, fmt};

use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::{
    llm::LlmConfig,
    receipt::{CardLast4, PaymentMethod},
};

/// What the user configured. Secrets (such as a backend's token) are never part of it.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// The currency of receipts that name none (default `EUR`).
    #[serde(default)]
    pub currency: Currency,
    /// The user's cards by their last four digits; a card found here decides the payment method.
    #[serde(default)]
    pub card_last4_map: BTreeMap<CardLast4, CardAccount>,
    /// The account paid from per payment method, for receipts whose card is not in
    /// `card_last4_map`.
    #[serde(default)]
    pub accounts: BTreeMap<PaymentMethod, AccountRef>,
    /// Rules naming the merchant (and its category) of a receipt; the first that applies wins.
    #[serde(default)]
    pub merchant_map: Vec<MerchantRule>,
    /// The LLM reading receipts; `None`: none is asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub llm: Option<LlmConfig>,
    /// Where receipts are booked; `None`: nowhere.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backend: Option<BackendConfig>,
    /// The tag of booked receipts (default `receipt-auto`); empty: none.
    #[serde(default = "default_tag")]
    pub tag: String,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            currency: Currency::default(),
            card_last4_map: BTreeMap::new(),
            accounts: BTreeMap::new(),
            merchant_map: Vec::new(),
            llm: None,
            backend: None,
            tag: default_tag(),
        }
    }
}

fn default_tag() -> String {
    "receipt-auto".to_owned()
}

/// Which booking backend receipts are booked to, with its settings (secrets are not part of it).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum BackendConfig {
    /// A JSON Lines file (see [`crate::backends::jsonl`]).
    JsonLines {
        /// The file.
        path: String,
        /// The directory the photos are written to; `None`: they are not kept.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        photo_dir: Option<String>,
    },
    /// A Firefly III instance (see [`crate::backends::firefly`]); its access token is a secret.
    Firefly {
        /// Its URL, such as `https://firefly.example.org`.
        base_url: String,
    },
}

/// An ISO 4217 currency code: three uppercase ASCII letters.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Currency(String);

impl Currency {
    /// `code` if it is three uppercase ASCII letters.
    pub fn new(code: &str) -> Option<Self> {
        (code.len() == 3 && code.bytes().all(|b| b.is_ascii_uppercase()))
            .then(|| Currency(code.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Default for Currency {
    fn default() -> Self {
        Currency("EUR".to_owned())
    }
}

impl TryFrom<String> for Currency {
    type Error = String;

    fn try_from(code: String) -> Result<Self, Self::Error> {
        Currency::new(&code).ok_or_else(|| format!("{code:?} is no ISO 4217 currency code"))
    }
}

impl From<Currency> for String {
    fn from(currency: Currency) -> Self {
        currency.0
    }
}

/// A card of the user and the account it pays from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CardAccount {
    pub kind: CardKind,
    pub account: AccountRef,
}

/// Whether a card is a debit or a credit card.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CardKind {
    Debit,
    Credit,
}

impl From<CardKind> for PaymentMethod {
    fn from(kind: CardKind) -> Self {
        match kind {
            CardKind::Debit => PaymentMethod::DebitCard,
            CardKind::Credit => PaymentMethod::CreditCard,
        }
    }
}

/// An account of the booking backend: its backend-specific id and a name to show.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccountRef {
    pub id: String,
    pub name: String,
}

/// Names the merchant of the receipts it matches, optionally with their category.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MerchantRule {
    /// Which receipts the rule applies to.
    #[serde(flatten)]
    pub key: MerchantKey,
    pub merchant: String,
    pub category: Option<String>,
}

/// What a [`MerchantRule`] recognizes a merchant's receipts by.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MerchantKey {
    /// The cash register id of the receipt's QR code (e.g. the RKSV Kassen-ID).
    RegisterId(String),
    /// A pattern matching one of the receipt's top rows.
    Pattern(MerchantPattern),
}

/// A regex matched against receipt rows as recognized, ignoring case.
#[derive(Debug, Clone)]
pub struct MerchantPattern(Regex);

impl MerchantPattern {
    /// Compiles `pattern`.
    ///
    /// # Errors
    ///
    /// If `pattern` is no valid regex.
    pub fn new(pattern: &str) -> Result<Self, regex::Error> {
        RegexBuilder::new(pattern)
            .case_insensitive(true)
            .build()
            .map(MerchantPattern)
    }

    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }

    /// Whether the pattern matches somewhere in `text`.
    pub fn is_match(&self, text: &str) -> bool {
        self.0.is_match(text)
    }
}

impl fmt::Display for MerchantPattern {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Serialize for MerchantPattern {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for MerchantPattern {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let pattern = String::deserialize(deserializer)?;
        MerchantPattern::new(&pattern).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn reads_a_full_config() {
        let config: Config = serde_json::from_value(json!({
            "currency": "CHF",
            "card_last4_map": {
                "1234": { "kind": "debit", "account": { "id": "7", "name": "Giro" } },
            },
            "merchant_map": [
                { "register_id": "KASSE-1", "merchant": "Bäckerei", "category": "Food" },
                { "pattern": "^billa", "merchant": "BILLA", "category": null },
            ],
        }))
        .unwrap();

        assert_eq!(config.currency.as_str(), "CHF");
        let card = &config.card_last4_map[&CardLast4::new("1234").unwrap()];
        assert_eq!(card.kind, CardKind::Debit);
        assert_eq!(card.account.name, "Giro");
        assert!(matches!(
            &config.merchant_map[0].key,
            MerchantKey::RegisterId(id) if id == "KASSE-1"
        ));
        assert!(matches!(
            &config.merchant_map[1].key,
            MerchantKey::Pattern(pattern) if pattern.is_match("Billa AG")
        ));
    }

    #[test]
    fn defaults_to_euro_and_no_maps_and_rules() {
        let config: Config = serde_json::from_value(json!({})).unwrap();

        assert_eq!(config.currency.as_str(), "EUR");
        assert!(config.card_last4_map.is_empty());
        assert!(config.merchant_map.is_empty());
        assert!(config.accounts.is_empty());
        assert_eq!(config.backend, None);
        assert_eq!(config.tag, "receipt-auto");
    }

    #[test]
    fn rejects_card_keys_that_are_not_four_digits() {
        let card = json!({ "kind": "credit", "account": { "id": "1", "name": "" } });
        for key in ["123", "12345", "12a4"] {
            let config = json!({ "card_last4_map": { key: card.clone() } });

            assert!(serde_json::from_value::<Config>(config).is_err(), "{key:?}");
        }
    }

    #[test]
    fn rejects_an_invalid_merchant_pattern() {
        let config = json!({
            "merchant_map": [{ "pattern": "(billa", "merchant": "BILLA", "category": null }],
        });

        assert!(serde_json::from_value::<Config>(config).is_err());
    }

    #[test]
    fn rejects_a_currency_that_is_no_code() {
        for code in ["eur", "EURO", "€"] {
            let config = json!({ "currency": code });

            assert!(
                serde_json::from_value::<Config>(config).is_err(),
                "{code:?}"
            );
        }
    }

    #[test]
    fn round_trips_through_json() {
        let json = json!({
            "currency": "EUR",
            "card_last4_map": {
                "0042": { "kind": "credit", "account": { "id": "3", "name": "Visa" } },
            },
            "accounts": { "cash": { "id": "1", "name": "Wallet" } },
            "merchant_map": [{ "pattern": "spar", "merchant": "SPAR", "category": "Food" }],
            "backend": { "kind": "json_lines", "path": "receipts.jsonl", "photo_dir": "photos" },
            "tag": "",
        });

        let config: Config = serde_json::from_value(json.clone()).unwrap();

        assert_eq!(serde_json::to_value(&config).unwrap(), json);
    }
}
