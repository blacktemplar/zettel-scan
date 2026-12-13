//! Telling the user of a receipt booked, waiting for review or failed.

use serde_json::json;
use zettel_scan_core::{
    config::NotifyConfig,
    flow::{IoOp, IoResult},
    http::{Body, HttpRequest, Method},
};
use zettel_scan_io::flows::Io;

/// What the user is told.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notification {
    pub title: String,
    pub message: String,
    /// Where the receipt is shown, if the server knows its address.
    pub link: Option<String>,
}

/// A way of telling the user.
pub trait Notifier: Send + Sync {
    /// Sends `notification`.
    ///
    /// # Errors
    ///
    /// Why it could not be sent.
    fn notify(&self, notification: &Notification) -> Result<(), String>;
}

/// The environment variable holding the ntfy access token, if the topic needs one.
pub const NTFY_TOKEN_VAR: &str = "ZETTEL_SCAN_NTFY_TOKEN";

/// The notifier `config` names; `token` is its secret, if it needs one.
pub fn notifier(config: &NotifyConfig, token: Option<String>, io: Io) -> Box<dyn Notifier> {
    match config {
        NotifyConfig::Ntfy { url, topic } => Box::new(Ntfy {
            url: url.clone(),
            topic: topic.clone(),
            token,
            io,
        }),
    }
}

/// An ntfy server's topic.
struct Ntfy {
    url: String,
    topic: String,
    token: Option<String>,
    io: Io,
}

impl Ntfy {
    /// The request publishing `notification`: a JSON message to the server's root URL (with its
    /// slash), which takes any text in title and message (headers would need encoding).
    fn request(&self, notification: &Notification) -> HttpRequest {
        let mut message = json!({
            "topic": self.topic,
            "title": notification.title,
            "message": notification.message,
        });
        if let Some(link) = &notification.link {
            message["click"] = json!(link);
        }
        let mut headers = Vec::new();
        if let Some(token) = &self.token {
            headers.push(("Authorization".to_owned(), format!("Bearer {token}")));
        }
        HttpRequest {
            method: Method::Post,
            url: format!("{}/", self.url.trim_end_matches('/')),
            headers,
            body: Body::Json(message),
        }
    }
}

impl Notifier for Ntfy {
    fn notify(&self, notification: &Notification) -> Result<(), String> {
        match self.io.perform(IoOp::Http(self.request(notification))) {
            IoResult::Http(response) if (200..300).contains(&response.status) => Ok(()),
            IoResult::Http(response) => Err(format!(
                "ntfy answered {}: {}",
                response.status,
                String::from_utf8_lossy(&response.body)
            )),
            IoResult::Failed(error) => Err(error),
            other => Err(format!("unexpected result {other:?}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ntfy(token: Option<&str>) -> Ntfy {
        Ntfy {
            url: "https://ntfy.example.org".to_owned(),
            topic: "receipts".to_owned(),
            token: token.map(str::to_owned),
            io: Io::new().unwrap(),
        }
    }

    fn notification() -> Notification {
        Notification {
            title: "Booked: Bäckerei, 3.20 EUR".to_owned(),
            message: "Groceries".to_owned(),
            link: None,
        }
    }

    #[test]
    fn publishes_json_to_the_servers_root() {
        let request = ntfy(None).request(&notification());

        assert_eq!(request.method, Method::Post);
        assert_eq!(request.url, "https://ntfy.example.org/");
        assert_eq!(request.headers, []);
        assert_eq!(
            request.body,
            Body::Json(json!({
                "topic": "receipts",
                "title": "Booked: Bäckerei, 3.20 EUR",
                "message": "Groceries",
            }))
        );
    }

    #[test]
    fn links_the_receipt_and_sends_the_token() {
        let notification = Notification {
            link: Some("https://receipts.example.org/receipts/1".to_owned()),
            ..notification()
        };

        let request = ntfy(Some("tk_secret")).request(&notification);

        assert_eq!(
            request.headers,
            [("Authorization".to_owned(), "Bearer tk_secret".to_owned())]
        );
        let Body::Json(body) = request.body else {
            panic!("not JSON: {:?}", request.body);
        };
        assert_eq!(body["click"], "https://receipts.example.org/receipts/1");
    }
}
