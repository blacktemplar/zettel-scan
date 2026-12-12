//! Asking an LLM to read a receipt: the endpoint's settings from the configuration and the
//! command line, the request sent with `reqwest`.

use std::{
    env,
    io::{self, BufRead, BufReader, IsTerminal},
    time::{Duration, Instant},
};

use anyhow::{Context, bail};
use clap::{Args, ValueEnum};
use zettel_scan_core::{
    http::{HttpRequest, Method},
    llm::{self, AnswerError, Hints, LlmAnswer, LlmConfig, OutputMode, Reply, ReplyStream, Usage},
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
    /// Which hints the model gets about the receipt's country.
    #[arg(long = "llm-country", value_enum, default_value_t = Country::Config)]
    country: Country,
    /// Writes the LLM's answer (JSON) to this file, e.g.
    /// `fixtures/private/llm/<name>.<model>.json` for `eval`.
    #[arg(long = "llm-record")]
    pub(crate) record: Option<std::path::PathBuf>,
    /// How long to wait for the answer to start, and then for each piece of it, in seconds.
    #[arg(long = "llm-timeout", default_value_t = 600)]
    timeout: u64,
}

/// Which hints the model gets about the receipt's country (its currency, date formats and
/// payment words).
#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum Country {
    /// None.
    None,
    /// Those of the configured locale packs.
    Config,
    /// Those of the country the model names when asked first, in the same conversation.
    Ask,
    /// Those of the country the model names when asked first, in a request of its own.
    AskSeparately,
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
pub(crate) struct Asked<T> {
    pub(crate) answer: T,
    pub(crate) elapsed: Duration,
    pub(crate) usage: Option<Usage>,
}

impl<T> Asked<T> {
    /// The time and tokens, e.g. `12.3 s, 950 (900 cached) + 80 tokens`.
    pub(crate) fn cost(&self) -> String {
        let time = format!("{:.1} s", self.elapsed.as_secs_f32());
        match self.usage {
            Some(usage) => {
                let cached = usage
                    .cached_tokens
                    .filter(|&cached| cached > 0)
                    .map(|cached| format!(" ({cached} cached)"))
                    .unwrap_or_default();
                format!(
                    "{time}, {}{cached} + {} tokens",
                    usage.prompt_tokens, usage.completion_tokens
                )
            }
            None => time,
        }
    }
}

/// What an LLM read on a receipt: the country it named, if it was asked, and the answer.
pub(crate) struct Reading {
    /// The model's reply and the locale pack's code it named, if any.
    pub(crate) country: Option<Asked<(String, Option<String>)>>,
    pub(crate) fields: Asked<LlmAnswer>,
}

/// An LLM endpoint to ask.
pub(crate) struct Llm {
    pub(crate) config: LlmConfig,
    country: Country,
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
            country: self.country,
            api_key: env::var(API_KEY_VAR).ok().filter(|key| !key.is_empty()),
            client,
        }))
    }
}

impl Llm {
    /// What the model reads on the receipt `text`, given the hints its [`Country`] mode says:
    /// `configured` (the configured locale packs' hints) or the named country's.
    pub(crate) fn read(&self, text: &str, configured: &Hints) -> anyhow::Result<Reading> {
        let key = self.api_key.as_deref();
        let categories = &configured.categories;
        let none = Hints {
            categories: categories.clone(),
            ..Hints::default()
        };
        let request = |hints: &Hints| llm::request(&self.config, key, text, hints);
        match self.country {
            Country::None => Ok(Reading {
                country: None,
                fields: self.ask(&request(&none))?,
            }),
            Country::Config => Ok(Reading {
                country: None,
                fields: self.ask(&request(configured))?,
            }),
            Country::Ask | Country::AskSeparately => {
                let asked = self.call(
                    &llm::country_request(&self.config, key, text, categories),
                    |reply| Ok::<_, AnswerError>(llm::country_reply(&reply.content)),
                )?;
                let code = llm::country(&asked.answer);
                let hints = code
                    .as_deref()
                    .and_then(|code| zettel_scan_locales::builtin_set(&[code]).ok())
                    .map_or(none, |locales| Hints::new(&locales, categories.clone()));
                let fields = if self.country == Country::Ask {
                    self.ask(&llm::request_after_country(
                        &self.config,
                        key,
                        text,
                        &asked.answer,
                        &hints,
                    ))?
                } else {
                    self.ask(&request(&hints))?
                };
                Ok(Reading {
                    country: Some(Asked {
                        answer: (asked.answer, code),
                        elapsed: asked.elapsed,
                        usage: asked.usage,
                    }),
                    fields,
                })
            }
        }
    }

    /// The model's answer to `request`.
    pub(crate) fn ask(&self, request: &HttpRequest) -> anyhow::Result<Asked<LlmAnswer>> {
        self.call(request, |reply| llm::answer(&reply.content))
    }

    /// Sends `request` and reads its reply with `read`.
    fn call<T, E>(
        &self,
        request: &HttpRequest,
        read: impl FnOnce(&Reply) -> Result<T, E>,
    ) -> anyhow::Result<Asked<T>>
    where
        E: std::error::Error + Send + Sync + 'static,
    {
        let start = Instant::now();
        let reply = self
            .send(request)
            .with_context(|| format!("asking {}", self.config.model))?;
        let elapsed = start.elapsed();
        let answer =
            read(&reply).with_context(|| format!("reading the answer of {}", self.config.model))?;
        Ok(Asked {
            answer,
            elapsed,
            usage: reply.usage,
        })
    }

    /// Sends `request` and reads the streamed reply, showing on a terminal how far it got.
    fn send(&self, request: &HttpRequest) -> anyhow::Result<Reply> {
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
        let status = response.status();
        if !status.is_success() {
            let body = response.text().unwrap_or_default();
            return Err(AnswerError::Status {
                status: status.as_u16(),
                body,
            }
            .into());
        }
        let show = io::stderr().is_terminal();
        let mut stream = ReplyStream::default();
        for line in BufReader::new(response).lines() {
            let line = line.with_context(|| format!("reading the response of {}", request.url))?;
            stream.read_line(&line)?;
            if show {
                let progress = stream.progress();
                eprint!(
                    "\r{}: {} thinking, {} answer tokens",
                    self.config.model, progress.thinking, progress.message
                );
            }
        }
        if show {
            eprintln!();
        }
        Ok(stream.finish()?)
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
        let request = llm::request(&llm.config, llm.api_key.as_deref(), CHECK_RECEIPT, hints);
        match llm.ask(&request) {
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
