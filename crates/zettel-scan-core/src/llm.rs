//! Extraction by an LLM: the chat request for a receipt's OCR text, and the answer read from the
//! response. Any server speaking the OpenAI chat completions API works (PLAN.md §4.5).

use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::{
    http::{HttpRequest, Method},
    locale::{LocaleSet, PaymentWords},
    rows::Row,
};

/// What the model is told to do, unless [`LlmConfig::prompt`] replaces it.
pub const DEFAULT_PROMPT: &str = "\
You read the OCR text of a photo of a shopping receipt: its rows from top to bottom, with OCR \
errors (wrong or missing letters, digits read as letters). Extract what is printed on it.
- merchant: the shop's name as printed at the top; not its address, not the payment processor.
- vat_id: the shop's VAT identification number, if printed.
- date and time of the purchase.
- total: the amount of the total row as printed; null if that row is unreadable.
- amount_given and change: the amount handed over (cash or card) and the change returned, as \
printed.
- payment: cash, debit_card, credit_card, or other. A card named debit (e.g. Debit Mastercard, \
Visa Debit) is a debit card, whatever its brand.
- card_last4: the last four digits of the card paid with, if printed.
- category: of the purchase as a whole, one of the categories given, if any fits.
Copy values as printed; do not compute any. Use null for anything not on the receipt.";

/// The instruction for the items, if [`LlmConfig::items`].
const ITEMS_PROMPT: &str = "- items: the purchased items with their amounts, as printed.";

/// The instruction for the summary, unless [`LlmConfig::items`].
const SUMMARY_PROMPT: &str = "- summary: what was bought, in two to five words.";

/// The name of the answer's schema, in a `json_schema` response format.
const SCHEMA_NAME: &str = "receipt";

/// Where the model runs and how to ask it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LlmConfig {
    /// The API's base URL, to which `/chat/completions` is appended, e.g.
    /// `http://localhost:11434/v1`.
    pub base_url: String,
    /// Sent as `model`.
    pub model: String,
    #[serde(default)]
    pub output: OutputMode,
    /// Sent as `temperature`; `None` leaves the server's default.
    #[serde(default)]
    pub temperature: Option<f32>,
    /// Sent as `reasoning_effort` (e.g. `none`, to turn a thinking model's thinking off).
    #[serde(default)]
    pub reasoning_effort: Option<String>,
    /// The receipt's text is cut to this many characters.
    #[serde(default)]
    pub max_input_chars: Option<usize>,
    /// Replaces [`DEFAULT_PROMPT`].
    #[serde(default)]
    pub prompt: Option<String>,
    /// Whether the model lists the items (slow: the answer gets several times longer); else it
    /// summarizes what was bought in a few words.
    #[serde(default)]
    pub items: bool,
}

/// How the shape of the answer is enforced. The answer's schema is in the prompt in every mode.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutputMode {
    /// `response_format` of type `json_schema`: the server constrains the answer to the schema.
    #[default]
    JsonSchema,
    /// `response_format` of type `json_object`: the server constrains the answer to JSON.
    JsonObject,
    /// No `response_format`: the JSON is taken from the reply's text.
    Prompt,
}

/// What the model is told about the receipt's likely origin and the user's categories.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Hints {
    /// ISO 3166-1 alpha-2 codes, most likely first, e.g. `["AT", "DE"]`.
    pub countries: Vec<String>,
    /// ISO 4217 codes, e.g. `["EUR"]`.
    pub currencies: Vec<String>,
    /// How dates are printed, e.g. `["DD.MM.YYYY"]`.
    pub date_formats: Vec<String>,
    /// Words for the payment methods, as printed on receipts.
    pub payment_words: PaymentWords,
    /// The categories the model may choose from; none: it suggests none.
    pub categories: Vec<String>,
}

impl Hints {
    /// The hints of `locales` (countries, currencies, date formats and payment words, without
    /// repeats), with `categories`.
    pub fn new(locales: &LocaleSet, categories: Vec<String>) -> Self {
        let mut hints = Hints {
            categories,
            ..Hints::default()
        };
        for locale in locales.iter() {
            let pack = locale.pack();
            push_new(&mut hints.countries, pack.code().to_uppercase());
            push_new(&mut hints.currencies, pack.currency().to_owned());
            for format in pack.date_formats() {
                push_new(&mut hints.date_formats, readable_format(format.as_str()));
            }
            let words = pack.payment_words();
            for (list, more) in [
                (&mut hints.payment_words.cash, &words.cash),
                (&mut hints.payment_words.change, &words.change),
                (&mut hints.payment_words.debit, &words.debit),
                (&mut hints.payment_words.credit, &words.credit),
            ] {
                for word in more {
                    push_new(list, word.clone());
                }
            }
        }
        hints
    }
}

