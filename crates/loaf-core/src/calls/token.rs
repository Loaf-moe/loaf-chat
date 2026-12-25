//! The token a call backend's token service gives for an `OpenID` one
//! (MSC4195's `/sfu/get`).

use core::time::Duration;

use matrix_sdk::reqwest::header::CONTENT_TYPE;
use matrix_sdk::reqwest::{Client, Response, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::time::{Instant, sleep, timeout};

use super::CallError;
use super::backends::Backend;
use crate::retry::next_retry;

/// How long a token service that gives no answer is tried, from the first
/// request on: about as long as `LiveKit` tries to reconnect.
const TRY_LIMIT: Duration = Duration::from_secs(60);

/// The most characters of a token service's plain text that are kept as its
/// error: a sentence or two.
const LONGEST_TEXT: usize = 200;

/// A homeserver's proof of who the account is, as the token service takes
/// it.
#[derive(Serialize)]
pub(crate) struct OpenIdToken {
    /// What the token service shows the homeserver to learn the user id.
    pub access_token: String,
    /// `Bearer`.
    pub token_type: String,
    /// The homeserver that gave the token.
    pub matrix_server_name: String,
    /// How long the token lasts, in seconds.
    pub expires_in: u64,
}

/// What connects to a backend's `LiveKit` server.
#[derive(Deserialize)]
pub(crate) struct CallToken {
    /// The `LiveKit` server's URL.
    pub url: String,
    /// The token `LiveKit` lets this device in with.
    pub jwt: String,
}

/// What a token service answered a request with.
struct ServiceAnswer {
    /// The HTTP status.
    status: StatusCode,
    /// The `Content-Type`; empty when it came with none that reads.
    content_type: String,
    /// The body, which may hold the token.
    body: String,
}

impl ServiceAnswer {
    /// Reads `response` to its end.
    ///
    /// # Errors
    ///
    /// [`TokenError::Unreachable`] when it breaks off.
    async fn read(response: Response) -> Result<Self, TokenError> {
        let status = response.status();
        let content_type = response.headers().get(CONTENT_TYPE);
        let content_type = content_type.and_then(|kind| kind.to_str().ok()).unwrap_or_default();
        let content_type = content_type.to_owned();
        let body = response.text().await.map_err(|error| {
            tracing::warn!(%error, "the token service's answer broke off");
            TokenError::Unreachable
        })?;
        Ok(Self {
            status,
            content_type,
            body,
        })
    }

    /// The first [`LONGEST_TEXT`] characters of a plain text body; `None`
    /// for a body of another type, such as a proxy's HTML, or a blank one.
    fn plain_text(&self) -> Option<String> {
        if !self.content_type.starts_with("text/plain") {
            return None;
        }
        let text: String = self.body.trim().chars().take(LONGEST_TEXT).collect();
        (!text.is_empty()).then_some(text)
    }
}

impl TryFrom<ServiceAnswer> for CallToken {
    type Error = TokenError;

    /// The token in `answer`, or the error it is.
    fn try_from(answer: ServiceAnswer) -> Result<Self, TokenError> {
        if !answer.status.is_success() {
            return Err(TokenError::from(answer));
        }
        // serde's own message can quote the answer, which holds the token.
        serde_json::from_str(&answer.body).map_err(|_quoting| TokenError::Unreadable)
    }
}

/// Why a token service gave no token.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum TokenError {
    /// It answered with an error.
    #[error("{text} ({code})")]
    Refused {
        /// The Matrix `errcode`, or the HTTP status.
        code: String,
        /// The service's own text, or the status's reason.
        text: String,
    },
    /// It took the request, and its answer holds no token.
    #[error("the answer holds no call token")]
    Unreadable,
    /// It gave no answer, or a proxy answered for it with a 5xx.
    #[error("no answer")]
    Unreachable,
}

/// The body of a token service's error.
#[derive(Deserialize)]
struct ErrorAnswer {
    /// The Matrix `errcode`.
    errcode: String,
    /// The service's own text.
    #[serde(default)]
    error: String,
}

impl From<ServiceAnswer> for TokenError {
    /// The error `answer` is: the body's Matrix error. A body that holds
    /// none is a refusal named by the status, with the body's plain text or
    /// the status's reason; but for a 5xx, which is a proxy speaking for a
    /// service it can't reach.
    fn from(answer: ServiceAnswer) -> Self {
        let status = answer.status;
        if let Ok(ErrorAnswer { errcode, error }) = serde_json::from_str(&answer.body) {
            return Self::Refused {
                code: errcode,
                text: error,
            };
        }
        if status.is_server_error() {
            tracing::warn!(%status, "the token service couldn't be reached behind its proxy");
            return Self::Unreachable;
        }
        let text = answer.plain_text();
        Self::Refused {
            code: status.as_str().to_owned(),
            text: text.unwrap_or_else(|| status.canonical_reason().unwrap_or_default().to_owned()),
        }
    }
}

