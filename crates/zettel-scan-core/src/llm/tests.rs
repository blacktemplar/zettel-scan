use serde_json::{Value, json};

use super::*;

fn config() -> LlmConfig {
    LlmConfig {
        base_url: "http://llm:8080/v1".to_owned(),
        model: "model".to_owned(),
        output: OutputMode::default(),
        temperature: None,
        reasoning_effort: String::new(),
        max_input_chars: None,
        prompt: None,
        items: false,
        image_megapixels: DEFAULT_IMAGE_MEGAPIXELS,
        hosted: false,
        hosted_photo: false,
    }
}

fn body(request: &HttpRequest) -> &Map<String, Value> {
    match &request.body {
        Body::Json(Value::Object(body)) => body,
        other => panic!("{other:?}"),
    }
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

    let request = request(&config, None, "SUMME 1,00", &[]);

    assert_eq!(request.method, Method::Post);
    assert_eq!(request.url, "http://llm:8080/v1/chat/completions");
    assert_eq!(body(&request)["model"], "model");
}

#[test]
fn sends_the_receipt_text_as_the_user_message() {
    let request = request(&config(), None, "BILLA\nSUMME 1,00", &[]);

    assert_eq!(message(&request, 1), "BILLA\nSUMME 1,00");
}

#[test]
fn sends_the_photo_before_the_receipt_text() {
    let request = request_with_image(
        &config(),
        None,
        "BILLA",
        Some("data:image/jpeg;base64,AAAA"),
        &[],
    );

    assert_eq!(
        body(&request)["messages"][1]["content"],
        json!([
            {"type": "image_url", "image_url": {"url": "data:image/jpeg;base64,AAAA"}},
            {"type": "text", "text": "BILLA"},
        ])
    );
}

#[test]
fn cuts_the_text_to_the_maximum_characters() {
    let config = LlmConfig {
        max_input_chars: Some(3),
        ..config()
    };

    let request = request(&config, None, "MÜLLER", &[]);

    assert_eq!(message(&request, 1), "MÜL");
}

#[test]
fn sends_the_schema_as_response_format_in_json_schema_mode() {
    let request = request(&config(), None, "", &[]);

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

    let request = request(&config, None, "", &[]);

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

    let request = request(&config, None, "", &[]);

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

        let request = request(&config, None, "", &[]);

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

    let request = request(&config, None, "", &[]);

    assert!(message(&request, 0).starts_with("Read the receipt.\n"));
    assert!(!message(&request, 0).contains(DEFAULT_PROMPT));
}

#[test]
fn tells_the_categories_in_the_prompt() {
    let request = request(
        &config(),
        None,
        "",
        &["Groceries".to_owned(), "Fuel".to_owned()],
    );

    let prompt = message(&request, 0);
    assert!(prompt.contains("Categories: Groceries, Fuel."), "{prompt}");
}

#[test]
fn names_no_categories_without() {
    let request = request(&config(), None, "", &[]);

    assert!(!message(&request, 0).contains("Categories"));
}

#[test]
fn turns_thinking_off_unless_configured() {
    let config: LlmConfig =
        serde_json::from_value(serde_json::json!({ "base_url": "u", "model": "m" })).unwrap();

    assert_eq!(config.reasoning_effort, "none");
}

#[test]
fn sends_temperature_and_reasoning_effort_only_if_configured() {
    let unset = request(&config(), None, "", &[]);
    let config = LlmConfig {
        temperature: Some(0.0),
        reasoning_effort: "none".to_owned(),
        ..config()
    };

    let set = request(&config, None, "", &[]);

    assert!(!body(&unset).contains_key("temperature"));
    assert!(!body(&unset).contains_key("reasoning_effort"));
    assert_eq!(body(&set)["temperature"], 0.0);
    assert_eq!(body(&set)["reasoning_effort"], "none");
}

#[test]
fn sends_the_api_key_as_bearer_token() {
    let with_key = request(&config(), Some("secret"), "", &[]);
    let without = request(&config(), None, "", &[]);

    assert_eq!(
        with_key.headers,
        [("Authorization".to_owned(), "Bearer secret".to_owned())]
    );
    assert!(without.headers.is_empty());
}