fn push_new(list: &mut Vec<String>, value: String) {
    if !list.contains(&value) {
        list.push(value);
    }
}

/// `format` (`jiff` strtime) as people write formats, e.g. `%d.%m.%Y %H:%M` as
/// `DD.MM.YYYY hh:mm`.
fn readable_format(format: &str) -> String {
    [
        ("%d", "DD"),
        ("%m", "MM"),
        ("%Y", "YYYY"),
        ("%y", "YY"),
        ("%H", "hh"),
        ("%M", "mm"),
        ("%S", "ss"),
    ]
    .iter()
    .fold(format.to_owned(), |text, (from, to)| text.replace(from, to))
}

/// The receipt's text for the model: the rows' texts, one per line.
pub fn receipt_text(rows: &[Row]) -> String {
    rows.iter().map(Row::text).collect::<Vec<_>>().join("\n")
}

/// What the first turn of a conversation asks ([`country_request`]).
pub const COUNTRY_QUESTION: &str = "Which country is this receipt from? Answer with its ISO \
3166-1 alpha-2 code only (e.g. FR), or XX if you cannot tell.";

/// What the last turn of a conversation asks, after the hints ([`request_after_country`]).
const FIELDS_QUESTION: &str = "Now extract the receipt's data.";

/// The chat request asking the model of `config` to extract the receipt `text` (see
/// [`receipt_text`]), with `hints`; `api_key`, if given, is sent as a bearer token.
pub fn request(
    config: &LlmConfig,
    api_key: Option<&str>,
    text: &str,
    hints: &Hints,
) -> HttpRequest {
    let schema = schema(&hints.categories, config.items);
    let mut system = system_prompt(config, &schema);
    system.push_str(&hints_text(hints));
    let messages = json!([
        {"role": "system", "content": system},
        {"role": "user", "content": cut(config, text)},
    ]);
    chat(config, api_key, messages, Some(schema))
}

/// The first turn of a conversation about the receipt `text`: asks the model of `config` which
/// country the receipt is from ([`COUNTRY_QUESTION`]), so that the second turn
/// ([`request_after_country`]) can give that country's hints. The two turns share their start,
/// which servers caching prompts read only once. Its answer is read by [`country`].
pub fn country_request(
    config: &LlmConfig,
    api_key: Option<&str>,
    text: &str,
    categories: &[String],
) -> HttpRequest {
    let messages = Value::Array(country_messages(config, text, categories));
    chat(config, api_key, messages, None)
}

/// The second turn after [`country_request`], whose reply was `reply`: gives `hints` (those of
/// the country the model named) and asks for the receipt's data, as [`request`] does.
pub fn request_after_country(
    config: &LlmConfig,
    api_key: Option<&str>,
    text: &str,
    reply: &str,
    hints: &Hints,
) -> HttpRequest {
    let mut messages = country_messages(config, text, &hints.categories);
    messages.push(json!({"role": "assistant", "content": reply}));
    let mut question = hints_text(hints).trim_start().to_owned();
    if !question.is_empty() {
        question.push('\n');
    }
    question.push_str(FIELDS_QUESTION);
    messages.push(json!({"role": "user", "content": question}));
    let schema = schema(&hints.categories, config.items);
    chat(config, api_key, Value::Array(messages), Some(schema))
}

fn country_messages(config: &LlmConfig, text: &str, categories: &[String]) -> Vec<Value> {
    let schema = schema(categories, config.items);
    vec![
        json!({"role": "system", "content": system_prompt(config, &schema)}),
        json!({"role": "user", "content": cut(config, text)}),
        json!({"role": "user", "content": COUNTRY_QUESTION}),
    ]
}

/// The message `reply` to a [`country_request`] without any thinking, for
/// [`request_after_country`].
pub fn country_reply(reply: &str) -> String {
    after_thinking(reply).trim().to_owned()
}

/// The country code in the `reply` to a [`country_request`], in lowercase (as locale pack codes
/// are): its first word of two uppercase ASCII letters; `None` if there is none or it is `XX`.
pub fn country(reply: &str) -> Option<String> {
    after_thinking(reply)
        .split(|c: char| !c.is_ascii_alphabetic())
        .find(|word| word.len() == 2 && word.bytes().all(|b| b.is_ascii_uppercase()))
        .map(str::to_ascii_lowercase)
        .filter(|code| code != "xx")
}

