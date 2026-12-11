use serde_json::{Value, json};

use super::*;
use crate::{
    locale::{Locale, LocaleSet},
    test_support::PackBuilder,
};

fn config() -> LlmConfig {
    LlmConfig {
        base_url: "http://llm:8080/v1".to_owned(),
        model: "model".to_owned(),
        output: OutputMode::default(),
        temperature: None,
        reasoning_effort: None,
        max_input_chars: None,
        prompt: None,
        items: false,
    }
}

fn body(request: &HttpRequest) -> &Map<String, Value> {
    request.body.as_ref().and_then(Value::as_object).unwrap()
}

fn message(request: &HttpRequest, index: usize) -> &str {
    body(request)["messages"][index]["content"]
        .as_str()
        .unwrap()
}

/// The chat completion response whose message is `content`.
fn completion(content: &str) -> HttpResponse {
    HttpResponse {
        status: 200,
        body: json!({"choices": [{"message": {"role": "assistant", "content": content}}]})
            .to_string()
            .into_bytes(),
    }
}

#[test]
fn posts_to_the_chat_completions_of_the_base_url() {
    let config = LlmConfig {
        base_url: "http://llm:8080/v1/".to_owned(),
        ..config()
    };

    let request = request(&config, None, "SUMME 1,00", &Hints::default());

    assert_eq!(request.method, Method::Post);
    assert_eq!(request.url, "http://llm:8080/v1/chat/completions");
    assert_eq!(body(&request)["model"], "model");
}

#[test]
fn sends_the_receipt_text_as_the_user_message() {
    let request = request(&config(), None, "BILLA\nSUMME 1,00", &Hints::default());

    assert_eq!(message(&request, 1), "BILLA\nSUMME 1,00");
}

#[test]
fn cuts_the_text_to_the_maximum_characters() {
    let config = LlmConfig {
        max_input_chars: Some(3),
        ..config()
    };

    let request = request(&config, None, "MÜLLER", &Hints::default());

    assert_eq!(message(&request, 1), "MÜL");
}

#[test]
fn sends_the_schema_as_response_format_in_json_schema_mode() {
    let request = request(&config(), None, "", &Hints::default());

    let format = &body(&request)["response_format"];
    assert_eq!(format["type"], "json_schema");
    assert_eq!(format["json_schema"]["schema"], schema(&[], false));
}

#[test]
fn asks_for_a_json_object_in_json_object_mode() {
    let config = LlmConfig {
        output: OutputMode::JsonObject,
        ..config()
    };

    let request = request(&config, None, "", &Hints::default());

    assert_eq!(
        body(&request)["response_format"],
        json!({"type": "json_object"})
    );
}

#[test]
fn sends_no_response_format_in_prompt_mode() {
    let config = LlmConfig {
        output: OutputMode::Prompt,
        ..config()
    };

    let request = request(&config, None, "", &Hints::default());

    assert!(!body(&request).contains_key("response_format"));
}

#[test]
fn puts_the_schema_into_the_prompt_in_every_mode() {
    for output in [
        OutputMode::JsonSchema,
        OutputMode::JsonObject,
        OutputMode::Prompt,
    ] {
        let config = LlmConfig { output, ..config() };

        let request = request(&config, None, "", &Hints::default());

        assert!(
            message(&request, 0).contains(&schema(&[], false).to_string()),
            "{output:?}"
        );
    }
}

#[test]
fn replaces_the_default_prompt_with_the_configured_one() {
    let config = LlmConfig {
        prompt: Some("Read the receipt.".to_owned()),
        ..config()
    };

    let request = request(&config, None, "", &Hints::default());

    assert!(message(&request, 0).starts_with("Read the receipt.\n"));
    assert!(!message(&request, 0).contains(DEFAULT_PROMPT));
}

#[test]
fn tells_the_hints_in_the_prompt() {
    let hints = Hints {
        countries: vec!["AT".to_owned(), "DE".to_owned()],
        currencies: vec!["EUR".to_owned()],
        date_formats: vec!["DD.MM.YYYY".to_owned()],
        categories: vec!["Groceries".to_owned()],
    };

    let request = request(&config(), None, "", &hints);

    let prompt = message(&request, 0);
    assert!(prompt.contains("most likely from AT, DE."), "{prompt}");
    assert!(prompt.contains("Currency: EUR."), "{prompt}");
    assert!(prompt.contains("printed as DD.MM.YYYY."), "{prompt}");
    assert!(prompt.contains("Categories: Groceries."), "{prompt}");
}

#[test]
fn sends_temperature_and_reasoning_effort_only_if_configured() {
    let unset = request(&config(), None, "", &Hints::default());
    let config = LlmConfig {
        temperature: Some(0.0),
        reasoning_effort: Some("none".to_owned()),
        ..config()
    };

    let set = request(&config, None, "", &Hints::default());

    assert!(!body(&unset).contains_key("temperature"));
    assert!(!body(&unset).contains_key("reasoning_effort"));
    assert_eq!(body(&set)["temperature"], 0.0);
    assert_eq!(body(&set)["reasoning_effort"], "none");
}

#[test]
fn sends_the_api_key_as_bearer_token() {
    let with_key = request(&config(), Some("secret"), "", &Hints::default());
    let without = request(&config(), None, "", &Hints::default());

    assert_eq!(
        with_key.headers,
        [("Authorization".to_owned(), "Bearer secret".to_owned())]
    );
    assert!(without.headers.is_empty());
}