#[test]
fn asks_for_a_summary_instead_of_items_by_default() {
    let request = request(&config(), None, "", &[]);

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

    let request = request(&config, None, "", &[]);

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
    let request = request(&config(), None, "BILLA", &[]);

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

    assert!(
        matches!(&error, AnswerError::CutOff { reply } if reply == "{\"total\": "),
        "{error:?}"
    );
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

fn choice_input() -> ChoiceInput {
    ChoiceInput {
        receipt: "merchant as read: SPAR-Supermarkt".to_owned(),
        candidates: vec![
            ("Spar".to_owned(), "Groceries 100%".to_owned()),
            (
                "Interspar".to_owned(),
                "no bookings with a category".to_owned(),
            ),
        ],
        categories: vec!["Groceries".to_owned(), "Household".to_owned()],
    }
}

#[test]
fn asks_to_choose_among_the_candidates_and_categories() {
    let request = choice_request(&config(), None, &choice_input());

    let format = &body(&request)["response_format"]["json_schema"];
    assert_eq!(format["name"], "choice");
    let properties = &format["schema"]["properties"];
    assert_eq!(
        properties["merchant"]["enum"],
        json!(["Spar", "Interspar", null])
    );
    assert_eq!(
        properties["category"]["enum"],
        json!(["Groceries", "Household", null])
    );
    assert_eq!(
        message(&request, 1),
        "Receipt:\nmerchant as read: SPAR-Supermarkt\n\nCandidates:\n- Spar: Groceries 100%\n\
         - Interspar: no bookings with a category\n\nCategories: Groceries, Household"
    );
    assert!(message(&request, 0).starts_with(CHOICE_PROMPT));
}

#[test]
fn takes_any_category_if_the_user_has_none() {
    let input = ChoiceInput {
        categories: Vec::new(),
        ..choice_input()
    };

    let request = choice_request(&config(), None, &input);

    let schema = &body(&request)["response_format"]["json_schema"]["schema"];
    assert_eq!(
        schema["properties"]["category"],
        json!({"type": ["string", "null"]})
    );
}

#[test]
fn reads_the_choice_from_the_reply() {
    let reply = "<think>hm</think>```json\n{\"merchant\": \"Spar\", \"category\": null}\n```";

    assert_eq!(
        choice_answer(reply).unwrap(),
        ChoiceAnswer {
            merchant: Some("Spar".to_owned()),
            category: None,
        }
    );
    assert!(choice_answer("no").is_err());
}

#[test]
fn takes_addresses_of_private_networks_as_private() {
    for host in [
        "127.0.0.1",
        "10.1.2.3",
        "172.16.0.1",
        "192.168.1.20",
        "169.254.1.1",
        "100.101.102.103",
        "::1",
        "fd7a:115c:a1e0::1",
        "fe80::1",
        "::ffff:192.168.1.20",
    ] {
        assert!(is_private_host(host), "{host}");
    }
}

#[test]
fn takes_public_addresses_as_not_private() {
    for host in [
        "8.8.8.8",
        "100.128.0.1",
        "172.32.0.1",
        "2001:db8::1",
        "::ffff:8.8.8.8",
    ] {
        assert!(!is_private_host(host), "{host}");
    }
}

#[test]
fn takes_names_of_private_networks_as_private() {
    for host in [
        "localhost",
        "ollama",
        "server.local",
        "host.docker.internal",
        "nas.lan",
        "box.home.arpa",
        "box.tail1234.ts.net",
        "Server.Local.",
    ] {
        assert!(is_private_host(host), "{host}");
    }
}

#[test]
fn takes_other_names_as_not_private() {
    for host in ["api.openai.com", "llm.example.org", "local.example.com", ""] {
        assert!(!is_private_host(host), "{host}");
    }
}

#[test]
fn reads_a_config_without_hosted_as_not_hosted() {
    let config: LlmConfig =
        serde_json::from_value(json!({ "base_url": "http://llm:8080/v1", "model": "m" })).unwrap();

    assert!(!config.hosted);
    assert!(!config.hosted_photo);
}