/// `text` cut to [`LlmConfig::max_input_chars`].
fn cut<'a>(config: &LlmConfig, text: &'a str) -> &'a str {
    match config.max_input_chars {
        Some(max) => text
            .char_indices()
            .nth(max)
            .map_or(text, |(at, _)| &text[..at]),
        None => text,
    }
}

/// A chat completions request of `messages`, constrained to `schema` as [`LlmConfig::output`]
/// says (not at all without one).
fn chat(
    config: &LlmConfig,
    api_key: Option<&str>,
    messages: Value,
    schema: Option<Value>,
) -> HttpRequest {
    let mut body = Map::new();
    body.insert("model".to_owned(), json!(config.model));
    body.insert("messages".to_owned(), messages);
    body.insert("stream".to_owned(), json!(true));
    body.insert("stream_options".to_owned(), json!({"include_usage": true}));
    if let Some(temperature) = config.temperature {
        body.insert("temperature".to_owned(), json!(temperature));
    }
    if let Some(effort) = &config.reasoning_effort {
        body.insert("reasoning_effort".to_owned(), json!(effort));
    }
    match (config.output, schema) {
        (OutputMode::JsonSchema, Some(schema)) => {
            body.insert(
                "response_format".to_owned(),
                json!({
                    "type": "json_schema",
                    "json_schema": {"name": SCHEMA_NAME, "strict": true, "schema": schema},
                }),
            );
        }
        (OutputMode::JsonObject, Some(_)) => {
            body.insert("response_format".to_owned(), json!({"type": "json_object"}));
        }
        _ => {}
    }
    HttpRequest {
        method: Method::Post,
        url: format!("{}/chat/completions", config.base_url.trim_end_matches('/')),
        headers: api_key
            .map(|key| ("Authorization".to_owned(), format!("Bearer {key}")))
            .into_iter()
            .collect(),
        body: Some(Value::Object(body)),
    }
}

/// The instruction, the items' or summary's line and the schema.
fn system_prompt(config: &LlmConfig, schema: &Value) -> String {
    let mut prompt = config
        .prompt
        .as_deref()
        .unwrap_or(DEFAULT_PROMPT)
        .to_owned();
    prompt.push('\n');
    prompt.push_str(if config.items {
        ITEMS_PROMPT
    } else {
        SUMMARY_PROMPT
    });
    prompt.push_str(&format!(
        "\nAsked for the receipt's data, answer with one JSON object of this JSON schema, nothing \
         else:\n{schema}"
    ));
    prompt
}

/// The lines telling `hints`, each starting with a line break; empty without hints.
fn hints_text(hints: &Hints) -> String {
    let mut text = String::new();
    let list = |values: &[String]| values.join(", ");
    if !hints.countries.is_empty() {
        text.push_str(&format!(
            "\nThe receipt is most likely from {}.",
            list(&hints.countries)
        ));
    }
    if !hints.currencies.is_empty() {
        text.push_str(&format!("\nCurrency: {}.", list(&hints.currencies)));
    }
    if !hints.date_formats.is_empty() {
        text.push_str(&format!(
            "\nDates are usually printed as {}.",
            list(&hints.date_formats)
        ));
    }
    let words = &hints.payment_words;
    for (name, list_of) in [
        ("cash", &words.cash),
        ("the change returned", &words.change),
        ("debit cards", &words.debit),
        ("credit cards", &words.credit),
    ] {
        if !list_of.is_empty() {
            text.push_str(&format!("\nWords for {name}: {}.", list(list_of)));
        }
    }
    if !hints.categories.is_empty() {
        text.push_str(&format!("\nCategories: {}.", list(&hints.categories)));
    }
    text
}

/// The JSON schema of [`LlmAnswer`], with `items` or else a `summary`, the category one of
/// `categories` (or null; always null if there are none).
pub fn schema(categories: &[String], items: bool) -> Value {
    let text = |description: &str| json!({"type": ["string", "null"], "description": description});
    let mut category: Vec<Value> = categories.iter().map(|name| json!(name)).collect();
    category.push(Value::Null);
    let mut properties = json!({
        "merchant": text("the shop's name"),
        "vat_id": text("the shop's VAT identification number"),
        "date": text("YYYY-MM-DD"),
        "time": text("hh:mm"),
        "total": text("the total, as printed"),
        "amount_given": text("the amount handed over, as printed"),
        "change": text("the change returned, as printed"),
        "currency": text("ISO 4217 code"),
        "payment": {"enum": ["cash", "debit_card", "credit_card", "other", null]},
        "card_last4": text("the last four digits of the card"),
        "category": {"enum": category},
    });
    let (name, value) = if items {
        (
            "items",
            json!({
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["name", "amount"],
                    "properties": {
                        "name": {"type": "string"},
                        "amount": text("as printed"),
                    },
                },
            }),
        )
    } else {
        ("summary", text("what was bought, in a few words"))
    };
    if let Some(properties) = properties.as_object_mut() {
        properties.insert(name.to_owned(), value);
    }
    let required: Vec<&String> = properties
        .as_object()
        .into_iter()
        .flat_map(Map::keys)
        .collect();
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": required,
        "properties": properties,
    })
}

