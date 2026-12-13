//! Extraction by an LLM: the chat request for a receipt's OCR text, and the answer read from the
//! response. Any server speaking the OpenAI chat completions API works (PLAN.md §4.5).

use std::{fmt, net::IpAddr};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::{
    http::{Body, HttpRequest, Method},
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
    /// Sent as `reasoning_effort`; default [`DEFAULT_REASONING_EFFORT`]. Empty: not sent, the
    /// server's default.
    #[serde(default = "default_reasoning_effort")]
    pub reasoning_effort: String,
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
    /// The receipt's photo (cut to the paper, upright) is sent with its text, scaled down to at
    /// most this many megapixels; 0: no photo. Default [`DEFAULT_IMAGE_MEGAPIXELS`]. The model
    /// must read images.
    #[serde(default = "default_image_megapixels")]
    pub image_megapixels: f32,
    /// The user accepts that receipt text (shops, purchases, card digits) is sent to an endpoint
    /// not on a private network ([`is_private_host`]); without it, such an endpoint is refused.
    #[serde(default)]
    pub hosted: bool,
    /// The user accepts that the photo is sent to such an endpoint too (a photo can show more
    /// than the receipt); without it, a hosted endpoint gets the text only.
    #[serde(default)]
    pub hosted_photo: bool,
}

/// The default of [`LlmConfig::reasoning_effort`]: a thinking model's thinking off, as it takes
/// minutes on a CPU.
pub const DEFAULT_REASONING_EFFORT: &str = "none";

fn default_reasoning_effort() -> String {
    DEFAULT_REASONING_EFFORT.to_owned()
}

/// The default of [`LlmConfig::image_megapixels`]: enough to read a receipt's print.
pub const DEFAULT_IMAGE_MEGAPIXELS: f32 = 1.0;

fn default_image_megapixels() -> f32 {
    DEFAULT_IMAGE_MEGAPIXELS
}

/// Whether `host` (a URL's host: a name, an IPv4 address or an IPv6 address without its
/// brackets) is on a private network by its text alone: a loopback, private (RFC 1918, IPv6
/// unique local), link-local or Tailscale (100.64.0.0/10) address; `localhost`, a name without
/// a dot, or a name under `.local`, `.localhost`, `.internal`, `.lan`, `.home.arpa` or `.ts.net`.
/// A name it does not know may still resolve to a private address.
pub fn is_private_host(host: &str) -> bool {
    if let Ok(ip) = host.parse::<IpAddr>() {
        return is_private_ip(ip);
    }
    let name = host.trim_end_matches('.').to_ascii_lowercase();
    !name.is_empty()
        && (!name.contains('.') || PRIVATE_SUFFIXES.iter().any(|suffix| name.ends_with(suffix)))
}

/// The suffixes of names on private networks.
const PRIVATE_SUFFIXES: [&str; 6] = [
    ".local",
    ".localhost",
    ".internal",
    ".lan",
    ".home.arpa",
    ".ts.net",
];

/// Whether `ip` is a loopback, private, link-local or Tailscale address.
pub fn is_private_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, ..] = ip.octets();
            // Tailscale's addresses: the shared address space (RFC 6598)
            let tailscale = a == 100 && (64..128).contains(&b);
            ip.is_loopback() || ip.is_private() || ip.is_link_local() || tailscale
        }
        IpAddr::V6(ip) => match ip.to_ipv4_mapped() {
            Some(ip) => is_private_ip(IpAddr::V4(ip)),
            None => ip.is_loopback() || ip.is_unique_local() || ip.is_unicast_link_local(),
        },
    }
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

/// The receipt's text for the model: the rows' texts, one per line.
pub fn receipt_text(rows: &[Row]) -> String {
    rows.iter().map(Row::text).collect::<Vec<_>>().join("\n")
}

/// The chat request asking the model of `config` to extract the receipt `text` (see
/// [`receipt_text`]), suggesting one of the user's `categories`; `api_key`, if given, is sent as
/// a bearer token.
pub fn request(
    config: &LlmConfig,
    api_key: Option<&str>,
    text: &str,
    categories: &[String],
) -> HttpRequest {
    request_with_image(config, api_key, text, None, categories)
}