impl CallError {
    /// The token service at the host `service` gave no token, for the
    /// reason `error`.
    pub(crate) fn from_token(error: TokenError, service: String) -> Self {
        match error {
            TokenError::Refused { code, text } => Self::TokenRefused { service, code, text },
            TokenError::Unreadable => Self::TokenUnreadable { service },
            TokenError::Unreachable => Self::TokenServiceUnreachable { service },
        }
    }
}

/// Asks `backend`'s token service, in one request, for the token that lets
/// `device` into the call of `room`, proving who the account is with
/// `openid`.
///
/// # Errors
///
/// [`TokenError::Refused`] for an answer that is an error;
/// [`TokenError::Unreadable`] for a success that holds no token;
/// [`TokenError::Unreachable`] when the service gives no answer.
pub(crate) async fn request_token(
    http: &Client,
    backend: &Backend,
    room: &str,
    openid: &OpenIdToken,
    device: &str,
) -> Result<CallToken, TokenError> {
    let body = json!({ "room": room, "openid_token": openid, "device_id": device });
    let response = http
        .post(backend.token_url().clone())
        .header(CONTENT_TYPE, "application/json")
        .body(body.to_string())
        .send()
        .await
        .map_err(|error| {
            tracing::warn!(%error, "the token service didn't answer");
            TokenError::Unreachable
        })?;
    ServiceAnswer::read(response).await?.try_into()
}

/// Asks as [`request_token`] does, and again while the service can't be
/// reached, as [`ask_until_reached`] says.
///
/// # Errors
///
/// [`TokenError::Refused`] at the first refusal;
/// [`TokenError::Unreachable`] when no answer came in time.
pub(crate) async fn request_token_until_reached(
    http: &Client,
    backend: &Backend,
    room: &str,
    openid: &OpenIdToken,
    device: &str,
) -> Result<CallToken, TokenError> {
    ask_until_reached(|| request_token(http, backend, room, openid, device)).await
}

/// What `ask` resolves with, called again after each wait of [`next_retry`]
/// while the service can't be reached. Gives up as soon as the next try
/// would come more than [`TRY_LIMIT`] after the first, or when a try is
/// still waiting for its answer by then.
///
/// # Errors
///
/// What `ask` fails with; [`TokenError::Unreachable`] when no answer came
/// in time.
async fn ask_until_reached<T, F>(mut ask: impl FnMut() -> F) -> Result<T, TokenError>
where
    F: Future<Output = Result<T, TokenError>>,
{
    let answer = async {
        let start = Instant::now();
        let mut wait = None;
        loop {
            let token = ask().await;
            if !matches!(token, Err(TokenError::Unreachable)) {
                return token;
            }
            let next = next_retry(wait);
            if start.elapsed().saturating_add(next) > TRY_LIMIT {
                return token;
            }
            sleep(next).await;
            wait = Some(next);
        }
    };
    timeout(TRY_LIMIT, answer).await.unwrap_or(Err(TokenError::Unreachable))
}

#[cfg(test)]
mod unit_tests {
    use alloc::sync::Arc;
    use core::future::{pending, ready};
    use core::pin::pin;
    use std::io;
    use std::sync::Mutex;

    use futures_util::future::join;
    use matrix_sdk::reqwest::dns::{Name, Resolve, Resolving};
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::net::TcpListener;

    use super::*;

    /// The homeserver's proof of who the account is.
    fn openid() -> OpenIdToken {
        OpenIdToken {
            access_token: "openid-token".to_owned(),
            token_type: "Bearer".to_owned(),
            matrix_server_name: "example.org".to_owned(),
            expires_in: 3_600,
        }
    }

    /// A network that leads nowhere: it records when each host is looked
    /// up, and finds none.
    struct NoRoute {
        /// When the network was made.
        start: Instant,
        /// How long after `start` each lookup came, in seconds.
        lookups: Mutex<Vec<u64>>,
        /// Whether a lookup is left without an answer.
        hangs: bool,
    }

    impl NoRoute {
        /// A network nothing was looked up on yet.
        fn new(hangs: bool) -> Arc<Self> {
            Arc::new(Self {
                start: Instant::now(),
                lookups: Mutex::default(),
                hangs,
            })
        }

        /// Asks a token service on this network for a token until it is
        /// reached.
        async fn request_token(self: Arc<Self>) -> Result<CallToken, TokenError> {
            let http = Client::builder().no_proxy().dns_resolver(self).build().unwrap();
            let backend = Backend::try_from("http://livekit.example.org").unwrap();
            request_token_until_reached(&http, &backend, "!v:x", &openid(), "DEVICE1").await
        }
    }