/// What the model read on the receipt, as it wrote it: values are not checked.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LlmAnswer {
    #[serde(default)]
    pub merchant: Option<String>,
    #[serde(default)]
    pub vat_id: Option<String>,
    /// Asked for as `YYYY-MM-DD`.
    #[serde(default)]
    pub date: Option<String>,
    /// Asked for as `hh:mm`.
    #[serde(default)]
    pub time: Option<String>,
    #[serde(default)]
    pub total: Option<String>,
    #[serde(default)]
    pub amount_given: Option<String>,
    #[serde(default)]
    pub change: Option<String>,
    #[serde(default)]
    pub currency: Option<String>,
    #[serde(default)]
    pub payment: Option<PaymentAnswer>,
    #[serde(default)]
    pub card_last4: Option<String>,
    /// Only if asked for ([`LlmConfig::items`]).
    #[serde(default)]
    pub items: Vec<ItemAnswer>,
    /// What was bought, in a few words; unless items were asked for.
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub category: Option<String>,
}

/// How the model says the receipt was paid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PaymentAnswer {
    Cash,
    DebitCard,
    CreditCard,
    Other,
}

/// An item the model read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemAnswer {
    pub name: String,
    #[serde(default)]
    pub amount: Option<String>,
}

/// Why no answer could be read from a response.
#[derive(Debug)]
pub enum AnswerError {
    /// The status is not 2xx.
    Status {
        status: u16,
        body: String,
    },
    /// A line of the response is no event of a streamed chat completion.
    NotChatCompletion {
        line: String,
    },
    /// The server reported an error in the stream.
    Server(String),
    /// The server stopped the reply at its token limit, before the answer was complete.
    CutOff,
    NoMessage,
    /// The reply holds no JSON object of the answer's shape.
    Invalid {
        /// The reply as the model wrote it.
        reply: String,
        error: serde_json::Error,
    },
}

impl fmt::Display for AnswerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AnswerError::Status { status, body } => {
                write!(f, "the server answered {status}: {body}")
            }
            AnswerError::NotChatCompletion { line } => {
                write!(f, "the response is no streamed chat completion: {line}")
            }
            AnswerError::Server(error) => write!(f, "the server reported an error: {error}"),
            AnswerError::CutOff => write!(
                f,
                "the server stopped the reply at its token limit (Ollama: raise its context \
                 length, OLLAMA_CONTEXT_LENGTH)"
            ),
            AnswerError::NoMessage => write!(f, "the response has no message"),
            AnswerError::Invalid { reply, error } => {
                write!(f, "the reply is no answer of the schema ({error}): {reply}")
            }
        }
    }
}

impl std::error::Error for AnswerError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            AnswerError::Invalid { error, .. } => Some(error),
            _ => None,
        }
    }
}

/// How many tokens a request took, as the server counted them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Usage {
    /// Of the request: instruction, schema and receipt.
    pub prompt_tokens: u32,
    /// Of the prompt tokens, those the server had cached from an earlier request with the same
    /// start; `None` if it does not say.
    pub cached_tokens: Option<u32>,
    /// Of the answer (with any thinking).
    pub completion_tokens: u32,
}

/// A chat completion's reply, as [`ReplyStream`] read it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reply {
    /// The message (without the thinking, if the server sends that apart).
    pub content: String,
    /// The token counts, if the server sent them.
    pub usage: Option<Usage>,
}

/// How far a [`ReplyStream`] got: the chunks of thinking and of the message read so far (on
/// most servers a chunk is a token).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Progress {
    pub thinking: u32,
    pub message: u32,
}

/// Reads the streamed response to a chat completion request (as all requests here are), one
/// line of its server-sent events at a time; [`ReplyStream::finish`] gives the reply.
#[derive(Debug, Default)]
pub struct ReplyStream {
    reply: Reply,
    progress: Progress,
    finish_reason: Option<String>,
}