#[test]
fn asks_for_a_summary_instead_of_items_by_default() {
    let request = request(&config(), None, "", &Hints::default());

    let properties = &body(&request)["response_format"]["json_schema"]["schema"]["properties"];
    assert!(properties.get("summary").is_some());
    assert!(properties.get("items").is_none());
    assert!(message(&request, 0).contains(SUMMARY_PROMPT));
}

#[test]
fn asks_for_items_if_configured() {
    let config = LlmConfig {
        items: true,
        ..config()
    };

    let request = request(&config, None, "", &Hints::default());

    let properties = &body(&request)["response_format"]["json_schema"]["schema"]["properties"];
    assert!(properties.get("items").is_some());
    assert!(properties.get("summary").is_none());
    assert!(message(&request, 0).contains(ITEMS_PROMPT));
}

#[test]
fn schema_offers_the_categories_or_null() {
    let schema = schema(&["Groceries".to_owned()], false);

    assert_eq!(
        schema["properties"]["category"]["enum"],
        json!(["Groceries", null])
    );
}

#[test]
fn schema_requires_every_property() {
    for items in [false, true] {
        let schema = schema(&[], items);

        let mut required: Vec<&str> = schema["required"]
            .as_array()
            .unwrap()
            .iter()
            .map(|name| name.as_str().unwrap())
            .collect();
        let mut properties: Vec<&str> = schema["properties"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        required.sort_unstable();
        properties.sort_unstable();
        assert_eq!(required, properties);
    }
}

#[test]
fn hints_of_the_locales_without_repeats() {
    let pack = |code: &str, formats: Value| {
        let pack = PackBuilder::new()
            .set("code", code)
            .set("date_formats", formats)
            .build()
            .unwrap();
        Locale::new(pack, None)
    };
    let locales = LocaleSet::new(vec![
        pack("at", json!(["%d.%m.%Y %H:%M"])),
        pack("de", json!(["%d.%m.%Y %H:%M", "%d.%m.%y"])),
    ])
    .unwrap();

    let hints = Hints::new(&locales, vec!["Groceries".to_owned()]);

    assert_eq!(
        hints,
        Hints {
            countries: vec!["AT".to_owned(), "DE".to_owned()],
            currencies: vec!["EUR".to_owned()],
            date_formats: vec!["DD.MM.YYYY hh:mm".to_owned(), "DD.MM.YY".to_owned()],
            categories: vec!["Groceries".to_owned()],
        }
    );
}

#[test]
fn reads_the_answer_of_a_completion() {
    let response = completion(r#"{"merchant": "BILLA", "total": "12,34", "payment": "cash"}"#);

    let answer = answer(&response).unwrap();

    assert_eq!(
        answer,
        LlmAnswer {
            merchant: Some("BILLA".to_owned()),
            total: Some("12,34".to_owned()),
            payment: Some(PaymentAnswer::Cash),
            ..LlmAnswer::default()
        }
    );
}

#[test]
fn reads_items() {
    let response = completion(r#"{"items": [{"name": "Milch", "amount": "1,49"}]}"#);

    let answer = answer(&response).unwrap();

    assert_eq!(
        answer.items,
        [ItemAnswer {
            name: "Milch".to_owned(),
            amount: Some("1,49".to_owned())
        }]
    );
}

#[test]
fn ignores_unknown_fields_of_the_answer() {
    let response = completion(r#"{"merchant": "BILLA", "address": "Wien"}"#);

    assert_eq!(
        answer(&response).unwrap().merchant.as_deref(),
        Some("BILLA")
    );
}

#[test]
fn takes_the_json_out_of_a_code_fence_after_thinking() {
    let response = completion(
        "<think>The total is {12,34}.</think>\nHere it is:\n```json\n{\"total\": \"12,34\"}\n```",
    );

    assert_eq!(answer(&response).unwrap().total.as_deref(), Some("12,34"));
}

#[test]
fn reports_a_reply_without_an_answer_with_the_reply() {
    let reply = "I cannot read this receipt.";

    let error = answer(&completion(reply)).unwrap_err();

    assert!(
        matches!(&error, AnswerError::Invalid { reply: got, .. } if got == reply),
        "{error:?}"
    );
}

#[test]
fn reports_an_error_status_with_the_body() {
    let response = HttpResponse {
        status: 404,
        body: b"model not found".to_vec(),
    };

    let error = answer(&response).unwrap_err();

    assert!(
        matches!(&error, AnswerError::Status { status: 404, body } if body == "model not found"),
        "{error:?}"
    );
}

#[test]
fn reports_a_response_without_a_message() {
    let response = HttpResponse {
        status: 200,
        body: br#"{"choices": []}"#.to_vec(),
    };

    assert!(matches!(answer(&response), Err(AnswerError::NoMessage)));
}

#[test]
fn reports_a_response_that_is_no_completion() {
    let response = HttpResponse {
        status: 200,
        body: b"<html>proxy error</html>".to_vec(),
    };

    assert!(matches!(
        answer(&response),
        Err(AnswerError::NotChatCompletion(_))
    ));
}

#[test]
fn readable_format_of_a_strtime_format() {
    assert_eq!(readable_format("%d.%m.%Y %H:%M:%S"), "DD.MM.YYYY hh:mm:ss");
}

#[test]
fn reads_the_token_counts() {
    let response = HttpResponse {
        status: 200,
        body: json!({"choices": [], "usage": {"prompt_tokens": 900, "completion_tokens": 80}})
            .to_string()
            .into_bytes(),
    };

    assert_eq!(
        usage(&response),
        Some(Usage {
            prompt_tokens: 900,
            completion_tokens: 80
        })
    );
}

#[test]
fn reads_no_token_counts_of_a_response_without() {
    assert_eq!(usage(&completion("{}")), None);
}
