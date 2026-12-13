//! Booking backends: where receipts are booked, behind [`LedgerBackend`].

use std::fmt;

use jiff::civil::DateTime;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::{
    config::{AccountRef, Config},
    flow::{BlobRef, Flow},
    ledger::{LedgerMerchant, Merchant, MerchantKey, MerchantRef, PastBooking},
    receipt::{LineItem, ParsedReceipt, PaymentMethod},
};

pub mod firefly;
pub mod jsonl;

#[cfg(test)]
mod tests;

/// A place receipts are booked to. Its methods return [`Flow`]s, which the caller runs.
pub trait LedgerBackend {
    /// A short name of the backend, such as `jsonl`.
    fn id(&self) -> &str;

    /// What the backend supports; the methods it does not fail with
    /// [`FlowError::Unsupported`](crate::flow::FlowError::Unsupported) or yield nothing.
    fn capabilities(&self) -> Capabilities;

    /// The accounts receipts can be booked from; empty unless
    /// [`AccountMode::FromBackend`].
    fn list_accounts(&self) -> Flow<Vec<AccountRef>>;

    /// The categories receipts can be booked under: with [`CategoryMode::Fixed`] the only ones
    /// allowed, with [`CategoryMode::FreeText`] those used so far, else none. Sorted.
    fn list_categories(&self) -> Flow<Vec<String>>;

    /// The bookings that might be of the same receipt: same day, amount and currency.
    fn find_duplicates(&self, receipt: &BookedReceipt) -> Flow<Vec<BookingId>>;

    /// Books `receipt`, with its photo if given and the backend takes
    /// [attachments](Capabilities::attachments).
    fn book(&self, receipt: &BookedReceipt, photo: Option<BlobRef>) -> Flow<BookingId>;

    /// Changes a booking.
    fn update(&self, id: &BookingId, patch: &ReceiptPatch) -> Flow<()>;

    /// The ledger's merchants, with the keys the user gave them; empty unless
    /// [`Capabilities::merchant_history`].
    fn list_merchants(&self) -> Flow<Vec<LedgerMerchant>>;

    /// The newest `limit` bookings of `merchant` (by date), newest first; empty unless
    /// [`Capabilities::merchant_history`].
    fn bookings_of(&self, merchant: &MerchantRef, limit: u32) -> Flow<Vec<PastBooking>>;

    /// Bookings of receipts with the key `key` ([`BookedReceipt::merchant_keys`]), at least
    /// one of each merchant they are booked to, if any; empty unless
    /// [`Capabilities::merchant_history`].
    fn bookings_with_key(&self, key: &MerchantKey) -> Flow<Vec<PastBooking>>;
}

/// What a [`LedgerBackend`] supports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Capabilities {
    /// It stores the photo with the booking.
    pub attachments: bool,
    pub categories: CategoryMode,
    pub accounts: AccountMode,
    /// [`LedgerBackend::find_duplicates`] searches.
    pub duplicate_search: bool,
    /// [`LedgerBackend::update`] changes bookings.
    pub update: bool,
    /// It stores a booking's tags.
    pub tags: bool,
    /// It lists its merchants and their bookings ([`LedgerBackend::list_merchants`],
    /// [`LedgerBackend::bookings_of`], [`LedgerBackend::bookings_with_key`]).
    pub merchant_history: bool,
}

/// Which categories a [`LedgerBackend`] takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CategoryMode {
    /// Only those [`LedgerBackend::list_categories`] gives.
    Fixed,
    /// Any.
    FreeText,
    /// None: bookings have no category.
    None,
}

/// Which accounts a [`LedgerBackend`] takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountMode {
    /// Only those [`LedgerBackend::list_accounts`] gives.
    FromBackend,
    /// Any.
    FreeText,
}

/// A booking's id, defined by its backend.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct BookingId(pub String);

impl fmt::Display for BookingId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A receipt as booked: what every backend gets.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BookedReceipt {
    pub date: DateTime,
    /// The total paid.
    pub amount: Decimal,
    /// ISO 4217 code.
    pub currency: String,
    /// The account paid from.
    pub account: AccountRef,
    pub merchant: Merchant,
    /// What identifies the receipt's merchant, stored so that later receipts with these keys
    /// find the merchant it is booked to.
    #[serde(default)]
    pub merchant_keys: Vec<MerchantKey>,
    pub category: Option<String>,
    pub description: String,
    pub line_items: Vec<LineItem>,
    pub tags: Vec<String>,
    pub source: ReceiptSource,
}

/// Where a booked receipt came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReceiptSource {
    /// The platform's id of the receipt, unique among its receipts.
    pub receipt_id: String,
    /// The version of zettel-scan that read it.
    pub app_version: String,
    /// The OCR engine that read it.
    pub ocr_engine: String,
    /// The LLM that read it, if one did.
    pub llm_model: Option<String>,
    /// Whether it had a QR code that was read.
    pub qr_code: bool,
}

/// The user's changes to a parsed receipt before booking it; `None` keeps the parsed value.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ReceiptEdits {
    pub merchant: Option<Merchant>,
    pub date: Option<DateTime>,
    pub total: Option<Decimal>,
    pub payment: Option<PaymentMethod>,
    /// The account paid from, over the one the payment method maps to.
    pub account: Option<AccountRef>,
    pub category: Option<String>,
    pub description: Option<String>,
}

