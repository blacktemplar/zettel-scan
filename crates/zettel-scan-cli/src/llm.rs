//! Asking an LLM to read a receipt: the endpoint's settings from the configuration and the
//! command line, the request sent with `reqwest`.

use std::{
    env,
    time::{Duration, Instant},
};

use anyhow::{Context, bail};
use clap::{Args, ValueEnum};
use zettel_scan_core::{
    http::{HttpRequest, HttpResponse, Method},
    llm::{self, Hints, LlmAnswer, LlmConfig, OutputMode, Usage},
};

/// The environment variable holding the LLM API's key, if it needs one.
const API_KEY_VAR: &str = "ZETTEL_SCAN_LLM_API_KEY";

/// The LLM's settings on the command line; each overrides the configuration's `[llm]`.
#[derive(Args)]
pub(crate) struct LlmArgs {
    /// The model; without it (here or in the configuration) no LLM is asked.
    #[arg(long = "llm-model")]
    model: Option<String>,
    /// The OpenAI-compatible API's base URL; default: the configuration's, else
    /// http://localhost:11434/v1 (Ollama).
    #[arg(long = "llm-url")]
    url: Option<String>,
    /// How the answer's JSON is enforced.
    #[arg(long = "llm-output", value_enum)]
    output: Option<Output>,
    /// Sent as `reasoning_effort` (`none` turns a thinking model's thinking off).
    #[arg(long = "llm-reasoning")]
    reasoning_effort: Option<String>,
    /// Sent as `temperature`.
    #[arg(long = "llm-temperature")]
    temperature: Option<f32>,
    /// Asks for the items (slow) instead of a summary of what was bought.
    #[arg(long = "llm-items")]
    items: bool,
    /// How long to wait for an answer, in seconds.
    #[arg(long = "llm-timeout", default_value_t = 600)]
    timeout: u64,
}

#[derive(Clone, Copy, ValueEnum)]
enum Output {
    /// The server constrains the answer to the schema.
    JsonSchema,
    /// The server constrains the answer to JSON.
    JsonObject,
    /// The JSON is taken from the reply's text.
    Prompt,
}

impl From<Output> for OutputMode {
    fn from(output: Output) -> Self {
        match output {
            Output::JsonSchema => OutputMode::JsonSchema,
            Output::JsonObject => OutputMode::JsonObject,
            Output::Prompt => OutputMode::Prompt,
        }
    }
}

/// What an LLM answered, how long it took, and the tokens it took if the server counted them.
pub(crate) struct Asked {
    pub(crate) answer: LlmAnswer,
    pub(crate) elapsed: Duration,
    pub(crate) usage: Option<Usage>,
}

impl Asked {
    /// The time and tokens, e.g. `12.3 s, 950 + 80 tokens`.
    pub(crate) fn cost(&self) -> String {
        let time = format!("{:.1} s", self.elapsed.as_secs_f32());
        match self.usage {
            Some(usage) => format!(
                "{time}, {} + {} tokens",
                usage.prompt_tokens, usage.completion_tokens
            ),
            None => time,
        }
    }
}

/// An LLM endpoint to ask.
pub(crate) struct Llm {
    pub(crate) config: LlmConfig,
    api_key: Option<String>,
    client: reqwest::blocking::Client,
}

impl LlmArgs {
    /// The LLM of `configured` with the command line's settings over it; `None` if no model is
    /// set in either.
    pub(crate) fn llm(&self, configured: Option<LlmConfig>) -> anyhow::Result<Option<Llm>> {
        let mut config = match (configured, &self.model) {
            (Some(config), _) => config,
            (None, Some(model)) => LlmConfig {
                base_url: "http://localhost:11434/v1".to_owned(),
                model: model.clone(),
                output: OutputMode::default(),
                temperature: None,
                reasoning_effort: None,
                max_input_chars: None,
                prompt: None,
                items: false,
            },
            (None, None) => return Ok(None),
        };
        if let Some(model) = &self.model {
            config.model.clone_from(model);
        }
        if let Some(url) = &self.url {
            config.base_url.clone_from(url);
        }
        if let Some(output) = self.output {
            config.output = output.into();
        }
        if let Some(effort) = &self.reasoning_effort {
            config.reasoning_effort = Some(effort.clone());
        }
        if self.items {
            config.items = true;
        }
        if let Some(temperature) = self.temperature {
            config.temperature = Some(temperature);
        }
        let client = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(self.timeout))
            .build()
            .context("creating the HTTP client")?;
        Ok(Some(Llm {
            config,
            api_key: env::var(API_KEY_VAR).ok().filter(|key| !key.is_empty()),
            client,
        }))
    }
}

impl Llm {
    /// The model's answer for the receipt `text`, how long it took and the tokens it took.
    pub(crate) fn ask(&self, text: &str, hints: &Hints) -> anyhow::Result<Asked> {
        let request = llm::request(&self.config, self.api_key.as_deref(), text, hints);
        let start = Instant::now();
        let response = self.send(&request)?;
        let elapsed = start.elapsed();
        let answer = llm::answer(&response)
            .with_context(|| format!("reading the answer of {}", self.config.model))?;
        Ok(Asked {
            answer,
            elapsed,
            usage: llm::usage(&response),
        })
    }

    fn send(&self, request: &HttpRequest) -> anyhow::Result<HttpResponse> {
        let mut builder = match request.method {
            Method::Get => self.client.get(&request.url),
            Method::Post => self.client.post(&request.url),
        };
        for (name, value) in &request.headers {
            builder = builder.header(name, value);
        }
        if let Some(body) = &request.body {
            builder = builder.json(body);
        }
        let response = builder
            .send()
            .with_context(|| format!("sending a request to {}", request.url))?;
        let status = response.status().as_u16();
        let body = response
            .bytes()
            .with_context(|| format!("reading the response of {}", request.url))?;
        Ok(HttpResponse {
            status,
            body: body.to_vec(),
        })
    }
}

/// The receipt `llm-check` sends.
const CHECK_RECEIPT: &str =
    "BILLA AG\n12.03.2026 10:56\nMilch 1,49\nSUMME EUR 1,49\nBAR 2,00\nRÜCKGELD 0,51";

/// Sends a small receipt to `llm` in each output mode and prints which give an answer, and how
/// long each took.
pub(crate) fn check(mut llm: Llm, hints: &Hints) -> anyhow::Result<()> {
    let mut working = Vec::new();
    for output in [Output::JsonSchema, Output::JsonObject, Output::Prompt] {
        llm.config.output = output.into();
        let name = output
            .to_possible_value()
            .map(|value| value.get_name().to_owned())
            .unwrap_or_default();
        match llm.ask(CHECK_RECEIPT, hints) {
            Ok(asked) => {
                let right = asked.answer.total.as_deref() == Some("1,49");
                println!(
                    "{name:12} answered in {}, total {:?}{}",
                    asked.cost(),
                    asked.answer.total.clone().unwrap_or_default(),
                    if right { "" } else { " (expected \"1,49\")" }
                );
                working.push(name);
            }
            Err(error) => println!("{name:12} failed: {error:#}"),
        }
    }
    match working.first() {
        Some(best) => println!("use --llm-output {best}"),
        None => bail!("no output mode works with {}", llm.config.model),
    }
    Ok(())
}
