use super::*;
use crate::{
    backends::LedgerBackend,
    llm::ChoiceAnswer,
    test_support::{BookedBuilder, MemoryFiles, ParsedBuilder},
};

fn name(text: &str) -> String {
    MerchantName::new(text).unwrap().to_string()
}

#[test]
fn normalizes_case_punctuation_branch_numbers_and_legal_forms() {
    assert_eq!(
        name("SPAR-Supermarkt Sabrina Meusburger"),
        "spar supermarkt sabrina meusburger"
    );
    assert_eq!(name("BILLA DANKT 1234 WIEN"), "billa dankt wien");
    assert_eq!(name("BIPA Parfumerien GmbH"), "bipa parfumerien");
    assert_eq!(name("Müller Ges.m.b.H. & Co. KG"), "muller");
    assert_eq!(name("dm-drogerie markt"), "dm drogerie markt");
    assert_eq!(MerchantName::new("GmbH 12"), None);
}

#[test]
fn drops_accents_as_ocr_often_does() {
    assert_eq!(name("ÖBB-Personenverkehr"), "obb personenverkehr");
    assert_eq!(name("Café Straße Œuvre"), "cafe strasse oeuvre");
}

#[test]
fn reads_and_writes_keys_as_text() {
    let keys = [
        "register: AT-KASSE-1",
        "name: spar supermarkt",
        "vat: ATU13585627",
    ];

    for text in keys {
        let key: MerchantKey = text.parse().unwrap();
        assert_eq!(key.to_string(), text);
    }
    assert_eq!(
        "name:  SPAR Supermarkt GmbH"
            .parse::<MerchantKey>()
            .unwrap(),
        "name: spar supermarkt".parse().unwrap()
    );
}

#[test]
fn refuses_text_that_is_no_key() {
    for text in [
        "vat: ATU13585626",
        "name: GmbH",
        "register: ",
        "spar",
        "kind: x",
    ] {
        assert!(text.parse::<MerchantKey>().is_err(), "{text}");
    }
}

#[test]
fn orders_keys_from_the_most_specific() {
    let mut keys: Vec<MerchantKey> = ["vat: ATU13585627", "name: spar", "register: K1"]
        .into_iter()
        .map(|text| text.parse().unwrap())
        .collect();

    keys.sort();

    assert_eq!(
        keys.iter().map(ToString::to_string).collect::<Vec<_>>(),
        ["register: K1", "name: spar", "vat: ATU13585627"]
    );
}

