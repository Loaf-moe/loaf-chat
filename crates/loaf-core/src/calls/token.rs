//! The token a call backend's token service gives for an `OpenID` one
//! (MSC4195's `/sfu/get`).

use core::time::Duration;

use matrix_sdk::reqwest::header::CONTENT_TYPE;
use matrix_sdk::reqwest::{Client, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::time::{Instant, sleep, timeout};

use super::CallError;
use super::backends::Backend;
use crate::retry::next_retry;

/// How long a token service that gives no answer is tried, from the first
/// request on: about as long as `LiveKit` tries to reconnect.
const TRY_LIMIT: Duration = Duration::from_secs(60);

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

/// Why a token service gave no token.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum TokenError {
    /// It answered with an error, or with something that is no token.
    #[error("{text} ({code})")]
    Refused {
        /// The Matrix `errcode`, or the HTTP status.
        code: String,
        /// The service's own text, or the status's reason.
        text: String,
    },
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

impl TokenError {
    /// The error in an answer with `status` and `body`: the body's Matrix
    /// error. A body that holds none is a refusal named by the status, but
    /// for a 5xx: that is a proxy speaking for a service it can't reach.
    fn from_answer(status: StatusCode, body: &str) -> Self {
        if let Ok(ErrorAnswer { errcode, error }) = serde_json::from_str(body) {
            return Self::Refused {
                code: errcode,
                text: error,
            };
        }
        if status.is_server_error() {
            tracing::warn!(%status, "the token service couldn't be reached behind its proxy");
            return Self::Unreachable;
        }
        Self::Refused {
            code: status.as_str().to_owned(),
            text: status.canonical_reason().unwrap_or_default().to_owned(),
        }
    }
}

impl CallError {
    /// The token service at the host `service` gave no token, for the
    /// reason `error`.
    pub(crate) fn from_token(error: TokenError, service: String) -> Self {
        match error {
            TokenError::Refused { code, text } => Self::TokenRefused { service, code, text },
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
/// As [`TokenError::from_answer`] reads an answer that is an error;
/// [`TokenError::Refused`] for a success that holds no token;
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
        .post(backend.token_url())
        .header(CONTENT_TYPE, "application/json")
        .body(body.to_string())
        .send()
        .await
        .map_err(|error| {
            tracing::warn!(%error, "the token service didn't answer");
            TokenError::Unreachable
        })?;
    let status = response.status();
    let answer = response.text().await.map_err(|error| {
        tracing::warn!(%error, "the token service's answer broke off");
        TokenError::Unreachable
    })?;
    if !status.is_success() {
        return Err(TokenError::from_answer(status, &answer));
    }
    // serde's own message can quote the answer, which holds the token.
    serde_json::from_str(&answer).map_err(|_quoting| TokenError::Refused {
        code: status.as_str().to_owned(),
        text: "the answer holds no call token".to_owned(),
    })
}

/// Asks as [`request_token`] does, and again after each wait of
/// [`next_retry`] while the service can't be reached. Gives up as soon as
/// the next try would come more than [`TRY_LIMIT`] after the first, or when
/// a try is still waiting for its answer by then.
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
    let answer = async {
        let start = Instant::now();
        let mut wait = None;
        loop {
            let token = request_token(http, backend, room, openid, device).await;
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

    use matrix_sdk::reqwest::dns::{Name, Resolve, Resolving};

    use super::*;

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
            let openid = OpenIdToken {
                access_token: "openid-token".to_owned(),
                token_type: "Bearer".to_owned(),
                matrix_server_name: "example.org".to_owned(),
                expires_in: 3_600,
            };
            request_token_until_reached(&http, &backend, "!v:x", &openid, "DEVICE1").await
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

    #[test]
    fn a_proxys_server_error_is_no_answer() {
        for status in [502, 503, 504] {
            let status = StatusCode::from_u16(status).unwrap();
            assert_eq!(TokenError::from_answer(status, "<html>"), TokenError::Unreachable);
        }
    }

    #[test]
    fn a_server_error_in_matrixs_form_is_a_refusal() {
        let refused = TokenError::from_answer(
            StatusCode::INTERNAL_SERVER_ERROR,
            r#"{"errcode":"M_UNKNOWN","error":"no SFU"}"#,
        );
        let expected = TokenError::Refused {
            code: "M_UNKNOWN".to_owned(),
            text: "no SFU".to_owned(),
        };
        assert_eq!(refused, expected);
    }

    #[test]
    fn a_refusal_keeps_the_services_code_and_text() {
        let refused = TokenError::from_answer(
            StatusCode::FORBIDDEN,
            r#"{"errcode":"M_FORBIDDEN","error":"not in room"}"#,
        );
        let expected = TokenError::Refused {
            code: "M_FORBIDDEN".to_owned(),
            text: "not in room".to_owned(),
        };
        assert_eq!(refused, expected);
    }

    #[test]
    fn a_refusal_that_is_no_matrix_error_is_its_status() {
        let refused = TokenError::from_answer(StatusCode::NOT_FOUND, "<html>");
        let expected = TokenError::Refused {
            code: "404".to_owned(),
            text: "Not Found".to_owned(),
        };
        assert_eq!(refused, expected);
    }
}
