use super::*;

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
    assert_eq!(name("Müller Ges.m.b.H. & Co. KG"), "müller");
    assert_eq!(name("dm-drogerie markt"), "dm drogerie markt");
    assert_eq!(MerchantName::new("GmbH 12"), None);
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
