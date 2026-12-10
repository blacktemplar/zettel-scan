use std::str::FromStr;

use jiff::civil::datetime;

use super::*;

/// Builds a DSFinV-K payload: by default a valid sale of 12.34 at 19 %, paid cash, ending
/// 2026-11-03 10:45:55 UTC. The signature fields are made up.
#[derive(Debug, Clone)]
struct Payload {
    version: String,
    register_serial: String,
    process_type: String,
    kind: String,
    amounts: [String; 5],
    payments: String,
    start_time: String,
    end_time: String,
    signature: String,
}

impl Payload {
    fn new() -> Self {
        Self {
            version: "V0".to_owned(),
            register_serial: "955002-00".to_owned(),
            process_type: "Kassenbeleg-V1".to_owned(),
            kind: "Beleg".to_owned(),
            amounts: ["12.34", "0.00", "0.00", "0.00", "0.00"].map(str::to_owned),
            payments: "12.34:Bar".to_owned(),
            start_time: "2026-11-03T10:45:50.000Z".to_owned(),
            end_time: "2026-11-03T10:45:55.000Z".to_owned(),
            signature: "c2lnbmF0dXJl".to_owned(),
        }
    }

    fn version(mut self, version: &str) -> Self {
        self.version = version.to_owned();
        self
    }

    fn register_serial(mut self, register_serial: &str) -> Self {
        self.register_serial = register_serial.to_owned();
        self
    }

    fn process_type(mut self, process_type: &str) -> Self {
        self.process_type = process_type.to_owned();
        self
    }

    /// The process data's `Vorgangstyp`.
    fn kind(mut self, kind: &str) -> Self {
        self.kind = kind.to_owned();
        self
    }

    /// 19 %, 7 %, 10.7 %, 5.5 %, 0 %.
    fn amounts(mut self, amounts: [&str; 5]) -> Self {
        self.amounts = amounts.map(str::to_owned);
        self
    }

    fn payments(mut self, payments: &str) -> Self {
        self.payments = payments.to_owned();
        self
    }

    fn start_time(mut self, start_time: &str) -> Self {
        self.start_time = start_time.to_owned();
        self
    }

    fn end_time(mut self, end_time: &str) -> Self {
        self.end_time = end_time.to_owned();
        self
    }

    fn signature(mut self, signature: &str) -> Self {
        self.signature = signature.to_owned();
        self
    }

    fn build(&self) -> String {
        format!(
            "{};{};{};{}^{}^{};18;112;{};{};ecdsa-plain-SHA256;unixTime;{};cHVibGljLWtleQ==",
            self.version,
            self.register_serial,
            self.process_type,
            self.kind,
            self.amounts.join("_"),
            self.payments,
            self.start_time,
            self.end_time,
            self.signature,
        )
    }

