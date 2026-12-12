//! Asking an LLM to read a receipt: the endpoint's settings from the configuration and the
//! command line, the request sent with `reqwest`.

use std::{
    env,
    io::{self, BufRead, BufReader, IsTerminal},
    time::{Duration, Instant},
};

use anyhow::{Context, bail};
use base64::prelude::{BASE64_STANDARD, Engine as _};
use clap::{Args, ValueEnum};
use image::{
    RgbImage,
    codecs::jpeg::JpegEncoder,
    imageops::{self, FilterType},
};
use zettel_scan_core::{
    http::{HttpRequest, Method},
    llm::{self, AnswerError, LlmAnswer, LlmConfig, OutputMode, Reply, ReplyStream, Usage},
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
    /// Sent as `reasoning_effort` (`none`, the default without a configuration, turns a thinking
    /// model's thinking off).
    #[arg(long = "llm-reasoning")]
    reasoning_effort: Option<String>,
    /// Sent as `temperature`; default: the model's (Qwen repeats itself endlessly at 0).
    #[arg(long = "llm-temperature")]
    temperature: Option<f32>,
    /// Asks for the items (slow) instead of a summary of what was bought.
    #[arg(long = "llm-items")]
    items: bool,
    /// Writes the LLM's answer (JSON) to this file, e.g.
    /// `fixtures/private/llm/<name>.<model>.json` for `eval`.
    #[arg(long = "llm-record")]
    pub(crate) record: Option<std::path::PathBuf>,
    /// The receipt's photo is sent too (`scan` only: cut to the paper, upright, JPEG), scaled
    /// down to at most this many megapixels; 0: no photo. Default: the configuration's, else 1.
    /// The model must read images.
    #[arg(long = "llm-image", value_name = "MEGAPIXELS")]
    pub(crate) image_megapixels: Option<f32>,
    /// How long to wait for the answer to start, and then for each piece of it, in seconds.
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
            // Without a configuration: without thinking (docs/decisions.md).
            (None, Some(model)) => LlmConfig {
                base_url: "http://localhost:11434/v1".to_owned(),
                model: model.clone(),
                output: OutputMode::default(),
                temperature: None,
                reasoning_effort: Some("none".to_owned()),
                max_input_chars: None,
                prompt: None,
                items: false,
                image_megapixels: llm::DEFAULT_IMAGE_MEGAPIXELS,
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
        if let Some(megapixels) = self.image_megapixels {
            config.image_megapixels = megapixels;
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
    /// What the model reads on the receipt `text`, with its photo if `image_url` is given
    /// ([`image_url`]).
    pub(crate) fn read(
        &self,
        text: &str,
        image_url: Option<&str>,
    ) -> anyhow::Result<Asked<LlmAnswer>> {
        self.ask(&llm::request_with_image(
            &self.config,
            self.api_key.as_deref(),
            text,
            image_url,
            &[],
        ))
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

/// The JPEG quality of a photo sent to the model.
const JPEG_QUALITY: u8 = 85;

/// `image` scaled down to at most `megapixels` (never up) as a JPEG `data:` URL.
pub(crate) fn image_url(image: &RgbImage, megapixels: f32) -> anyhow::Result<String> {
    let (width, height) = image.dimensions();
    let pixels = f64::from(width) * f64::from(height);
    let scale = (f64::from(megapixels) * 1e6 / pixels).sqrt().min(1.0);
    // Rounded down, at least a pixel: the result is in 1..=width (height).
    let side = |length: u32| ((f64::from(length) * scale) as u32).max(1);
    let scaled = imageops::resize(image, side(width), side(height), FilterType::Triangle);
    let mut jpeg = Vec::new();
    JpegEncoder::new_with_quality(&mut jpeg, JPEG_QUALITY)
        .encode_image(&scaled)
        .context("encoding the photo as JPEG")?;
    Ok(format!(
        "data:image/jpeg;base64,{}",
        BASE64_STANDARD.encode(jpeg)
    ))
}

/// The receipt `llm-check` sends.
const CHECK_RECEIPT: &str =
    "BILLA AG\n12.03.2026 10:56\nMilch 1,49\nSUMME EUR 1,49\nBAR 2,00\nRÜCKGELD 0,51";

/// Sends a small receipt to `llm` in each output mode and prints which give an answer, and how
/// long each took.
pub(crate) fn check(mut llm: Llm) -> anyhow::Result<()> {
    let mut working = Vec::new();
    for output in [Output::JsonSchema, Output::JsonObject, Output::Prompt] {
        llm.config.output = output.into();
        let name = output
            .to_possible_value()
            .map(|value| value.get_name().to_owned())
            .unwrap_or_default();
        let request = llm::request(&llm.config, llm.api_key.as_deref(), CHECK_RECEIPT, &[]);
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
