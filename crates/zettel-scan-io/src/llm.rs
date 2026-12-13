//! Asking an LLM: the core's requests sent with `reqwest`, the streamed replies read.

use std::{
    env,
    io::{BufRead, BufReader},
    net::{IpAddr, ToSocketAddrs},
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

/// The host of the URL `url`, IPv6 addresses without brackets.
fn host(url: &str) -> Result<String, Error> {
    let error = |reason: String| Error::LlmUrl {
        url: url.to_owned(),
        reason,
    };
    let parsed = reqwest::Url::parse(url).map_err(|e| error(e.to_string()))?;
    let host = parsed
        .host_str()
        .ok_or_else(|| error("no host".to_owned()))?;
    Ok(host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_owned())
}

/// Whether the endpoint at `base_url` is on a private network: its host is
/// ([`is_private_host`](zettel_scan_core::llm::is_private_host)), or its name resolves to
/// private addresses only.
///
/// # Errors
///
/// If `base_url` has no host, or its name does not resolve.
pub fn private_endpoint(base_url: &str) -> Result<bool, Error> {
    let host = host(base_url)?;
    if llm::is_private_host(&host) {
        return Ok(true);
    }
    if host.parse::<IpAddr>().is_ok() {
        return Ok(false);
    }
    // The port does not matter to resolving.
    let addresses: Vec<_> = (host.as_str(), 443)
        .to_socket_addrs()
        .map_err(|source| Error::Io {
            context: format!(
                "resolving the LLM endpoint's host {host}, to tell whether it is on a private \
                 network (`hosted = true` in [llm] skips that)"
            ),
            source,
        })?
        .collect();
    Ok(!addresses.is_empty()
        && addresses
            .iter()
            .all(|address| llm::is_private_ip(address.ip())))
}

/// An LLM endpoint to ask.
pub struct Llm {
    pub config: LlmConfig,
    /// Whether the photo may be sent: the endpoint is on a private network, or the user allowed
    /// it ([`LlmConfig::hosted_photo`]).
    photo: bool,
    api_key: Option<String>,
    client: reqwest::blocking::Client,
    on_progress: Option<OnProgress>,
}

impl Llm {
    /// The endpoint of `config`, with the API key of [`API_KEY_VAR`] if set; waits `timeout`
    /// for a reply to start, and then for each piece of it. An endpoint not on a private network
    /// ([`private_endpoint`]) needs [`LlmConfig::hosted`], and gets the photo only with
    /// [`LlmConfig::hosted_photo`].
    ///
    /// # Errors
    ///
    /// If the base URL has no host, the endpoint is not on a private network and not
    /// [`hosted`](LlmConfig::hosted) (or its name does not resolve), or the HTTP client cannot
    /// be built.
    pub fn new(config: LlmConfig, timeout: Duration) -> Result<Self, Error> {
        let private = match private_endpoint(&config.base_url) {
            Ok(private) => private,
            // whatever it is, the user accepted it
            Err(Error::Io { .. }) if config.hosted => false,
            Err(error) => return Err(error),
        };
        if !private && !config.hosted {
            return Err(Error::Hosted {
                host: host(&config.base_url)?,
            });
        }
        let client = reqwest::blocking::Client::builder()
            .timeout(timeout)
            .build()
            .map_err(|source| Error::Http {
                context: "creating the HTTP client".to_owned(),
                source,
            })?;
        Ok(Llm {
            photo: private || config.hosted_photo,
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

    /// The most megapixels of the photo to send: [`LlmConfig::image_megapixels`], 0 if no
    /// photo may be sent to the endpoint.
    pub fn image_megapixels(&self) -> f32 {
        if self.photo {
            self.config.image_megapixels
        } else {
            0.0
        }
    }

    /// The API key sent, if any.
    pub fn api_key(&self) -> Option<&str> {
        self.api_key.as_deref()
    }

    /// What the model reads on the receipt `text`, with its photo if `image_url` is given
    /// ([`photo::data_url`](crate::photo::data_url)) and the endpoint may get it
    /// ([`Llm::image_megapixels`]), choosing among `categories` if any.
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
            image_url.filter(|_| self.photo),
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A configuration of the endpoint at `base_url`, sending a photo of 1 megapixel.
    fn config(base_url: &str) -> LlmConfig {
        serde_json::from_value(serde_json::json!({
            "base_url": base_url,
            "model": "model",
            "image_megapixels": 1.0,
        }))
        .unwrap()
    }

    fn llm(config: LlmConfig) -> Result<Llm, Error> {
        Llm::new(config, Duration::from_secs(1))
    }

    #[test]
    fn sends_the_photo_to_an_endpoint_on_a_private_network() {
        for url in [
            "http://localhost:11434/v1",
            "http://[::1]:8080/v1",
            "http://ollama:11434/v1",
        ] {
            let llm = llm(config(url)).unwrap();

            assert_eq!(llm.image_megapixels(), 1.0, "{url}");
        }
    }

    #[test]
    fn refuses_a_hosted_endpoint_unless_accepted() {
        let result = llm(config("https://8.8.8.8/v1"));

        assert!(
            matches!(&result, Err(Error::Hosted { host }) if host == "8.8.8.8"),
            "{:?}",
            result.err()
        );
    }

    #[test]
    fn sends_a_hosted_endpoint_the_photo_only_if_accepted_too() {
        let hosted = LlmConfig {
            hosted: true,
            ..config("https://8.8.8.8/v1")
        };
        assert_eq!(llm(hosted.clone()).unwrap().image_megapixels(), 0.0);

        let with_photo = LlmConfig {
            hosted_photo: true,
            ..hosted
        };
        assert_eq!(llm(with_photo).unwrap().image_megapixels(), 1.0);
    }

    #[test]
    fn refuses_a_name_that_does_not_resolve_unless_hosted() {
        let unknown = config("https://name.invalid/v1");
        assert!(matches!(llm(unknown.clone()), Err(Error::Io { .. })));

        let hosted = LlmConfig {
            hosted: true,
            ..unknown
        };
        assert_eq!(llm(hosted).unwrap().image_megapixels(), 0.0);
    }

    #[test]
    fn refuses_a_base_url_without_host() {
        assert!(matches!(
            llm(config("not a url")),
            Err(Error::LlmUrl { .. })
        ));
    }
}
