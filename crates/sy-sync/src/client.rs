// SPDX-FileCopyrightText: 2026 The Stintory Contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! HTTP client for the server's device and sync API (`/api/v1`).

use std::sync::Once;
use std::time::Duration;

use reqwest::{RequestBuilder, StatusCode};
use serde::de::DeserializeOwned;
use sy_model::api::{AppInfo, ReferenceLap, UpdateNeeded};
use sy_model::remote::{
    BlobHashes, CurrentDevice, ForeignLap, ForeignLapCheck, ForeignLapCheckResult, MissingBlobs,
    NewDevice, SharedSessionDownload, SyncChanges, SyncPush, SyncPushResult, TokenRequest,
};
use sy_model::{BlobHash, SessionId};

/// Errors talking to the server.
#[derive(Debug, thiserror::Error)]
pub enum SyncError {
    /// The server address is not usable
    #[error("invalid server address {0:?} (expected https://… or http://…)")]
    BadUrl(String),
    /// Network problem (offline, DNS, TLS, timeout)
    #[error("cannot reach the server: {0}")]
    Network(String),
    /// The device token was revoked (or the account disabled)
    #[error("this device was disconnected from the server")]
    Revoked,
    /// Any other answer than success
    #[error("{message}")]
    Server {
        /// HTTP status
        status: u16,
        /// Machine-readable reason, if any
        code: Option<String>,
        /// Message from the server
        message: String,
    },
    /// The device login failed or was cancelled
    #[error("{0}")]
    Login(String),
    /// Local store error
    #[error(transparent)]
    Store(#[from] sy_store::StoreError),
    /// The server has another sync version than the app
    #[error("{}", crate::version::mismatch_message(app, server, *update))]
    VersionMismatch {
        /// This app's release version
        app: String,
        /// The server's release version
        server: String,
        /// Which side to update
        update: UpdateNeeded,
    },
}

impl SyncError {
    fn network(e: reqwest::Error) -> Self {
        let mut msg = e.to_string();
        let mut source = std::error::Error::source(&e);
        while let Some(s) = source {
            msg = format!("{msg}: {s}");
            source = s.source();
        }
        Self::Network(msg)
    }
}

/// Uses `aws-lc-rs` for TLS: it offers post-quantum key exchange first (with
/// the classic ones for servers without it), and needs only a C compiler to
/// build. Certificates are checked against the operating
/// system's trust store.
fn install_crypto_provider() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    });
}

/// Normalizes a server address: `https://host[:port][/path]`, no trailing
/// slash.
pub fn normalize_server_url(url: &str) -> Result<String, SyncError> {
    let url = url.trim().trim_end_matches('/');
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .ok_or_else(|| SyncError::BadUrl(url.to_owned()))?;
    if rest.is_empty() || rest.contains(char::is_whitespace) || rest.contains(['?', '#']) {
        return Err(SyncError::BadUrl(url.to_owned()));
    }
    Ok(url.to_owned())
}

/// A connection to a Stintory server.
#[derive(Debug, Clone)]
pub struct Client {
    http: reqwest::Client,
    server: String,
    token: Option<String>,
}