/// Why a receipt cannot be booked: a value it needs is neither parsed nor edited.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotBookable {
    NoMerchant,
    NoDate,
    NoTotal,
    /// Neither the card nor the payment method maps to an account.
    NoAccount(PaymentMethod),
}

impl fmt::Display for NotBookable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NotBookable::NoMerchant => f.write_str("the merchant is unknown"),
            NotBookable::NoDate => f.write_str("the date is unknown"),
            NotBookable::NoTotal => f.write_str("the total is unknown"),
            NotBookable::NoAccount(method) => {
                write!(
                    f,
                    "no account is configured for the payment method {method:?}"
                )
            }
        }
    }
}

impl std::error::Error for NotBookable {}

impl BookedReceipt {
    /// The booking of `parsed` with `edits` over it. The account is the edited one, else the
    /// card's (if paid by card and the card is in [`Config::card_last4_map`]), else the payment
    /// method's ([`Config::accounts`]). An edited merchant replaces the one read at the start of
    /// the description. The merchant is the edited one, else the one found in the ledger
    /// ([`ParsedReceipt::ledger`]), else a new one named as read. Tagged with [`Config::tag`]
    /// unless it is empty.
    ///
    /// Review reasons are not checked: whether a receipt may be booked is the caller's decision.
    ///
    /// # Errors
    ///
    /// If the merchant, date, total or account is missing.
    pub fn new(
        parsed: &ParsedReceipt,
        edits: &ReceiptEdits,
        config: &Config,
        source: ReceiptSource,
    ) -> Result<Self, NotBookable> {
        let merchant = edits
            .merchant
            .clone()
            .or_else(|| parsed.ledger.as_ref().map(|ledger| ledger.merchant.clone()))
            .or_else(|| parsed.merchant.value.clone().map(Merchant::New))
            .ok_or(NotBookable::NoMerchant)?;
        let date = edits
            .date
            .or(parsed.date.value)
            .ok_or(NotBookable::NoDate)?;
        let amount = edits
            .total
            .or(parsed.total.value)
            .ok_or(NotBookable::NoTotal)?;
        let account = match &edits.account {
            Some(account) => account.clone(),
            None => account(parsed, edits, config)?,
        };
        let description = match &edits.description {
            Some(description) => description.clone(),
            None => renamed(parsed, merchant.name()),
        };
        Ok(BookedReceipt {
            date,
            amount,
            currency: parsed.currency.clone(),
            account,
            merchant,
            merchant_keys: parsed.merchant_keys.clone(),
            category: edits
                .category
                .clone()
                .or_else(|| parsed.category.value.clone()),
            description,
            line_items: parsed.line_items.clone(),
            tags: (!config.tag.is_empty())
                .then(|| config.tag.clone())
                .into_iter()
                .collect(),
            source,
        })
    }

    /// The patch that changes this booking into `edited`: the fields it can change (date,
    /// amount, account, merchant, category, description) that differ. A category `edited` has
    /// none of is kept.
    pub fn patch_to(&self, edited: &BookedReceipt) -> ReceiptPatch {
        fn changed<T: Clone + PartialEq>(old: &T, new: &T) -> Option<T> {
            (old != new).then(|| new.clone())
        }
        ReceiptPatch {
            date: changed(&self.date, &edited.date),
            amount: changed(&self.amount, &edited.amount),
            account: changed(&self.account, &edited.account),
            merchant: changed(&self.merchant, &edited.merchant),
            category: edited
                .category
                .clone()
                .filter(|category| self.category.as_ref() != Some(category)),
            description: changed(&self.description, &edited.description),
        }
    }

    /// This receipt with `patch` applied.
    pub fn patched(mut self, patch: &ReceiptPatch) -> Self {
        let ReceiptPatch {
            date,
            amount,
            account,
            merchant,
            category,
            description,
        } = patch.clone();
        self.date = date.unwrap_or(self.date);
        self.amount = amount.unwrap_or(self.amount);
        self.account = account.unwrap_or(self.account);
        self.merchant = merchant.unwrap_or(self.merchant);
        self.category = category.or(self.category);
        self.description = description.unwrap_or(self.description);
        self
    }
}

/// The description of `parsed`, its merchant's name at its start replaced by `merchant`.
fn renamed(parsed: &ParsedReceipt, merchant: &str) -> String {
    let rest = parsed
        .merchant
        .value
        .as_deref()
        .and_then(|read| parsed.description.strip_prefix(read));
    match rest {
        Some(rest) => format!("{merchant}{rest}"),
        None => parsed.description.clone(),
    }
}

/// The account `parsed` was paid from, by its card or payment method.
fn account(
    parsed: &ParsedReceipt,
    edits: &ReceiptEdits,
    config: &Config,
) -> Result<AccountRef, NotBookable> {
    let payment = edits
        .payment
        .or(parsed.payment.value)
        .unwrap_or(PaymentMethod::Unknown);
    let card = match payment {
        PaymentMethod::DebitCard | PaymentMethod::CreditCard => parsed
            .card_last4
            .as_ref()
            .and_then(|last4| config.card_last4_map.get(last4)),
        PaymentMethod::Cash | PaymentMethod::Unknown => None,
    };
    card.map(|card| &card.account)
        .or_else(|| config.accounts.get(&payment))
        .cloned()
        .ok_or(NotBookable::NoAccount(payment))
}

/// Changes to a booking; `None` keeps the booked value.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ReceiptPatch {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub date: Option<DateTime>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub amount: Option<Decimal>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<AccountRef>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub merchant: Option<Merchant>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}
