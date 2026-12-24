//! The token a call backend's token service gives for an `OpenID` one
//! (MSC4195's `/sfu/get`).

use matrix_sdk::reqwest::header::CONTENT_TYPE;
use matrix_sdk::reqwest::{Client, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::CallError;
use super::backends::Backend;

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
    /// It gave no answer.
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
    /// The refusal in an answer with `status` and `body`: the body's Matrix
    /// error, or the status when it holds none.
    fn from_answer(status: StatusCode, body: &str) -> Self {
        serde_json::from_str(body).map_or_else(
            |_| Self::Refused {
                code: status.as_str().to_owned(),
                text: status.canonical_reason().unwrap_or_default().to_owned(),
            },
            |ErrorAnswer { errcode, error }| Self::Refused {
                code: errcode,
                text: error,
            },
        )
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
/// [`TokenError::Refused`] when the service answers with anything but a
/// token; [`TokenError::Unreachable`] when it gives no answer.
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

#[cfg(test)]
mod unit_tests {
    use super::*;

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
        let refused = TokenError::from_answer(StatusCode::BAD_GATEWAY, "<html>");
        let expected = TokenError::Refused {
            code: "502".to_owned(),
            text: "Bad Gateway".to_owned(),
        };
        assert_eq!(refused, expected);
    }
}
