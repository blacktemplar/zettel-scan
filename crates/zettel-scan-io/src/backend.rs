//! The configured booking backend.

use std::env;

use zettel_scan_core::{
    backends::{LedgerBackend, firefly::FireflyBackend, jsonl::JsonLinesBackend},
    config::BackendConfig,
};

use crate::Error;

/// The environment variable holding Firefly's personal access token.
pub const FIREFLY_TOKEN_VAR: &str = "ZETTEL_SCAN_FIREFLY_TOKEN";

/// A booking backend, to be used from any thread.
pub type Backend = Box<dyn LedgerBackend + Send + Sync>;

/// The backend `config` names, with its secret (if it needs one) from the environment.
///
/// # Errors
///
/// If its secret is not set.
pub fn backend(config: &BackendConfig) -> Result<Backend, Error> {
    match config {
        BackendConfig::JsonLines { path, photo_dir } => Ok(Box::new(JsonLinesBackend::new(
            path.clone(),
            photo_dir.clone(),
        ))),
        BackendConfig::Firefly { base_url } => {
            let token = env::var(FIREFLY_TOKEN_VAR)
                .ok()
                .filter(|token| !token.is_empty())
                .ok_or(Error::NoSecret {
                    what: "Firefly's personal access token",
                    var: FIREFLY_TOKEN_VAR,
                })?;
            Ok(Box::new(FireflyBackend::new(base_url.clone(), token)))
        }
    }
}

/// The Firefly backend against the dev container's dummy Firefly III, seeded by
/// `scripts/seed-firefly-dev.py` (see `.devcontainer/README.md`); ignored by default, since the
/// hooks and CI have none: `cargo test -p zettel-scan-io -- --ignored`. It books a receipt
/// there, once.
#[cfg(test)]
mod firefly_dev_tests {
    use zettel_scan_core::{
        backends::{BookedReceipt, LedgerBackend, firefly::FireflyBackend},
        ledger::{LedgerMerchant, Merchant, MerchantRef},
    };

    use crate::flows::Io;

    fn backend() -> FireflyBackend {
        let url = std::env::var("FIREFLY_DEV_URL").expect("FIREFLY_DEV_URL is set");
        let token_file =
            std::env::var("FIREFLY_DEV_TOKEN_FILE").expect("FIREFLY_DEV_TOKEN_FILE is set");
        let token = std::fs::read_to_string(token_file).unwrap();
        FireflyBackend::new(url, token.trim().to_owned())
    }

    fn merchant(merchants: &[LedgerMerchant], name: &str) -> MerchantRef {
        merchants
            .iter()
            .find(|merchant| merchant.merchant.name == name)
            .unwrap_or_else(|| panic!("{name} is a merchant of the seed"))
            .merchant
            .clone()
    }

    #[test]
    #[ignore = "needs the dev container's dummy Firefly III"]
    fn reads_the_seeded_merchants_history() {
        let backend = backend();
        let io = Io::new().unwrap();

        let merchants = io.run(backend.list_merchants()).unwrap();
        let billa = merchant(&merchants, "Billa");
        let bookings = io.run(backend.bookings_of(&billa, 100)).unwrap();

        // the seed: 16 Groceries, 2 Household, 1 Drugstore, 1 without
        assert_eq!(bookings.len(), 20);
        assert!(bookings.iter().all(|booking| booking.merchant == billa));
        let groceries = bookings
            .iter()
            .filter(|booking| booking.category.as_deref() == Some("Groceries"))
            .count();
        assert_eq!(groceries, 16);
        assert_eq!(
            bookings
                .iter()
                .filter(|booking| booking.category.is_none())
                .count(),
            1
        );
        let limited = io.run(backend.bookings_of(&billa, 5)).unwrap();
        assert_eq!(limited.len(), 5);
    }

    #[test]
    #[ignore = "needs the dev container's dummy Firefly III"]
    fn finds_a_booking_by_its_whole_key() {
        let backend = backend();
        let io = Io::new().unwrap();
        let merchants = io.run(backend.list_merchants()).unwrap();
        let spar = merchant(&merchants, "Spar");
        let receipt: BookedReceipt = serde_json::from_value(serde_json::json!({
            "date": "2026-08-01T12:00:00",
            "amount": "1.00",
            "currency": "EUR",
            "account": { "id": "2", "name": "Bargeld" },
            "merchant": { "id": spar.id, "name": spar.name },
            "merchant_keys": ["register: zettel-scan-test-till"],
            "category": "Groceries",
            "description": "key test",
            "line_items": [],
            "tags": [],
            "source": { "receipt_id": "firefly-dev-test", "app_version": "0.0.0",
                        "ocr_engine": "test", "llm_model": null, "qr_code": false },
        }))
        .unwrap();
        assert_eq!(receipt.merchant, Merchant::Existing(spar.clone()));

        let whole = "register: zettel-scan-test-till".parse().unwrap();
        let part = "register: zettel-scan-test".parse().unwrap();
        // booked once per instance: Firefly refuses the same booking again
        let booked = io.run(backend.bookings_with_key(&whole)).unwrap();
        if booked.is_empty() {
            io.run(backend.book(&receipt, None)).unwrap();
        }
        let found = io.run(backend.bookings_with_key(&whole)).unwrap();

        assert!(!found.is_empty());
        assert!(found.iter().all(|booking| booking.merchant == spar));
        assert_eq!(io.run(backend.bookings_with_key(&part)).unwrap(), []);
    }
}
