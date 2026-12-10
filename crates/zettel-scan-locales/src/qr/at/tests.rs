use std::str::FromStr;

use jiff::civil::datetime;

use super::*;

/// Builds an RKSV payload: by default a valid sale of 12,34 at the normal rate on 2026-11-03.
/// The signature fields are made up.
#[derive(Debug, Clone)]
struct Payload {
    algorithm: String,
    register_id: String,
    datetime: String,
    amounts: [String; 5],
    counter: String,
}

impl Payload {
    fn new() -> Self {
        Self {
            algorithm: "R1-AT1".to_owned(),
            register_id: "KASSE-01".to_owned(),
            datetime: "2026-11-03T11:45:55".to_owned(),
            amounts: ["12,34", "0,00", "0,00", "0,00", "0,00"].map(str::to_owned),
            counter: "c3ludGhldGlj".to_owned(),
        }
    }

    fn algorithm(mut self, algorithm: &str) -> Self {
        self.algorithm = algorithm.to_owned();
        self
    }

    fn register_id(mut self, register_id: &str) -> Self {
        self.register_id = register_id.to_owned();
        self
    }

    fn datetime(mut self, datetime: &str) -> Self {
        self.datetime = datetime.to_owned();
        self
    }

    /// Normal, Ermäßigt-1, Ermäßigt-2, Null, Besonders.
    fn amounts(mut self, amounts: [&str; 5]) -> Self {
        self.amounts = amounts.map(str::to_owned);
        self
    }

    fn counter(mut self, counter: &str) -> Self {
        self.counter = counter.to_owned();
        self
    }

    fn build(&self) -> String {
        format!(
            "_{}_{}_4711_{}_{}_{}_c3ludGhldGljLWNlcnQ_cHJldmlvdXM=_c2lnbmF0dXJl",
            self.algorithm,
            self.register_id,
            self.datetime,
            self.amounts.join("_"),
            self.counter,
        )
    }

    fn parse(&self) -> Option<QrReceiptData> {
        RksvParser.parse(&self.build())
    }
}

fn dec(text: &str) -> Decimal {
    Decimal::from_str(text).unwrap()
}

fn vat(rate: Option<&str>, gross: &str) -> VatAmount {
    VatAmount {
        rate: rate.map(dec),
        gross: dec(gross),
    }
}

#[test]
fn parses_a_sale() {
    let data = Payload::new()
        .register_id("DEMO-CASH-BOX524")
        .datetime("2025-03-14T09:05:07")
        .parse()
        .unwrap();

    assert_eq!(
        data,
        QrReceiptData {
            datetime: datetime(2025, 3, 14, 9, 5, 7, 0),
            total: dec("12.34"),
            vat: vec![vat(Some("20"), "12.34")],
            register_id: Some("DEMO-CASH-BOX524".to_owned()),
            kind: QrReceiptKind::Sale,
            payments: Vec::new(),
        }
    );
}

#[test]
fn total_is_the_sum_of_all_rates_and_vat_lists_the_non_zero_ones() {
    let data = Payload::new()
        .datetime("2025-03-14T09:05:07")
        .amounts(["10,00", "2,50", "0,00", "1,10", "0,40"])
        .parse()
        .unwrap();

    assert_eq!(data.total, dec("14.00"));
    assert_eq!(
        data.vat,
        [
            vat(Some("20"), "10.00"),
            vat(Some("10"), "2.50"),
            vat(Some("0"), "1.10"),
            vat(Some("19"), "0.40"),
        ]
    );
}

#[test]
fn reduced_2_is_13_percent() {
    let data = Payload::new()
        .datetime("2025-03-14T09:05:07")
        .amounts(["0,00", "0,00", "3,00", "0,00", "0,00"])
        .parse()
        .unwrap();

    assert_eq!(data.vat, [vat(Some("13"), "3.00")]);
}

#[test]
fn a_receipt_without_amounts_has_total_zero_and_no_vat() {
    let data = Payload::new().amounts(["0,00"; 5]).parse().unwrap();

    assert_eq!(data.total, Decimal::ZERO);
    assert_eq!(data.vat, []);
}

#[test]
fn rates_are_unknown_while_the_covid_rate_applied() {
    for (datetime, rate) in [
        ("2020-06-30T23:59:59", Some("20")),
        ("2020-07-01T00:00:00", None),
        ("2021-12-31T23:59:59", None),
        ("2022-01-01T00:00:00", Some("20")),
    ] {
        let data = Payload::new().datetime(datetime).parse().unwrap();

        assert_eq!(data.vat, [vat(rate, "12.34")], "{datetime}");
    }
}

#[test]
fn special_rate_is_unknown_once_the_food_rate_shares_it() {
    let special = ["0,00", "0,00", "0,00", "0,00", "4,90"];
    for (datetime, rate) in [
        ("2026-06-30T23:59:59", Some("19")),
        ("2026-07-01T00:00:00", None),
    ] {
        let data = Payload::new()
            .datetime(datetime)
            .amounts(special)
            .parse()
            .unwrap();

        assert_eq!(data.vat, [vat(rate, "4.90")], "{datetime}");
    }
}