    impl Resolve for NoRoute {
        fn resolve(&self, _name: Name) -> Resolving {
            self.lookups.lock().unwrap().push(self.start.elapsed().as_secs());
            if self.hangs {
                return Box::pin(pending());
            }
            Box::pin(ready(Err(io::Error::from(io::ErrorKind::HostUnreachable).into())))
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_dark_token_service_is_given_up_on_after_the_last_try_that_fits_a_minute() {
        let network = NoRoute::new(false);
        let mut token = pin!(Arc::clone(&network).request_token());

        let early = timeout(Duration::from_millis(30_900), &mut token).await;
        assert!(early.is_err(), "gave up before the last try");
        let late = timeout(Duration::from_millis(200), &mut token).await;
        assert_eq!(late.unwrap().err(), Some(TokenError::Unreachable));
        assert_eq!(*network.lookups.lock().unwrap(), [0, 1, 3, 7, 15, 31]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_token_service_that_never_answers_is_given_up_on_after_a_minute() {
        let network = NoRoute::new(true);
        let mut token = pin!(Arc::clone(&network).request_token());

        let early = timeout(Duration::from_secs(59), &mut token).await;
        assert!(early.is_err(), "gave up within 59 s");
        let late = timeout(Duration::from_secs(2), &mut token).await;
        assert_eq!(late.unwrap().err(), Some(TokenError::Unreachable));
    }

    #[tokio::test(start_paused = true)]
    async fn a_token_service_that_comes_back_is_asked_no_more() {
        let start = Instant::now();
        let mut tries = 0_u32;
        let answer = ask_until_reached(|| {
            tries += 1;
            let is_back = tries == 3;
            ready(if is_back {
                Ok("jwt")
            } else {
                Err(TokenError::Unreachable)
            })
        });

        assert_eq!(answer.await, Ok("jwt"));
        assert_eq!(tries, 3);
        assert_eq!(start.elapsed(), Duration::from_secs(3));
    }

    /// The answer with `status`, `content_type` and `body`.
    fn answer(status: StatusCode, content_type: &str, body: &str) -> ServiceAnswer {
        ServiceAnswer {
            status,
            content_type: content_type.to_owned(),
            body: body.to_owned(),
        }
    }

    /// The refusal `code` and `text`.
    fn refused(code: &str, text: &str) -> TokenError {
        TokenError::Refused {
            code: code.to_owned(),
            text: text.to_owned(),
        }
    }

    #[test]
    fn a_proxys_server_error_is_no_answer() {
        for status in [502, 503, 504] {
            let status = StatusCode::from_u16(status).unwrap();
            let error = TokenError::from(answer(status, "text/html", "<html>"));
            assert_eq!(error, TokenError::Unreachable);
        }
    }

    #[test]
    fn a_success_with_no_token_is_unreadable_and_quotes_nothing() {
        let body = r#"{"url":"wss://sfu.example","token":"secret"}"#;
        let error = CallToken::try_from(answer(StatusCode::OK, "application/json", body)).err();
        assert_eq!(error, Some(TokenError::Unreadable));
        assert!(!error.unwrap().to_string().contains("secret"));
    }

    #[tokio::test]
    async fn an_answer_that_breaks_off_is_no_answer() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let service = format!("http://{}", listener.local_addr().unwrap());
        let serve = async {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = [0; 1024];
            assert!(stream.read(&mut request).await.unwrap() > 0);
            let head = "HTTP/1.1 200 OK\r\nContent-Length: 1000\r\n\r\n";
            stream.write_all(format!("{head}{{\"url\":").as_bytes()).await.unwrap();
            stream.shutdown().await.unwrap();
        };
        let http = Client::builder().no_proxy().build().unwrap();
        let backend = Backend::try_from(service.as_str()).unwrap();
        let openid = openid();
        let (token, ()) = join(request_token(&http, &backend, "!v:x", &openid, "DEVICE1"), serve).await;
        assert_eq!(token.err(), Some(TokenError::Unreachable));
    }

    #[test]
    fn a_matrix_error_keeps_the_services_code_and_text() {
        for (status, code, text) in [
            (StatusCode::INTERNAL_SERVER_ERROR, "M_UNKNOWN", "no SFU"),
            (StatusCode::FORBIDDEN, "M_FORBIDDEN", "not in room"),
        ] {
            let body = json!({ "errcode": code, "error": text }).to_string();
            let error = TokenError::from(answer(status, "application/json", &body));
            assert_eq!(error, refused(code, text));
        }
    }

    #[test]
    fn a_refusal_that_is_no_matrix_error_keeps_its_plain_text() {
        let long = "x".repeat(5_000);
        for (content_type, body, text) in [
            ("text/plain; charset=utf-8", "room is full\n", "room is full"),
            ("text/plain", &long, &"x".repeat(LONGEST_TEXT)),
            ("text/plain", " \n", "Not Found"),
            ("text/html", "<html>", "Not Found"),
            ("", "room is full", "Not Found"),
        ] {
            let error = TokenError::from(answer(StatusCode::NOT_FOUND, content_type, body));
            assert_eq!(error, refused("404", text));
        }
    }
}
