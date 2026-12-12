use serde_json::{Value, json};

use super::*;
use crate::{
    locale::{Locale, LocaleSet, PaymentWords},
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
        payment_words: PaymentWords {
            cash: vec!["BAR".to_owned()],
            ..PaymentWords::default()
        },
        categories: vec!["Groceries".to_owned()],
    };

    let request = request(&config(), None, "", &hints);

    let prompt = message(&request, 0);
    assert!(prompt.contains("most likely from AT, DE."), "{prompt}");
    assert!(prompt.contains("Currency: EUR."), "{prompt}");
    assert!(prompt.contains("printed as DD.MM.YYYY."), "{prompt}");
    assert!(prompt.contains("Words for cash: BAR."), "{prompt}");
    assert!(!prompt.contains("Words for debit"), "{prompt}");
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
    let pack = |code: &str, formats: Value, cash: Value| {
        let pack = PackBuilder::new()
            .set("code", code)
            .set("date_formats", formats)
            .set("payment.cash", cash)
            .build()
            .unwrap();
        Locale::new(pack, None)
    };
    let locales = LocaleSet::new(vec![
        pack("at", json!(["%d.%m.%Y %H:%M"]), json!(["BAR", "RÜCKGELD"])),
        pack("de", json!(["%d.%m.%Y %H:%M", "%d.%m.%y"]), json!(["BAR"])),
    ])
    .unwrap();

    let hints = Hints::new(&locales, vec!["Groceries".to_owned()]);

    assert_eq!(
        hints,
        Hints {
            countries: vec!["AT".to_owned(), "DE".to_owned()],
            currencies: vec!["EUR".to_owned()],
            date_formats: vec!["DD.MM.YYYY hh:mm".to_owned(), "DD.MM.YY".to_owned()],
            payment_words: PaymentWords {
                cash: vec!["BAR".to_owned(), "RÜCKGELD".to_owned()],
                ..PaymentWords::default()
            },
            categories: vec!["Groceries".to_owned()],
        }
    );
}

#[test]
fn reads_the_answer_of_a_completion() {
    let reply = r#"{"merchant": "BILLA", "total": "12,34", "payment": "cash"}"#;

    let answer = answer(reply).unwrap();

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
    let reply = r#"{"items": [{"name": "Milch", "amount": "1,49"}]}"#;

    let answer = answer(reply).unwrap();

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
    let reply = r#"{"merchant": "BILLA", "address": "Wien"}"#;

    assert_eq!(answer(reply).unwrap().merchant.as_deref(), Some("BILLA"));
}

#[test]
fn takes_the_json_out_of_a_code_fence_after_thinking() {
    let reply =
        "<think>The total is {12,34}.</think>\nHere it is:\n```json\n{\"total\": \"12,34\"}\n```";

    assert_eq!(answer(reply).unwrap().total.as_deref(), Some("12,34"));
}

#[test]
fn reports_a_reply_without_an_answer_with_the_reply() {
    let reply = "I cannot read this receipt.";

    let error = answer(reply).unwrap_err();

    assert!(
        matches!(&error, AnswerError::Invalid { reply: got, .. } if got == reply),
        "{error:?}"
    );
}

#[test]
fn readable_format_of_a_strtime_format() {
    assert_eq!(readable_format("%d.%m.%Y %H:%M:%S"), "DD.MM.YYYY hh:mm:ss");
}

fn messages(request: &HttpRequest) -> &Vec<Value> {
    body(request)["messages"].as_array().unwrap()
}

#[test]
fn country_request_asks_for_the_country_after_the_receipt_without_format() {
    let request = country_request(&config(), None, "BILLA", &[]);

    let messages = messages(&request);
    assert_eq!(messages[1]["content"], "BILLA");
    assert_eq!(messages.last().unwrap()["content"], COUNTRY_QUESTION);
    assert!(!body(&request).contains_key("response_format"));
}

#[test]
fn second_turn_starts_with_the_first_and_its_reply() {
    let first = country_request(&config(), None, "BILLA", &[]);

    let second = request_after_country(&config(), None, "BILLA", "AT", &Hints::default());

    let (first, second) = (messages(&first), messages(&second));
    assert_eq!(second[..first.len()], first[..]);
    assert_eq!(second[first.len()]["role"], "assistant");
    assert_eq!(second[first.len()]["content"], "AT");
}

#[test]
fn second_turn_gives_the_hints_and_asks_for_the_answer_in_its_format() {
    let hints = Hints {
        payment_words: PaymentWords {
            cash: vec!["BAR".to_owned()],
            ..PaymentWords::default()
        },
        ..Hints::default()
    };

    let request = request_after_country(&config(), None, "", "AT", &hints);

    let last = messages(&request).last().unwrap()["content"]
        .as_str()
        .unwrap();
    assert!(last.starts_with("Words for cash: BAR.\n"), "{last}");
    assert!(last.ends_with(FIELDS_QUESTION), "{last}");
    assert_eq!(body(&request)["response_format"]["type"], "json_schema");
}

