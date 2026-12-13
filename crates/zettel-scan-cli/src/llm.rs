//! The LLM's settings from the configuration and the command line, and checking an endpoint.

use std::{
    io::{self, IsTerminal},
    time::Duration,
};

use anyhow::bail;
use clap::{Args, ValueEnum};
use zettel_scan_core::llm::{self, LlmConfig, OutputMode};
use zettel_scan_io::llm::Llm;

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
    /// Sent as `reasoning_effort`; default the configuration's, else `none` (a thinking model's
    /// thinking off); empty: not sent.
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
    /// You accept that receipt text (shops, purchases, card digits) is sent to an endpoint not
    /// on a private network: `hosted` of the configuration.
    #[arg(long = "llm-hosted")]
    hosted: bool,
    /// You accept that the photo is sent to such an endpoint too: `hosted_photo`.
    #[arg(long = "llm-hosted-photo")]
    hosted_photo: bool,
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
                reasoning_effort: llm::DEFAULT_REASONING_EFFORT.to_owned(),
                max_input_chars: None,
                prompt: None,
                items: false,
                image_megapixels: llm::DEFAULT_IMAGE_MEGAPIXELS,
                hosted: false,
                hosted_photo: false,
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
            config.reasoning_effort.clone_from(effort);
        }
        if let Some(megapixels) = self.image_megapixels {
            config.image_megapixels = megapixels;
        }
        if self.items {
            config.items = true;
        }
        if self.hosted {
            config.hosted = true;
        }
        if self.hosted_photo {
            config.hosted_photo = true;
        }
        if let Some(temperature) = self.temperature {
            config.temperature = Some(temperature);
        }
        let model = config.model.clone();
        let mut llm = Llm::new(config, Duration::from_secs(self.timeout))?;
        if io::stderr().is_terminal() {
            llm = llm.on_progress(Box::new(move |progress| match progress {
                Some(progress) => eprint!(
                    "\r{model}: {} thinking, {} answer tokens",
                    progress.thinking, progress.message
                ),
                None => eprintln!(),
            }));
        }
        Ok(Some(llm))
    }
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
        let request = llm::request(&llm.config, llm.api_key(), CHECK_RECEIPT, &[]);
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