#[test]
fn keys_are_text_in_json() {
    let key: MerchantKey = "vat: ATU13585627".parse().unwrap();

    let json = serde_json::to_string(&key).unwrap();

    assert_eq!(json, r#""vat: ATU13585627""#);
    assert_eq!(serde_json::from_str::<MerchantKey>(&json).unwrap(), key);
}

/// A ledger to resolve receipts against: merchants by id (named as the id unless said
/// otherwise), their keys, and bookings with keys.
#[derive(Default)]
struct Ledger {
    merchants: Vec<LedgerMerchant>,
    /// The merchant's id and a key of the booking.
    bookings: Vec<(String, MerchantKey)>,
}

impl Ledger {
    fn new() -> Self {
        Self::default()
    }

    /// With the merchant `id`, named `name`.
    fn merchant(mut self, id: &str, name: &str) -> Self {
        self.merchants.push(LedgerMerchant {
            merchant: merchant(id, name),
            keys: Vec::new(),
        });
        self
    }

    /// The merchant `id` with the key `key` given by the user.
    fn merchant_key(mut self, id: &str, key: &str) -> Self {
        let merchant = self
            .merchants
            .iter_mut()
            .find(|m| m.merchant.id == id)
            .unwrap();
        merchant.keys.push(key.parse().unwrap());
        self
    }

    /// With a booking of the merchant `id` with the key `key`.
    fn booking(mut self, id: &str, key: &str) -> Self {
        self.bookings.push((id.to_owned(), key.parse().unwrap()));
        self
    }

    fn resolve(&self, keys: &[&str], name: Option<&str>) -> Resolution {
        let keys: Vec<MerchantKey> = keys.iter().map(|key| key.parse().unwrap()).collect();
        let by_key: Vec<Vec<PastBooking>> = keys
            .iter()
            .map(|key| {
                self.bookings
                    .iter()
                    .filter(|(_, other)| other == key)
                    .map(|(id, _)| PastBooking {
                        merchant: self.find(id),
                        category: None,
                    })
                    .collect()
            })
            .collect();
        let name = name.and_then(MerchantName::new);
        resolve(&keys, name.as_ref(), &self.merchants, &by_key)
    }

    fn find(&self, id: &str) -> MerchantRef {
        self.merchants
            .iter()
            .find(|m| m.merchant.id == id)
            .unwrap()
            .merchant
            .clone()
    }
}

fn merchant(id: &str, name: &str) -> MerchantRef {
    MerchantRef {
        id: id.to_owned(),
        name: name.to_owned(),
    }
}

/// The candidates' ids of an uncertain resolution.
fn candidates(resolution: &Resolution) -> Vec<&str> {
    match resolution {
        Resolution::Uncertain { candidates } => candidates.iter().map(|m| m.id.as_str()).collect(),
        Resolution::Certain { .. } => panic!("certain: {resolution:?}"),
    }
}

#[test]
fn a_register_id_booked_under_a_merchant_finds_it_whatever_the_name_read() {
    let ledger = Ledger::new()
        .merchant("1", "Spar")
        .merchant("2", "Billa")
        .booking("1", "register: K1");

    let resolution = ledger.resolve(&["register: K1"], Some("Billa"));

    assert_eq!(
        resolution,
        Resolution::Certain {
            merchant: merchant("1", "Spar"),
            by: MatchedBy::Key("register: K1".parse().unwrap()),
        }
    );
}

#[test]
fn a_key_the_user_gave_a_merchant_finds_it() {
    let ledger = Ledger::new()
        .merchant("1", "McDonald's")
        .merchant_key("1", "name: XY Gastronomie GmbH");

    let resolution = ledger.resolve(&["name: xy gastronomie"], Some("XY Gastronomie GmbH"));

    assert!(matches!(resolution, Resolution::Certain { merchant, .. } if merchant.id == "1"));
}

#[test]
fn a_vat_id_booked_under_two_merchants_decides_nothing() {
    let ledger = Ledger::new()
        .merchant("1", "Spar")
        .merchant("2", "Interspar")
        .merchant("3", "Hofer")
        .booking("1", "vat: ATU13585627")
        .booking("2", "vat: ATU13585627");

    let resolution = ledger.resolve(&["vat: ATU13585627"], Some("Eurospar"));

    assert_eq!(candidates(&resolution), ["1", "2"]);
}

#[test]
fn a_more_specific_key_decides_before_a_vat_id() {
    let ledger = Ledger::new()
        .merchant("1", "Spar")
        .merchant("2", "Interspar")
        .booking("1", "vat: ATU13585627")
        .booking("2", "vat: ATU13585627")
        .booking("2", "name: interspar");

    let resolution = ledger.resolve(&["name: interspar", "vat: ATU13585627"], Some("Interspar"));

    assert!(matches!(resolution, Resolution::Certain { merchant, .. } if merchant.id == "2"));
}

#[test]
fn a_receipt_without_keys_is_found_by_its_name() {
    let ledger = Ledger::new()
        .merchant("1", "Billa")
        .merchant("2", "BILLA DANKT 1234 WIEN");

    let resolution = ledger.resolve(&[], Some("BILLA AG"));

    assert_eq!(
        resolution,
        Resolution::Certain {
            merchant: merchant("1", "Billa"),
            by: MatchedBy::Name,
        }
    );
}

#[test]
fn a_name_read_without_its_accents_is_found_by_its_name() {
    let ledger = Ledger::new().merchant("1", "ÖBB-Personenverkehr AG");

    let resolution = ledger.resolve(&[], Some("OBB Personenverkehr AG"));

    assert_eq!(
        resolution,
        Resolution::Certain {
            merchant: merchant("1", "ÖBB-Personenverkehr AG"),
            by: MatchedBy::Name,
        }
    );
}

#[test]
fn a_misread_or_longer_name_puts_the_right_merchants_among_the_candidates() {
    let ledger = Ledger::new()
        .merchant("1", "Hofer")
        .merchant("2", "Interspar")
        .merchant("3", "Spar")
        .merchant("4", "OMV");

    assert_eq!(candidates(&ledger.resolve(&[], Some("SPARO"))), ["3", "2"]);
    assert_eq!(
        candidates(&ledger.resolve(&[], Some("SPAR-Supermarkt Sabrina Meusburger"))),
        ["2", "3"]
    );
}

#[test]
fn a_merchant_like_none_of_the_ledgers_has_no_candidates() {
    let ledger = Ledger::new().merchant("1", "Hofer").merchant("2", "Spar");

    assert_eq!(
        candidates(&ledger.resolve(&[], Some("Sutterlüty"))),
        [""; 0]
    );
}

/// The shares of bookings with the categories `categories` (`""`: none).
fn shares(categories: &[(&str, usize)]) -> Shares {
    let bookings: Vec<PastBooking> = categories
        .iter()
        .flat_map(|&(category, count)| {
            std::iter::repeat_n(
                PastBooking {
                    merchant: merchant("1", "Billa"),
                    category: (!category.is_empty()).then(|| category.to_owned()),
                },
                count,
            )
        })
        .collect();
    Shares::of(&bookings)
}

#[test]
fn shares_count_the_categorized_bookings_the_most_common_first() {
    let shares = shares(&[
        ("Household", 2),
        ("Groceries", 16),
        ("", 1),
        ("Drugstore", 1),
    ]);

    assert_eq!(shares.total(), 19);
    assert_eq!(shares.counts[0].category, "Groceries");
    assert!(shares.is_most_common("Groceries"));
    assert!(!shares.is_most_common("Household"));
    assert_eq!(
        shares.summary(),
        "19 purchases: Groceries 84%, Household 10%, Drugstore 5%"
    );
}

#[test]
fn a_category_under_five_percent_is_rare() {
    let shares = shares(&[("Groceries", 19), ("Drugstore", 1), ("Toys", 1)]);

    assert!(shares.is_rare("Drugstore"));
    assert!(shares.is_rare("Clothing"));
    assert!(!shares.is_rare("Groceries"));
    assert_eq!(shares.summary(), "21 purchases: Groceries 90%, others 9%");
    assert!(Shares::default().is_rare("Groceries"));
}

#[test]
fn equally_common_categories_are_both_the_most_common() {
    let shares = shares(&[("Groceries", 2), ("Household", 2)]);

    assert!(shares.is_most_common("Groceries"));
    assert!(shares.is_most_common("Household"));
}

fn certain() -> Resolution {
    Resolution::Certain {
        merchant: merchant("1", "Billa"),
        by: MatchedBy::Name,
    }
}

fn history(id: &str, name: &str, categories: &[(&str, usize)]) -> History {
    History {
        merchant: merchant(id, name),
        shares: shares(categories),
    }
}

#[test]
fn asks_nothing_if_the_category_is_the_merchants_most_common() {
    let parsed = ParsedBuilder::complete().category("Groceries").build();
    let histories = [history("1", "Billa", &[("Groceries", 9), ("Household", 1)])];

    assert_eq!(question(&parsed, &certain(), &histories), None);
}

#[test]
fn asks_about_a_certain_merchant_if_the_category_is_not_its_most_common() {
    let parsed = ParsedBuilder::complete().category("Household").build();
    let histories = [history("1", "Billa", &[("Groceries", 9), ("Household", 1)])];

    assert_eq!(
        question(&parsed, &certain(), &histories).map(<[_]>::len),
        Some(1)
    );
    assert_eq!(
        question(&parsed, &certain(), &[history("1", "Billa", &[])]),
        None
    );
}

#[test]
fn asks_about_the_candidates_of_an_uncertain_merchant() {
    let parsed = ParsedBuilder::complete().category("Groceries").build();
    let uncertain = Resolution::Uncertain {
        candidates: vec![merchant("1", "Spar"), merchant("2", "Interspar")],
    };
    let histories = [
        history("1", "Spar", &[("Groceries", 1)]),
        history("2", "Interspar", &[]),
    ];

    assert_eq!(
        question(&parsed, &uncertain, &histories).map(<[_]>::len),
        Some(2)
    );
    let new = Resolution::Uncertain {
        candidates: Vec::new(),
    };
    assert_eq!(question(&parsed, &new, &[]), None);
}

/// `parsed` (as extracted: merchant and category to review) settled.
fn settled(
    parsed: ParsedBuilder,
    resolution: Resolution,
    histories: Vec<History>,
    choice: Option<Choice>,
) -> ParsedReceipt {
    let mut parsed = parsed
        .reason(ReviewReason::MerchantGuess)
        .reason(ReviewReason::CategorySuggested)
        .build();
    settle(&mut parsed, resolution, histories, choice);
    parsed
}

#[test]
fn a_certain_merchant_and_a_common_category_need_no_review() {
    let parsed = settled(
        ParsedBuilder::complete().category("Household"),
        certain(),
        vec![history("1", "Billa", &[("Groceries", 9), ("Household", 1)])],
        None,
    );

    assert_eq!(parsed.review_reasons, []);
    let ledger = parsed.ledger.unwrap();
    assert_eq!(ledger.merchant, Merchant::Existing(merchant("1", "Billa")));
    assert_eq!(ledger.by, MatchedBy::Name);
    assert_eq!(parsed.category.value.as_deref(), Some("Household"));
}

#[test]
fn a_category_under_five_percent_goes_to_review() {
    let parsed = settled(
        ParsedBuilder::complete().category("Groceries"),
        certain(),
        vec![history(
            "1",
            "Billa",
            &[("Drugstore", 20), ("Groceries", 1)],
        )],
        Some(Choice {
            merchant: None,
            category: Some("Toys".to_owned()),
        }),
    );

    assert_eq!(parsed.review_reasons, [ReviewReason::CategorySuggested]);
    assert_eq!(parsed.category.value.as_deref(), Some("Toys"));
}

#[test]
fn the_llms_pick_among_the_candidates_goes_to_review() {
    let uncertain = Resolution::Uncertain {
        candidates: vec![merchant("1", "Spar"), merchant("2", "Interspar")],
    };

    let parsed = settled(
        ParsedBuilder::complete().category("Groceries"),
        uncertain,
        vec![
            history("1", "Spar", &[("Groceries", 3)]),
            history("2", "Interspar", &[]),
        ],
        Some(Choice {
            merchant: Some(merchant("1", "Spar")),
            category: None,
        }),
    );

    assert_eq!(parsed.review_reasons, [ReviewReason::MerchantSuggested]);
    let ledger = parsed.ledger.unwrap();
    assert_eq!(ledger.merchant, Merchant::Existing(merchant("1", "Spar")));
    assert_eq!(ledger.by, MatchedBy::Llm);
    assert_eq!(ledger.candidates.len(), 2);
}

#[test]
fn a_new_merchant_goes_to_review_with_its_category() {
    let uncertain = Resolution::Uncertain {
        candidates: vec![merchant("1", "Spar")],
    };

    let parsed = settled(
        ParsedBuilder::complete()
            .merchant("Sutterlüty")
            .category("Groceries"),
        uncertain,
        vec![history("1", "Spar", &[("Groceries", 3)])],
        Some(Choice {
            merchant: Some(merchant("9", "not asked about")),
            category: None,
        }),
    );

    assert_eq!(
        parsed.review_reasons,
        [ReviewReason::NewMerchant, ReviewReason::CategorySuggested]
    );
    let ledger = parsed.ledger.unwrap();
    assert_eq!(ledger.merchant, Merchant::New("Sutterlüty".to_owned()));
    assert_eq!(ledger.by, MatchedBy::New);
}

#[test]
fn looks_up_a_receipts_merchant_and_history_in_a_backend() {
    let backend = crate::backends::jsonl::JsonLinesBackend::new("l.jsonl".to_owned(), None);
    let mut files = MemoryFiles::default();
    for (id, category) in [("a", "Groceries"), ("b", "Groceries"), ("c", "Household")] {
        let receipt = BookedBuilder::new()
            .receipt_id(id)
            .merchant(Merchant::New("Billa".to_owned()))
            .key("register: K1")
            .category(category)
            .build();
        backend
            .book(&receipt, None)
            .run(|op| files.perform(op))
            .unwrap();
    }
    let keys = vec!["register: K1".parse().unwrap()];

    let resolution = look_up(&backend, keys, MerchantName::new("Spar"))
        .run(|op| files.perform(op))
        .unwrap();
    let histories = histories(&backend, &resolution)
        .run(|op| files.perform(op))
        .unwrap();

    assert!(
        matches!(&resolution, Resolution::Certain { merchant, .. } if merchant.name == "Billa")
    );
    assert_eq!(
        histories[0].shares.summary(),
        "3 purchases: Groceries 66%, Household 33%"
    );
}

#[test]
fn shows_the_receipt_and_the_candidates_with_their_shares() {
    let parsed = ParsedBuilder::complete()
        .merchant("SPARO")
        .description("SPARO: milk, bread")
        .build();
    let histories = [
        history("1", "Spar", &[("Groceries", 3)]),
        history("2", "Spar", &[]),
    ];

    let input = choice_input(&parsed, &["SPARO", "Main St 1"], &histories, &[]);

    assert_eq!(
        input.receipt,
        "merchant as read: SPARO\ntop rows:\n  SPARO\n  Main St 1\nbought: SPARO: milk, \
         bread\ntotal: 12.34 EUR"
    );
    assert_eq!(
        input.candidates,
        [
            (
                "Spar (1)".to_owned(),
                "3 purchases: Groceries 100%".to_owned()
            ),
            (
                "Spar (2)".to_owned(),
                "no bookings with a category".to_owned()
            ),
        ]
    );
}

#[test]
fn takes_the_merchant_chosen_by_its_label() {
    let histories = [
        history("1", "Spar", &[]),
        history("2", "Spar", &[]),
        history("3", "Hofer", &[]),
    ];
    let answer = |merchant: &str| ChoiceAnswer {
        merchant: Some(merchant.to_owned()),
        category: Some(" Groceries ".to_owned()),
    };

    assert_eq!(
        choice(&answer("Spar (2)"), &histories).merchant,
        Some(merchant("2", "Spar"))
    );
    assert_eq!(
        choice(&answer("Hofer"), &histories).merchant,
        Some(merchant("3", "Hofer"))
    );
    assert_eq!(choice(&answer("Billa"), &histories).merchant, None);
    assert_eq!(
        choice(&answer("Hofer"), &histories).category.as_deref(),
        Some("Groceries")
    );
}