impl ReplyStream {
    /// Reads `line`, without its line break. Blank lines and other fields than `data` are
    /// skipped.
    ///
    /// # Errors
    ///
    /// If `line` is no line of server-sent events or its data no chunk of a chat completion,
    /// or the server reports an error in it.
    pub fn read_line(&mut self, line: &str) -> Result<(), AnswerError> {
        let not_chat_completion = || AnswerError::NotChatCompletion {
            line: line.to_owned(),
        };
        let Some(data) = line.strip_prefix("data:") else {
            let field = line.split_once(':').map(|(field, _)| field);
            return match field {
                _ if line.trim().is_empty() => Ok(()),
                Some("" | "event" | "id" | "retry") => Ok(()),
                _ => Err(not_chat_completion()),
            };
        };
        let data = data.trim();
        if data == "[DONE]" {
            return Ok(());
        }
        let chunk: Chunk = serde_json::from_str(data).map_err(|_| not_chat_completion())?;
        if let Some(error) = chunk.error {
            return Err(AnswerError::Server(match error {
                Value::String(message) => message,
                other => other.to_string(),
            }));
        }
        if let Some(choice) = chunk.choices.into_iter().next() {
            if let Some(content) = choice.delta.content.filter(|content| !content.is_empty()) {
                self.reply.content.push_str(&content);
                self.progress.message += 1;
            }
            if choice
                .delta
                .reasoning
                .or(choice.delta.reasoning_content)
                .is_some_and(|reasoning| !reasoning.is_empty())
            {
                self.progress.thinking += 1;
            }
            if choice.finish_reason.is_some() {
                self.finish_reason = choice.finish_reason;
            }
        }
        if let Some(usage) = chunk.usage {
            self.reply.usage = Some(Usage {
                prompt_tokens: usage.prompt_tokens,
                cached_tokens: usage
                    .prompt_tokens_details
                    .and_then(|details| details.cached_tokens),
                completion_tokens: usage.completion_tokens,
            });
        }
        Ok(())
    }

    /// The chunks read so far.
    pub fn progress(&self) -> Progress {
        self.progress
    }

    /// The reply read.
    ///
    /// # Errors
    ///
    /// [`AnswerError::CutOff`] if the server stopped the reply at its token limit,
    /// [`AnswerError::NoMessage`] if there is no message.
    pub fn finish(self) -> Result<Reply, AnswerError> {
        if self.finish_reason.as_deref() == Some("length") {
            return Err(AnswerError::CutOff);
        }
        if self.reply.content.trim().is_empty() {
            return Err(AnswerError::NoMessage);
        }
        Ok(self.reply)
    }
}

#[derive(Deserialize)]
struct Chunk {
    #[serde(default)]
    choices: Vec<ChunkChoice>,
    #[serde(default)]
    usage: Option<RawUsage>,
    #[serde(default)]
    error: Option<Value>,
}

#[derive(Deserialize)]
struct ChunkChoice {
    #[serde(default)]
    delta: Delta,
    #[serde(default)]
    finish_reason: Option<String>,
}

// The thinking is `reasoning` on Ollama, `reasoning_content` on llama.cpp's server and vLLM.
#[derive(Default, Deserialize)]
struct Delta {
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    reasoning: Option<String>,
    #[serde(default)]
    reasoning_content: Option<String>,
}

#[derive(Deserialize)]
struct RawUsage {
    prompt_tokens: u32,
    completion_tokens: u32,
    #[serde(default)]
    prompt_tokens_details: Option<PromptTokensDetails>,
}

#[derive(Deserialize)]
struct PromptTokensDetails {
    #[serde(default)]
    cached_tokens: Option<u32>,
}

/// The answer in the message `reply` to a [`request`]. Unknown fields of the answer are
/// ignored; the JSON object is taken from the reply's text (after any `</think>`, inside any
/// code fence).
///
/// # Errors
///
/// [`AnswerError::Invalid`] if the reply holds no JSON object of the answer's shape.
pub fn answer(reply: &str) -> Result<LlmAnswer, AnswerError> {
    serde_json::from_str(json_object(reply)).map_err(|error| AnswerError::Invalid {
        reply: reply.to_owned(),
        error,
    })
}

/// `reply` after any `</think>`.
fn after_thinking(reply: &str) -> &str {
    reply
        .rsplit_once("</think>")
        .map_or(reply, |(_, after)| after)
}

/// The JSON object in `reply`: from its first `{` to its last `}` after any `</think>`; all of
/// it if there is none.
fn json_object(reply: &str) -> &str {
    let reply = after_thinking(reply);
    match (reply.find('{'), reply.rfind('}')) {
        (Some(start), Some(end)) if start < end => &reply[start..=end],
        _ => reply,
    }
}

#[cfg(test)]
mod tests;
