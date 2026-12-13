//! The user's configuration, serializable so that platforms can store it.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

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
    /// The LLM reading receipts; `None`: none is asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub llm: Option<LlmConfig>,
    /// Where receipts are booked; `None`: nowhere.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backend: Option<BackendConfig>,
    /// The tag of booked receipts (default `receipt-auto`); empty: none.
    #[serde(default = "default_tag")]
    pub tag: String,
    /// Whether the server books a receipt with nothing to review by itself; else every receipt
    /// waits for the user's review (the default).
    #[serde(default)]
    pub auto_book: bool,
    /// Where the server tells the user of a receipt booked or waiting for review; `None`:
    /// nowhere.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notify: Option<NotifyConfig>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            currency: Currency::default(),
            card_last4_map: BTreeMap::new(),
            accounts: BTreeMap::new(),
            llm: None,
            backend: None,
            tag: default_tag(),
            auto_book: false,
            notify: None,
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

/// Where notifications are sent, with its settings (secrets are not part of it).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum NotifyConfig {
    /// An ntfy server's topic; its access token, if it needs one, is a secret.
    Ntfy {
        /// The server's URL, such as `https://ntfy.sh`.
        url: String,
        /// The topic: whoever knows it on a public server can read the notifications.
        topic: String,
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
        }))
        .unwrap();

        assert_eq!(config.currency.as_str(), "CHF");
        let card = &config.card_last4_map[&CardLast4::new("1234").unwrap()];
        assert_eq!(card.kind, CardKind::Debit);
        assert_eq!(card.account.name, "Giro");
    }

    #[test]
    fn defaults_to_euro_and_no_maps() {
        let config: Config = serde_json::from_value(json!({})).unwrap();

        assert_eq!(config.currency.as_str(), "EUR");
        assert!(config.card_last4_map.is_empty());
        assert!(config.accounts.is_empty());
        assert_eq!(config.backend, None);
        assert_eq!(config.tag, "receipt-auto");
        assert!(!config.auto_book);
        assert_eq!(config.notify, None);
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
    fn rejects_the_merchant_map_of_earlier_versions() {
        let config = json!({
            "merchant_map": [{ "pattern": "billa", "merchant": "BILLA", "category": null }],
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
            "backend": { "kind": "json_lines", "path": "receipts.jsonl", "photo_dir": "photos" },
            "tag": "",
            "auto_book": true,
            "notify": { "kind": "ntfy", "url": "https://ntfy.example.org", "topic": "receipts" },
        });

        let config: Config = serde_json::from_value(json.clone()).unwrap();

        assert_eq!(serde_json::to_value(&config).unwrap(), json);
    }
}
