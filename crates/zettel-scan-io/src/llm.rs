//! Asking an LLM: the core's requests sent with `reqwest`, the streamed replies read.

use std::{
    env,
    io::{BufRead, BufReader},
    time::{Duration, Instant},
};

use zettel_scan_core::{
    http::HttpRequest,
    llm::{
        self, AnswerError, ChoiceAnswer, ChoiceInput, LlmAnswer, LlmConfig, Progress, Reply,
        ReplyStream, Usage,
    },
};

use crate::Error;

/// The environment variable holding the LLM API's key, if it needs one.
pub const API_KEY_VAR: &str = "ZETTEL_SCAN_LLM_API_KEY";

/// What an LLM answered, how long it took, and the tokens it took if the server counted them.
#[derive(Debug)]
pub struct Asked<T> {
    pub answer: T,
    pub elapsed: Duration,
    pub usage: Option<Usage>,
}

impl<T> Asked<T> {
    /// The time and tokens, e.g. `12.3 s, 950 (900 cached) + 80 tokens`.
    pub fn cost(&self) -> String {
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

/// Told how far a reply got: `Some` after each streamed piece, `None` once it is complete.
pub type OnProgress = Box<dyn Fn(Option<Progress>) + Send + Sync>;

/// An LLM endpoint to ask.
pub struct Llm {
    pub config: LlmConfig,
    api_key: Option<String>,
    client: reqwest::blocking::Client,
    on_progress: Option<OnProgress>,
}

impl Llm {
    /// The endpoint of `config`, with the API key of [`API_KEY_VAR`] if set; waits `timeout`
    /// for a reply to start, and then for each piece of it.
    ///
    /// # Errors
    ///
    /// If the HTTP client cannot be built.
    pub fn new(config: LlmConfig, timeout: Duration) -> Result<Self, Error> {
        let client = reqwest::blocking::Client::builder()
            .timeout(timeout)
            .build()
            .map_err(|source| Error::Http {
                context: "creating the HTTP client".to_owned(),
                source,
            })?;
        Ok(Llm {
            config,
            api_key: env::var(API_KEY_VAR).ok().filter(|key| !key.is_empty()),
            client,
            on_progress: None,
        })
    }

    /// This endpoint, telling `on_progress` how far each reply got.
    #[must_use]
    pub fn on_progress(mut self, on_progress: OnProgress) -> Self {
        self.on_progress = Some(on_progress);
        self
    }

    /// The API key sent, if any.
    pub fn api_key(&self) -> Option<&str> {
        self.api_key.as_deref()
    }

    /// What the model reads on the receipt `text`, with its photo if `image_url` is given
    /// ([`photo::data_url`](crate::photo::data_url)), choosing among `categories` if any.
    ///
    /// # Errors
    ///
    /// If the request fails or the reply is no answer.
    pub fn read(
        &self,
        text: &str,
        image_url: Option<&str>,
        categories: &[String],
    ) -> Result<Asked<LlmAnswer>, Error> {
        self.ask(&llm::request_with_image(
            &self.config,
            self.api_key(),
            text,
            image_url,
            categories,
        ))
    }

    /// The model's choice of merchant and category (the second request, PLAN.md Phase 8).
    ///
    /// # Errors
    ///
    /// If the request fails or the reply is no answer.
    pub fn choose(&self, input: &ChoiceInput) -> Result<Asked<ChoiceAnswer>, Error> {
        let request = llm::choice_request(&self.config, self.api_key(), input);
        self.call(&request, |reply| llm::choice_answer(&reply.content))
    }

    /// The model's answer to `request`, a request to read a receipt.
    ///
    /// # Errors
    ///
    /// If the request fails or the reply is no answer.
    pub fn ask(&self, request: &HttpRequest) -> Result<Asked<LlmAnswer>, Error> {
        self.call(request, |reply| llm::answer(&reply.content))
    }

    /// Sends `request` and reads its reply with `read`.
    fn call<T>(
        &self,
        request: &HttpRequest,
        read: impl FnOnce(&Reply) -> Result<T, AnswerError>,
    ) -> Result<Asked<T>, Error> {
        let start = Instant::now();
        let reply = self.send(request)?;
        let elapsed = start.elapsed();
        let answer = read(&reply).map_err(|source| self.error(source))?;
        Ok(Asked {
            answer,
            elapsed,
            usage: reply.usage,
        })
    }

    fn error(&self, source: AnswerError) -> Error {
        Error::Llm {
            model: self.config.model.clone(),
            source,
        }
    }

    /// Sends `request` and reads the streamed reply.
    fn send(&self, request: &HttpRequest) -> Result<Reply, Error> {
        let http_error = |what: &str| {
            let context = format!("{what} {}", request.url);
            move |source| Error::Http { context, source }
        };
        let response = crate::http::build(&self.client, request, |_| None)?
            .send()
            .map_err(http_error("sending a request to"))?;
        let status = response.status();
        if !status.is_success() {
            let body = response.text().unwrap_or_default();
            return Err(self.error(AnswerError::Status {
                status: status.as_u16(),
                body,
            }));
        }
        let mut stream = ReplyStream::default();
        for line in BufReader::new(response).lines() {
            let line = line.map_err(|source| Error::Io {
                context: format!("reading the response of {}", request.url),
                source,
            })?;
            stream
                .read_line(&line)
                .map_err(|source| self.error(source))?;
            if let Some(on_progress) = &self.on_progress {
                on_progress(Some(stream.progress()));
            }
        }
        if let Some(on_progress) = &self.on_progress {
            on_progress(None);
        }
        stream.finish().map_err(|source| self.error(source))
    }
}