#[test]
fn other_rates_stay_known_after_the_food_rate() {
    let data = Payload::new()
        .datetime("2026-11-03T11:45:55")
        .amounts(["1,00", "2,00", "3,00", "4,00", "0,00"])
        .parse()
        .unwrap();

    let rates: Vec<_> = data.vat.iter().map(|vat| vat.rate).collect();
    assert_eq!(rates, ["20", "10", "13", "0"].map(|rate| Some(dec(rate))));
}

#[test]
fn training_receipts_are_recognized() {
    let data = Payload::new().counter("VFJB").parse().unwrap();

    assert_eq!(data.kind, QrReceiptKind::Training);
}

#[test]
fn cancellations_are_recognized_and_have_a_negative_total() {
    let data = Payload::new()
        .counter("U1RP")
        .amounts(["-5,00", "-1,20", "0,00", "0,00", "0,00"])
        .parse()
        .unwrap();

    assert_eq!(data.kind, QrReceiptKind::Cancellation);
    assert_eq!(data.total, dec("-6.20"));
}

#[test]
fn any_trust_service_provider_is_accepted() {
    for algorithm in ["R1-AT0", "R1-AT3", "R1-AT12"] {
        assert!(
            Payload::new().algorithm(algorithm).parse().is_some(),
            "{algorithm}"
        );
    }
}

#[test]
fn unknown_algorithms_are_rejected() {
    for algorithm in ["R2-AT1", "R1-DE1", "R1-AT", "R1-ATx", "r1-at1", ""] {
        assert_eq!(
            Payload::new().algorithm(algorithm).parse(),
            None,
            "{algorithm:?}"
        );
    }
}

#[test]
fn malformed_datetimes_are_rejected() {
    for datetime in [
        "2026-11-03 11:45:55",
        "2026-11-03T11:45",
        "2026-11-03T11:45:55Z",
        "2026-11-03T11:45:55.000",
        "2026-13-03T11:45:55",
        "2026-02-30T11:45:55",
        "2026-11-03T24:00:00",
        "03.11.2026 11:45:55",
        "+2026-11-03T11:45:5",
        "",
    ] {
        assert_eq!(
            Payload::new().datetime(datetime).parse(),
            None,
            "{datetime:?}"
        );
    }
}

#[test]
fn malformed_amounts_are_rejected() {
    for amount in ["12.34", "12,3", "", "1.234,56", "12,34 ", "abc"] {
        let payload = Payload::new().amounts([amount, "0,00", "0,00", "0,00", "0,00"]);

        assert_eq!(payload.parse(), None, "{amount:?}");
    }
}

#[test]
fn a_total_beyond_decimal_is_rejected() {
    // Each fits in a `Decimal` (at most about 7.9e28), their sum does not.
    let huge = format!("7{},00", "0".repeat(28));

    assert_eq!(
        Payload::new()
            .amounts([&huge, &huge, "0,00", "0,00", "0,00"])
            .parse(),
        None
    );
}

#[test]
fn empty_fields_are_rejected() {
    let payload = Payload::new().build();
    let fields: Vec<&str> = payload[1..].split('_').collect();
    // The register id, the receipt number and every field after the amounts.
    for index in [1, 2, 9, 10, 11, 12] {
        let mut fields = fields.clone();
        fields[index] = "";

        assert_eq!(
            RksvParser.parse(&format!("_{}", fields.join("_"))),
            None,
            "{index}"
        );
    }
}

#[test]
fn signature_fields_must_be_base64() {
    assert_eq!(Payload::new().counter("not base64!").parse(), None);
}

#[test]
fn payloads_with_a_wrong_number_of_fields_are_rejected() {
    let payload = Payload::new().build();
    let (shorter, _) = payload.rsplit_once('_').unwrap();

    assert_eq!(RksvParser.parse(shorter), None);
    assert_eq!(RksvParser.parse(&format!("{payload}_extra")), None);
    // A register id with `_` shifts every field.
    assert_eq!(Payload::new().register_id("KASSE_01").parse(), None);
}

#[test]
fn other_payloads_are_rejected_without_panicking() {
    let payload = Payload::new().build();
    for text in [
        "",
        "_",
        "R1-AT1_KASSE-01",
        &payload[1..],
        "https://example.com/beleg",
        "V0;955002-00;Kassenbeleg-V1;Beleg^0.00_2.55_0.00_0.00_0.00^2.55:Bar",
        "_______________",
        "_R1-AT1_ä_ö_ü",
    ] {
        assert_eq!(RksvParser.parse(text), None, "{text:?}");
    }
}

#[test]
fn every_prefix_without_a_signature_is_rejected_without_panicking() {
    let payload = Payload::new().build();
    let signature_start = payload.rfind('_').unwrap() + 1;
    for end in 0..signature_start {
        assert_eq!(RksvParser.parse(&payload[..end]), None, "{end}");
    }
}