impl Client {
    /// A client for `server_url` (not logged in yet).
    pub fn new(server_url: &str) -> Result<Self, SyncError> {
        install_crypto_provider();
        let http = reqwest::Client::builder()
            .user_agent(concat!("Stintory/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(300))
            .build()
            .map_err(SyncError::network)?;
        Ok(Self {
            http,
            server: normalize_server_url(server_url)?,
            token: None,
        })
    }

    /// The same client, authenticated with a device token.
    pub fn with_token(mut self, token: impl Into<String>) -> Self {
        self.token = Some(token.into());
        self
    }

    /// The server's base address.
    pub fn server_url(&self) -> &str {
        &self.server
    }

    fn url(&self, path: &str) -> String {
        format!("{}/api/v1{path}", self.server)
    }

    fn auth(&self, req: RequestBuilder) -> RequestBuilder {
        match &self.token {
            Some(t) => req.bearer_auth(t),
            None => req,
        }
    }

    async fn send(&self, req: RequestBuilder) -> Result<reqwest::Response, SyncError> {
        let res = self.auth(req).send().await.map_err(SyncError::network)?;
        if res.status().is_success() {
            return Ok(res);
        }
        let status = res.status();
        #[derive(serde::Deserialize)]
        struct Body {
            error: Option<String>,
            code: Option<String>,
        }
        let body: Option<Body> = res.json().await.ok();
        let code = body.as_ref().and_then(|b| b.code.clone());
        if status == StatusCode::UNAUTHORIZED && self.token.is_some() {
            return Err(SyncError::Revoked);
        }
        Err(SyncError::Server {
            status: status.as_u16(),
            message: body
                .and_then(|b| b.error)
                .unwrap_or_else(|| format!("the server answered {status}")),
            code,
        })
    }

    async fn json<T: DeserializeOwned>(&self, req: RequestBuilder) -> Result<T, SyncError> {
        self.send(req)
            .await?
            .json()
            .await
            .map_err(SyncError::network)
    }

    /// The server's name and versions (no token needed).
    pub async fn server_info(&self) -> Result<AppInfo, SyncError> {
        self.json(self.http.get(self.url("/info"))).await
    }

    /// The server's release version, if its sync version is the same as this
    /// client's ([`SyncError::VersionMismatch`] otherwise).
    pub async fn check_server_version(&self) -> Result<String, SyncError> {
        let info = self.server_info().await?;
        crate::version::check_version(&info)?;
        Ok(info.version)
    }

    /// The device and user of the token.
    pub async fn current_device(&self) -> Result<CurrentDevice, SyncError> {
        self.json(self.http.get(self.url("/devices/current"))).await
    }

    /// Exchanges a device login code for a token (no token needed).
    pub async fn exchange_code(&self, code: &str, verifier: &str) -> Result<NewDevice, SyncError> {
        self.json(
            self.http
                .post(self.url("/device-login/token"))
                .json(&TokenRequest {
                    code: code.to_owned(),
                    code_verifier: verifier.to_owned(),
                }),
        )
        .await
    }

    /// Revokes this device's token on the server.
    pub async fn disconnect(&self) -> Result<(), SyncError> {
        self.send(self.http.delete(self.url("/devices/current")))
            .await
            .map(|_| ())
    }

    /// Which of the given telemetry files the server lacks.
    pub async fn missing_blobs(&self, hashes: Vec<String>) -> Result<Vec<String>, SyncError> {
        let r: MissingBlobs = self
            .json(
                self.http
                    .post(self.url("/sync/blobs/missing"))
                    .json(&BlobHashes { hashes }),
            )
            .await?;
        Ok(r.missing)
    }

    /// Uploads a telemetry file.
    pub async fn put_blob(&self, hash: &BlobHash, bytes: Vec<u8>) -> Result<(), SyncError> {
        self.send(
            self.http
                .put(self.url(&format!("/sync/blobs/{hash}")))
                .header("content-type", "application/vnd.apache.parquet")
                .body(bytes),
        )
        .await
        .map(|_| ())
    }

    /// Downloads a telemetry file.
    pub async fn get_blob(&self, hash: &BlobHash) -> Result<Vec<u8>, SyncError> {
        let res = self
            .send(self.http.get(self.url(&format!("/sync/blobs/{hash}"))))
            .await?;
        Ok(res.bytes().await.map_err(SyncError::network)?.to_vec())
    }

    /// Writes sessions/laps/deletions.
    pub async fn push(&self, push: &SyncPush) -> Result<SyncPushResult, SyncError> {
        self.json(self.http.post(self.url("/sync/push")).json(push))
            .await
    }

    /// A session someone shared, with the laps the user may see.
    pub async fn shared_session(
        &self,
        owner: uuid::Uuid,
        id: SessionId,
    ) -> Result<SharedSessionDownload, SyncError> {
        self.json(
            self.http
                .get(self.url(&format!("/shared/sessions/{owner}/{id}/download"))),
        )
        .await
    }

    /// Laps others shared with the user for a track and car, fastest
    /// first (`GET /reference-laps`).
    pub async fn shared_reference_laps(
        &self,
        track_key: &str,
        car_key: &str,
    ) -> Result<Vec<ReferenceLap>, SyncError> {
        let mut url = reqwest::Url::parse(&self.url("/reference-laps"))
            .map_err(|e| SyncError::Login(format!("invalid server address: {e}")))?;
        url.query_pairs_mut()
            .append_pair("track", track_key)
            .append_pair("car", car_key)
            .append_pair("scope", "shared");
        self.json(self.http.get(url)).await
    }

    /// Which of the kept laps of other users the user may not see anymore,
    /// and of which they may not see the setup anymore.
    pub async fn lost_laps(
        &self,
        laps: Vec<ForeignLap>,
    ) -> Result<ForeignLapCheckResult, SyncError> {
        self.json(
            self.http
                .post(self.url("/shared/check"))
                .json(&ForeignLapCheck { laps }),
        )
        .await
    }

    /// Any JSON request of the server API as the device's user (teams and
    /// sharing in the desktop app). `path` is relative to `/api/v1`.
    pub async fn request(
        &self,
        method: &str,
        path: &str,
        body: Option<&serde_json::Value>,
    ) -> Result<serde_json::Value, SyncError> {
        let method = reqwest::Method::from_bytes(method.as_bytes())
            .map_err(|_| SyncError::Login(format!("invalid method {method:?}")))?;
        let mut req = self.http.request(method, self.url(path));
        if let Some(body) = body {
            req = req.json(body);
        }
        let res = self.send(req).await?;
        let bytes = res.bytes().await.map_err(SyncError::network)?;
        if bytes.is_empty() {
            return Ok(serde_json::Value::Null);
        }
        serde_json::from_slice(&bytes)
            .map_err(|e| SyncError::Login(format!("unexpected answer from the server: {e}")))
    }

    /// One page of changes after `since`.
    pub async fn changes(&self, since: i64, limit: u32) -> Result<SyncChanges, SyncError> {
        self.json(
            self.http
                .get(self.url(&format!("/sync/changes?since={since}&limit={limit}"))),
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offers_post_quantum_key_exchange_first() {
        install_crypto_provider();
        let provider = rustls::crypto::CryptoProvider::get_default().unwrap();
        let groups: Vec<_> = provider.kx_groups.iter().map(|g| g.name()).collect();
        assert_eq!(groups[0], rustls::NamedGroup::X25519MLKEM768);
        assert!(groups.contains(&rustls::NamedGroup::X25519), "{groups:?}");
    }

    #[test]
    fn server_urls() {
        assert_eq!(
            normalize_server_url(" https://laps.example.com/ ").unwrap(),
            "https://laps.example.com"
        );
        assert_eq!(
            normalize_server_url("http://10.0.0.5:8080/sy").unwrap(),
            "http://10.0.0.5:8080/sy"
        );
        for bad in [
            "laps.example.com",
            "ftp://x",
            "https://",
            "https://a b",
            "https://x/?a",
        ] {
            assert!(normalize_server_url(bad).is_err(), "{bad}");
        }
    }
}
