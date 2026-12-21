//! Typed REST client for the CoMind server (used by the CLI and hooks).

use std::time::Duration;

use comind_core::ErrorBody;
use reqwest::{Method, StatusCode};
use serde::Serialize;
use serde::de::DeserializeOwned;

#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error("cannot reach the CoMind server: {0}")]
    Network(String),
    #[error("{message} ({code}, HTTP {status})")]
    Http {
        status: u16,
        code: String,
        message: String,
    },
    #[error("unexpected response from server: {0}")]
    Decode(String),
}

impl ApiError {
    pub fn is_network(&self) -> bool {
        matches!(self, ApiError::Network(_))
    }
}

#[derive(Clone)]
pub struct Api {
    base: String,
    token: Option<String>,
    http: reqwest::Client,
}

impl Api {
    pub fn new(base: &str, token: Option<String>, timeout: Duration) -> Api {
        let http = reqwest::Client::builder()
            .timeout(timeout)
            .connect_timeout(timeout.min(Duration::from_secs(5)))
            .user_agent(concat!("comind/", env!("CARGO_PKG_VERSION")))
            .build()
            .expect("http client");
        Api {
            base: base.trim_end_matches('/').to_string(),
            token,
            http,
        }
    }

    async fn send<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: Option<&(dyn erased::Json + Sync)>,
        extra: &[(&str, &str)],
    ) -> Result<T, ApiError> {
        let mut req = self.http.request(method, format!("{}{}", self.base, path));
        if let Some(t) = &self.token {
            req = req.bearer_auth(t);
        }
        for (k, v) in extra {
            req = req.header(*k, *v);
        }
        if let Some(b) = body {
            req = req
                .header("content-type", "application/json")
                .body(b.to_json());
        }
        let res = req
            .send()
            .await
            .map_err(|e| ApiError::Network(e.without_url().to_string()))?;
        let status = res.status();
        let bytes = res
            .bytes()
            .await
            .map_err(|e| ApiError::Network(e.to_string()))?;
        if !status.is_success() {
            return Err(http_error(status, &bytes));
        }
        if status == StatusCode::NO_CONTENT || bytes.is_empty() {
            return serde_json::from_slice(b"null").map_err(|e| ApiError::Decode(e.to_string()));
        }
        serde_json::from_slice(&bytes).map_err(|e| ApiError::Decode(e.to_string()))
    }

    pub async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T, ApiError> {
        self.send(Method::GET, path, None, &[]).await
    }

    pub async fn post<B: Serialize + Sync, T: DeserializeOwned>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<T, ApiError> {
        self.send(Method::POST, path, Some(body), &[]).await
    }

    pub async fn post_with<B: Serialize + Sync, T: DeserializeOwned>(
        &self,
        path: &str,
        body: &B,
        headers: &[(&str, &str)],
    ) -> Result<T, ApiError> {
        self.send(Method::POST, path, Some(body), headers).await
    }

    pub async fn delete(&self, path: &str) -> Result<(), ApiError> {
        let _: Option<serde_json::Value> = self.send(Method::DELETE, path, None, &[]).await?;
        Ok(())
    }

    /// Opens a long-lived GET (Server-Sent Events). No overall timeout; a read timeout
    /// longer than the server's 15 s keep-alive detects a dead connection.
    pub async fn open_stream(&self, path: &str) -> Result<reqwest::Response, ApiError> {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .read_timeout(Duration::from_secs(45))
            .user_agent(concat!("comind/", env!("CARGO_PKG_VERSION")))
            .build()
            .expect("http client");
        let mut req = http
            .get(format!("{}{}", self.base, path))
            .header("accept", "text/event-stream");
        if let Some(t) = &self.token {
            req = req.bearer_auth(t);
        }
        let res = req
            .send()
            .await
            .map_err(|e| ApiError::Network(e.without_url().to_string()))?;
        let status = res.status();
        if !status.is_success() {
            let bytes = res.bytes().await.unwrap_or_default();
            return Err(http_error(status, &bytes));
        }
        Ok(res)
    }

    pub async fn healthy(&self) -> bool {
        self.get::<comind_core::HealthResponse>("/health")
            .await
            .is_ok_and(|h| h.status == "ok")
    }
}

fn http_error(status: StatusCode, bytes: &[u8]) -> ApiError {
    let (code, message) = match serde_json::from_slice::<ErrorBody>(bytes) {
        Ok(b) => (b.error.code, b.error.message),
        Err(_) => (
            status.canonical_reason().unwrap_or("error").to_lowercase(),
            String::from_utf8_lossy(bytes).chars().take(200).collect(),
        ),
    };
    ApiError::Http {
        status: status.as_u16(),
        code,
        message,
    }
}

/// Percent-encodes a query parameter value.
pub fn q(value: &str) -> String {
    let mut out = String::new();
    for b in value.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

mod erased {
    /// Object-safe JSON serialisation so `send` can take any body.
    pub trait Json {
        fn to_json(&self) -> Vec<u8>;
    }

    impl<T: serde::Serialize> Json for T {
        fn to_json(&self) -> Vec<u8> {
            serde_json::to_vec(self).unwrap_or_default()
        }
    }
}