    fn parse(&self) -> Option<QrReceiptData> {
        DsfinvkParser.parse(&self.build())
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

fn payment(method: QrPaymentMethod, amount: &str, currency: Option<&str>) -> QrPayment {
    QrPayment {
        method,
        amount: dec(amount),
        currency: currency.map(str::to_owned),
    }
}

#[test]
fn parses_a_sale() {
    let data = Payload::new()
        .register_serial("REG-7")
        .end_time("2025-03-14T08:05:07.000Z")
        .parse()
        .unwrap();

    assert_eq!(
        data,
        QrReceiptData {
            datetime: datetime(2025, 3, 14, 9, 5, 7, 0),
            total: dec("12.34"),
            vat: vec![vat(Some("19"), "12.34")],
            register_id: Some("REG-7".to_owned()),
            kind: QrReceiptKind::Sale,
            payments: vec![payment(QrPaymentMethod::Cash, "12.34", None)],
        }
    );
}

#[test]
fn the_end_time_is_converted_to_german_time() {
    for (end_time, local) in [
        (
            "2026-01-15T12:00:00.000Z",
            datetime(2026, 1, 15, 13, 0, 0, 0),
        ),
        (
            "2026-07-15T12:00:00.000Z",
            datetime(2026, 7, 15, 14, 0, 0, 0),
        ),
        // Summer time starts at 01:00 UTC on the last Sunday of March ..
        ("2026-03-29T00:59:59Z", datetime(2026, 3, 29, 1, 59, 59, 0)),
        ("2026-03-29T01:00:00Z", datetime(2026, 3, 29, 3, 0, 0, 0)),
        // .. and ends at 01:00 UTC on the last Sunday of October.
        ("2026-10-25T00:59:59Z", datetime(2026, 10, 25, 2, 59, 59, 0)),
        ("2026-10-25T01:00:00Z", datetime(2026, 10, 25, 2, 0, 0, 0)),
        // Before midnight UTC can be the next day in Germany.
        (
            "2026-12-31T23:30:00.000Z",
            datetime(2027, 1, 1, 0, 30, 0, 0),
        ),
    ] {
        let data = Payload::new().end_time(end_time).parse().unwrap();

        assert_eq!(data.datetime, local, "{end_time}");
    }
}

#[test]
fn total_is_the_sum_of_all_rates_and_vat_lists_the_non_zero_ones() {
    let data = Payload::new()
        .amounts(["10.00", "2.50", "1.07", "0.55", "-1.00"])
        .payments("13.12:Unbar")
        .parse()
        .unwrap();

    assert_eq!(data.total, dec("13.12"));
    assert_eq!(
        data.vat,
        [
            vat(Some("19"), "10.00"),
            vat(Some("7"), "2.50"),
            vat(Some("10.7"), "1.07"),
            vat(Some("5.5"), "0.55"),
            vat(Some("0"), "-1.00"),
        ]
    );
}

#[test]
fn rates_19_and_7_are_unknown_in_the_second_half_of_2020() {
    let amounts = ["1.00", "2.00", "0.00", "0.00", "3.00"];
    for (end_time, rates) in [
        ("2020-06-30T21:59:59Z", [Some("19"), Some("7"), Some("0")]),
        ("2020-06-30T22:00:00Z", [None, None, Some("0")]),
        ("2020-12-31T22:59:59Z", [None, None, Some("0")]),
        ("2020-12-31T23:00:00Z", [Some("19"), Some("7"), Some("0")]),
    ] {
        let data = Payload::new()
            .amounts(amounts)
            .end_time(end_time)
            .parse()
            .unwrap();

        let actual: Vec<_> = data.vat.iter().map(|vat| vat.rate).collect();
        assert_eq!(actual, rates.map(|rate| rate.map(dec)), "{end_time}");
    }
}

#[test]
fn payments_are_split_into_cash_and_non_cash() {
    let data = Payload::new()
        .payments("10.00:Bar_5.00:Bar:CHF_2.34:Unbar")
        .parse()
        .unwrap();

    assert_eq!(
        data.payments,
        [
            payment(QrPaymentMethod::Cash, "10.00", None),
            payment(QrPaymentMethod::Cash, "5.00", Some("CHF")),
            payment(QrPaymentMethod::NonCash, "2.34", None),
        ]
    );
}

#[test]
fn no_payments_are_accepted() {
    let data = Payload::new().payments("").parse().unwrap();

    assert_eq!(data.payments, []);
}

#[test]
fn malformed_payments_are_rejected() {
    for payments in [
        "12.34",
        "12.34:Card",
        "12.34:bar",
        "12,34:Bar",
        "12.34:Bar:chf",
        "12.34:Bar:EURO",
        "12.34:Bar:CHF:x",
        "12.34:Bar_",
        ":Bar",
    ] {
        assert_eq!(
            Payload::new().payments(payments).parse(),
            None,
            "{payments:?}"
        );
    }
}

#[test]
fn training_receipts_and_cancellations_are_recognized() {
    for (kind, expected) in [
        ("AVTraining", QrReceiptKind::Training),
        ("AVBelegstorno", QrReceiptKind::Cancellation),
    ] {
        assert_eq!(
            Payload::new().kind(kind).parse().unwrap().kind,
            expected,
            "{kind}"
        );
    }
}

#[test]
fn transactions_other_than_receipts_are_rejected() {
    for kind in [
        "AVTransfer",
        "AVBestellung",
        "AVBelegabbruch",
        "AVSachbezug",
        "AVSonstige",
        "AVRechnung",
        "",
    ] {
        assert_eq!(Payload::new().kind(kind).parse(), None, "{kind:?}");
    }
}

#[test]
fn process_type_ignores_case() {
    assert!(
        Payload::new()
            .process_type("KassenBeleg-V1")
            .parse()
            .is_some()
    );
}

#[test]
fn other_process_types_and_versions_are_rejected() {
    for process_type in ["Bestellung-V1", "SonstigerVorgang", "Kassenbeleg-V2", ""] {
        let payload = Payload::new().process_type(process_type);

        assert_eq!(payload.parse(), None, "{process_type:?}");
    }
    assert_eq!(Payload::new().version("V1").parse(), None);
}

#[test]
fn malformed_amounts_are_rejected() {
    for amount in ["12,34", "12.3", "", "1,234.56", "abc"] {
        let payload = Payload::new().amounts([amount, "0.00", "0.00", "0.00", "0.00"]);

        assert_eq!(payload.parse(), None, "{amount:?}");
    }
}

#[test]
fn malformed_times_are_rejected() {
    for time in [
        "2026-11-03T10:45:55",
        "2026-11-03 10:45",
        "1573467900",
        "2026-13-03T10:45:55.000Z",
        "",
    ] {
        assert_eq!(Payload::new().end_time(time).parse(), None, "end {time:?}");
        assert_eq!(
            Payload::new().start_time(time).parse(),
            None,
            "start {time:?}"
        );
    }
}

#[test]
fn malformed_fields_are_rejected() {
    assert_eq!(Payload::new().register_serial("").parse(), None);
    assert_eq!(Payload::new().signature("").parse(), None);
    assert_eq!(Payload::new().signature("not base64!").parse(), None);
    // A `;` or `^` in a field shifts the others.
    assert_eq!(Payload::new().register_serial("A;B").parse(), None);
    assert_eq!(Payload::new().kind("Beleg^x").parse(), None);
    assert_eq!(
        Payload::new()
            .amounts(["1.00", "0.00", "0.00", "0.00", "0.00_0.00"])
            .parse(),
        None
    );

    let payload = Payload::new().build();
    let fields: Vec<&str> = payload.split(';').collect();
    // Transaction number, signature counter, algorithm, log time format, public key.
    for (index, value) in [(4, "x"), (4, ""), (5, "-1"), (8, ""), (9, ""), (11, "")] {
        let mut fields = fields.clone();
        fields[index] = value;

        assert_eq!(
            DsfinvkParser.parse(&fields.join(";")),
            None,
            "{index}: {value:?}"
        );
    }
}

#[test]
fn payloads_with_a_wrong_number_of_fields_are_rejected() {
    let payload = Payload::new().build();
    let (shorter, _) = payload.rsplit_once(';').unwrap();

    assert_eq!(DsfinvkParser.parse(shorter), None);
    assert_eq!(DsfinvkParser.parse(&format!("{payload};extra")), None);
}

#[test]
fn other_payloads_are_rejected_without_panicking() {
    for text in [
        "",
        ";;;;;;;;;;;",
        "V0",
        "_R1-AT1_KASSE-01_4711_2026-11-03T11:45:55_12,34_0,00_0,00_0,00_0,00_VFJB_x_eA==_eA==",
        "V0;ä;ö;ü;;;;;;;;",
    ] {
        assert_eq!(DsfinvkParser.parse(text), None, "{text:?}");
    }
}

#[test]
fn every_prefix_without_a_public_key_is_rejected_without_panicking() {
    let payload = Payload::new().build();
    let key_start = payload.rfind(';').unwrap() + 1;
    for end in 0..key_start {
        assert_eq!(DsfinvkParser.parse(&payload[..end]), None, "{end}");
    }
}