#[test]
fn country_is_the_first_uppercase_two_letter_word() {
    assert_eq!(country("AT").as_deref(), Some("at"));
    assert_eq!(country("It is ES.").as_deref(), Some("es"));
    assert_eq!(
        country("<think>Maybe DE or AT</think>\nAT").as_deref(),
        Some("at")
    );
}

#[test]
fn country_is_none_if_unknown_or_missing() {
    assert_eq!(country("XX"), None);
    assert_eq!(country("I cannot tell."), None);
}

#[test]
fn country_reply_is_the_reply_after_thinking() {
    assert_eq!(country_reply("<think>hm</think> AT\n"), "AT");
}

/// The events of a streamed chat completion whose message comes in the `pieces`, ending with
/// `finish_reason`.
fn events(pieces: &[&str], finish_reason: &str) -> Vec<String> {
    let mut events: Vec<String> = pieces
        .iter()
        .map(|piece| {
            json!({"choices": [{"index": 0, "delta": {"content": piece}, "finish_reason": null}]})
        })
        .chain([json!({"choices": [{"index": 0, "delta": {}, "finish_reason": finish_reason}]})])
        .map(|chunk| format!("data: {chunk}"))
        .collect();
    events.push("data: [DONE]".to_owned());
    events
}

fn read(lines: &[String]) -> Result<Reply, AnswerError> {
    let mut stream = ReplyStream::default();
    for line in lines {
        stream.read_line(line)?;
    }
    stream.finish()
}

#[test]
fn requests_a_stream_with_the_token_counts() {
    let request = request(&config(), None, "BILLA", &Hints::default());

    assert_eq!(body(&request)["stream"], true);
    assert_eq!(body(&request)["stream_options"]["include_usage"], true);
}

#[test]
fn joins_the_streamed_pieces_of_the_message() {
    let reply = read(&events(&["{\"total\": ", "\"1,49\"}"], "stop")).unwrap();

    assert_eq!(reply.content, "{\"total\": \"1,49\"}");
}

#[test]
fn skips_blank_lines_comments_and_other_fields() {
    let mut lines = vec![
        String::new(),
        ": keep-alive".to_owned(),
        "event: message".to_owned(),
    ];
    lines.extend(events(&["{}"], "stop"));

    assert_eq!(read(&lines).unwrap().content, "{}");
}

#[test]
fn counts_the_chunks_of_thinking_and_of_the_message() {
    let mut stream = ReplyStream::default();
    for reasoning in ["Total", " is"] {
        let chunk = json!({"choices": [{"delta": {"content": "", "reasoning": reasoning}}]});
        stream.read_line(&format!("data: {chunk}")).unwrap();
    }
    let chunk = json!({"choices": [{"delta": {"reasoning_content": "so"}}]});
    stream.read_line(&format!("data: {chunk}")).unwrap();
    for line in events(&["{}"], "stop") {
        stream.read_line(&line).unwrap();
    }

    assert_eq!(
        stream.progress(),
        Progress {
            thinking: 3,
            message: 1
        }
    );
}

#[test]
fn reads_the_token_counts() {
    let mut lines = events(&["{}"], "stop");
    let usage = json!({"choices": [], "usage": {
        "prompt_tokens": 900,
        "completion_tokens": 80,
        "prompt_tokens_details": {"cached_tokens": 850},
    }});
    lines.insert(lines.len() - 1, format!("data: {usage}"));

    assert_eq!(
        read(&lines).unwrap().usage,
        Some(Usage {
            prompt_tokens: 900,
            cached_tokens: Some(850),
            completion_tokens: 80
        })
    );
}

#[test]
fn reads_no_token_counts_of_a_stream_without() {
    assert_eq!(read(&events(&["{}"], "stop")).unwrap().usage, None);
}

#[test]
fn reports_a_reply_cut_off_at_the_token_limit() {
    let error = read(&events(&["{\"total\": "], "length")).unwrap_err();

    assert!(matches!(error, AnswerError::CutOff), "{error:?}");
}

#[test]
fn reports_a_stream_without_a_message() {
    let error = read(&events(&[], "stop")).unwrap_err();

    assert!(matches!(error, AnswerError::NoMessage), "{error:?}");
}

#[test]
fn reports_a_line_that_is_no_event() {
    let error = ReplyStream::default()
        .read_line("<html>proxy error</html>")
        .unwrap_err();

    assert!(
        matches!(&error, AnswerError::NotChatCompletion { line } if line.starts_with("<html>")),
        "{error:?}"
    );
}

#[test]
fn reports_an_event_that_is_no_chunk() {
    let error = ReplyStream::default()
        .read_line("data: [1, 2]")
        .unwrap_err();

    assert!(
        matches!(error, AnswerError::NotChatCompletion { .. }),
        "{error:?}"
    );
}

#[test]
fn reports_an_error_in_the_stream() {
    let error = ReplyStream::default()
        .read_line(r#"data: {"error": "model ran out of memory"}"#)
        .unwrap_err();

    assert!(
        matches!(&error, AnswerError::Server(message) if message == "model ran out of memory"),
        "{error:?}"
    );
}
