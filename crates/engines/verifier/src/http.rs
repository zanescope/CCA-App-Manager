//! Shared HTTP primitives. Each caller decides which statuses, media types
//! and response sizes its own protocol accepts.
use super::{ApiProtocol, VerifierError};
use http_transport::TransportError;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue, InvalidHeaderValue, AUTHORIZATION};

impl From<TransportError> for VerifierError {
    fn from(error: TransportError) -> Self {
        match error {
            TransportError::Http(e) => Self::Http(e.without_url()),
            TransportError::Policy(message) => Self::InvalidUrl(message.into()),
            TransportError::Dns => Self::Dns,
        }
    }
}

/// The Claude clients use Bearer tokens even though their wire format is
/// Anthropic Messages. This choice is native-only and never comes from IPC.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuthMode {
    ProtocolDefault,
    ClaudeBearer,
}

pub(super) fn auth_headers(
    protocol: ApiProtocol,
    key: &str,
    auth: AuthMode,
) -> Result<HeaderMap, InvalidHeaderValue> {
    let mut headers = HeaderMap::new();
    if protocol == ApiProtocol::Anthropic {
        headers.insert("anthropic-version", HeaderValue::from_static("2023-06-01"));
    }
    let name = match (protocol, auth) {
        (ApiProtocol::OpenAi, _) | (ApiProtocol::Anthropic, AuthMode::ClaudeBearer) => {
            AUTHORIZATION
        }
        (ApiProtocol::Anthropic, AuthMode::ProtocolDefault) => HeaderName::from_static("x-api-key"),
        (ApiProtocol::Gemini, _) => HeaderName::from_static("x-goog-api-key"),
    };
    let mut credential = if name == AUTHORIZATION {
        let bearer = privacy_redact::SecretString::new(format!("Bearer {key}"));
        HeaderValue::from_str(bearer.expose_secret())
    } else {
        HeaderValue::from_str(key)
    }?;
    credential.set_sensitive(true);
    headers.insert(name, credential);
    Ok(headers)
}

pub(super) fn is_json(value: &HeaderValue) -> bool {
    let Ok(raw) = value.to_str() else {
        return false;
    };
    let mime = raw
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    mime == "application/json" || (mime.starts_with("application/") && mime.ends_with("+json"))
}

pub(super) enum BodyError {
    DeclaredTooLarge(u64),
    StreamTooLarge,
    Read(reqwest::Error),
}

pub(super) async fn read_body(
    mut response: reqwest::Response,
    limit: usize,
) -> Result<Vec<u8>, BodyError> {
    let declared = response.content_length().unwrap_or_default();
    if declared > limit as u64 {
        return Err(BodyError::DeclaredTooLarge(declared));
    }
    let mut bytes = Vec::with_capacity(declared as usize);
    while let Some(chunk) = response.chunk().await.map_err(BodyError::Read)? {
        if chunk.len() > limit - bytes.len() {
            return Err(BodyError::StreamTooLarge);
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_protocol_credentials_are_sensitive() {
        use AuthMode::{ClaudeBearer, ProtocolDefault};
        for (protocol, auth, name) in [
            (ApiProtocol::OpenAi, ProtocolDefault, "authorization"),
            (ApiProtocol::Anthropic, ProtocolDefault, "x-api-key"),
            (ApiProtocol::Anthropic, ClaudeBearer, "authorization"),
            (ApiProtocol::Gemini, ProtocolDefault, "x-goog-api-key"),
        ] {
            let headers = auth_headers(protocol, "fixture-token", auth).unwrap();
            assert!(headers[name].is_sensitive());
            assert!(!format!("{headers:?}").contains("fixture-token"));
            assert!(auth_headers(protocol, "invalid\nvalue", auth).is_err());
        }
    }
}