/// As [`request`], with the receipt's photo too, if `image_url` is given: a URL the server can
/// read, such as a `data:image/jpeg;base64,..` URL. The model needs to read images (vision).
pub fn request_with_image(
    config: &LlmConfig,
    api_key: Option<&str>,
    text: &str,
    image_url: Option<&str>,
    categories: &[String],
) -> HttpRequest {
    let schema = schema(categories, config.items);
    let mut system = system_prompt(config, &schema);
    if !categories.is_empty() {
        system.push_str(&format!("\nCategories: {}.", categories.join(", ")));
    }
    let receipt = match image_url {
        Some(url) => json!([
            {"type": "image_url", "image_url": {"url": url}},
            {"type": "text", "text": cut(config, text)},
        ]),
        None => json!(cut(config, text)),
    };
    let messages = json!([
        {"role": "system", "content": system},
        {"role": "user", "content": receipt},
    ]);
    chat(config, api_key, messages, Some(schema))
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
    if !config.reasoning_effort.is_empty() {
        body.insert(
            "reasoning_effort".to_owned(),
            json!(config.reasoning_effort),
        );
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
        body: Body::Json(Value::Object(body)),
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

/// What the model is told in the second request, choosing the merchant among the ledger's and
/// the category (PLAN.md Phase 8).
pub const CHOICE_PROMPT: &str = "\
You match a shopping receipt to the user's bookkeeping. Given are what the receipt shows, the \
user's merchants it may be from (candidates; for each, how the user categorized earlier \
purchases there) and the user's categories.
- merchant: the candidate that is the receipt's shop; null if none is. The receipt may name \
the shop differently from the user: by its company, a franchisee, a branch or with OCR errors. \
Of candidates the receipt fits equally well, the one the user bought from more often is likelier.
- category: of this purchase, one of the categories: usually the merchant's most common one, \
unless what was bought clearly belongs to another.";

/// The name of the second request's schema.
const CHOICE_SCHEMA_NAME: &str = "choice";

/// What the second request shows the model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChoiceInput {
    /// What the receipt shows: the merchant read, its top rows, what was bought, the total.
    pub receipt: String,
    /// Each candidate's name and how the user categorized its bookings (text).
    pub candidates: Vec<(String, String)>,
    pub categories: Vec<String>,
}

/// The second request: which of `input`'s candidates the receipt's merchant is, and the
/// purchase's category. The answer's merchant is one of the candidates' names (or null), its
/// category one of the categories (or null; any text if there are none).
pub fn choice_request(
    config: &LlmConfig,
    api_key: Option<&str>,
    input: &ChoiceInput,
) -> HttpRequest {
    let mut merchants: Vec<Value> = input
        .candidates
        .iter()
        .map(|(name, _)| json!(name))
        .collect();
    merchants.push(Value::Null);
    let category = if input.categories.is_empty() {
        json!({"type": ["string", "null"]})
    } else {
        let mut categories: Vec<Value> = input.categories.iter().map(|name| json!(name)).collect();
        categories.push(Value::Null);
        json!({"enum": categories})
    };
    let schema = json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["merchant", "category"],
        "properties": {"merchant": {"enum": merchants}, "category": category},
    });
    let system = format!(
        "{CHOICE_PROMPT}\nAnswer with one JSON object of this JSON schema, nothing else:\n{schema}"
    );
    let candidates: Vec<String> = input
        .candidates
        .iter()
        .map(|(name, shares)| format!("- {name}: {shares}"))
        .collect();
    let user = format!(
        "Receipt:\n{}\n\nCandidates:\n{}\n\nCategories: {}",
        input.receipt,
        candidates.join("\n"),
        input.categories.join(", ")
    );
    let messages = json!([
        {"role": "system", "content": system},
        {"role": "user", "content": user},
    ]);
    let mut request = chat(config, api_key, messages, Some(schema));
    if let (OutputMode::JsonSchema, Body::Json(body)) = (config.output, &mut request.body)
        && let Some(format) = body.pointer_mut("/response_format/json_schema/name")
    {
        *format = json!(CHOICE_SCHEMA_NAME);
    }
    request
}

/// The answer to a [`choice_request`], as the model wrote it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChoiceAnswer {
    #[serde(default)]
    pub merchant: Option<String>,
    #[serde(default)]
    pub category: Option<String>,
}

/// The answer in the message `reply` to a [`choice_request`], read as [`answer`] reads one.
///
/// # Errors
///
/// [`AnswerError::Invalid`] if the reply holds no JSON object of the answer's shape.
pub fn choice_answer(reply: &str) -> Result<ChoiceAnswer, AnswerError> {
    serde_json::from_str(json_object(reply)).map_err(|error| AnswerError::Invalid {
        reply: reply.to_owned(),
        error,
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

/// Of a cut-off reply, so many characters are shown.
const SHOWN_CUT_OFF_CHARS: usize = 500;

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
    CutOff {
        /// The message so far (empty if the model was still thinking).
        reply: String,
    },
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
            AnswerError::CutOff { reply } if reply.trim().is_empty() => write!(
                f,
                "the server stopped the reply at its token limit while the model was thinking \
                 (Ollama: raise its context length, OLLAMA_CONTEXT_LENGTH)"
            ),
            AnswerError::CutOff { reply } => {
                let start: String = reply.chars().take(SHOWN_CUT_OFF_CHARS).collect();
                write!(
                    f,
                    "the server stopped the reply at its token limit; it starts: {start}"
                )
            }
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
            return Err(AnswerError::CutOff {
                reply: self.reply.content,
            });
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
