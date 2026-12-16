// Transport to the sync server (spec module-05 §10 "Desktop ↔ server (mTLS)", §12).
//
// `SyncTransport` is a trait so the engine can be tested end-to-end against an
// in-memory fake. `HttpTransport` is the real thing: HTTPS only, client
// certificate (mTLS) required, and the server is verified against the pinned
// CA only — the system trust store is NOT used.

use super::wire::*;
use anyhow::{bail, Context};
use std::future::Future;
use std::time::Duration;

pub trait SyncTransport: Send + Sync {
    /// POST /sync/push — applied atomically by the server.
    fn push(&self, batch: &PushBatch) -> impl Future<Output = anyhow::Result<()>> + Send;
    /// POST /sync/documents — store CLEANED bytes; returns the object key.
    fn upload_object(
        &self,
        kind: ObjectKind,
        entity_id: &str,
        bytes: Vec<u8>,
        sha256: &str,
    ) -> impl Future<Output = anyhow::Result<String>> + Send;
    /// GET /sync/pull — pending inbound items whose scan has finished.
    fn pull(&self) -> impl Future<Output = anyhow::Result<PullResponse>> + Send;
    /// POST /sync/ack
    fn ack(&self, ack: &AckRequest) -> impl Future<Output = anyhow::Result<()>> + Send;
    /// GET /sync/uploads/{id}/object — a quarantined client upload.
    fn download_upload(&self, id: &str) -> impl Future<Output = anyhow::Result<Vec<u8>>> + Send;
}

/// mTLS material, held in the OS keychain — never in SQLite.
#[derive(Clone)]
pub struct TlsMaterial {
    pub client_cert_pem: String,
    pub client_key_pem: String,
    pub server_ca_pem: String,
}

pub struct HttpTransport {
    base: String,
    client: reqwest::Client,
}

/// Maximum accepted size of a downloaded client upload (spec §9.2: 25 MB) plus headroom.
const MAX_DOWNLOAD: usize = 26 * 1024 * 1024;

impl HttpTransport {
    pub fn new(server_url: &str, tls: &TlsMaterial) -> anyhow::Result<Self> {
        let base = server_url.trim_end_matches('/').to_string();
        validate_server_url(&base)?;

        // Key must be PKCS#8 PEM ("BEGIN PRIVATE KEY").
        let identity = reqwest::Identity::from_pkcs8_pem(tls.client_cert_pem.as_bytes(), tls.client_key_pem.as_bytes())
            .context("client certificate / PKCS#8 key are not valid PEM")?;
        let ca = reqwest::Certificate::from_pem(tls.server_ca_pem.as_bytes())
            .context("server CA certificate is not valid PEM")?;

        let client = reqwest::Client::builder()
            .identity(identity)
            .tls_built_in_root_certs(false) // pinned CA only
            .add_root_certificate(ca)
            .https_only(true)
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(120))
            .user_agent("persist-desktop-sync")
            .build()
            .context("cannot build HTTPS client")?;
        Ok(Self { base, client })
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.base, path)
    }
}

/// Only `https://host[:port][/prefix]` is accepted.
pub fn validate_server_url(url: &str) -> anyhow::Result<()> {
    let parsed = reqwest::Url::parse(url).context("sync server URL is not a valid URL")?;
    if parsed.scheme() != "https" {
        bail!("sync server URL must use https://");
    }
    if parsed.host_str().unwrap_or("").is_empty() {
        bail!("sync server URL has no host");
    }
    if parsed.query().is_some() || parsed.fragment().is_some() || !parsed.username().is_empty() || parsed.password().is_some() {
        bail!("sync server URL must not contain credentials, a query or a fragment");
    }
    Ok(())
}

async fn check(resp: reqwest::Response, what: &str) -> anyhow::Result<reqwest::Response> {
    let status = resp.status();
    if status.is_success() {
        return Ok(resp);
    }
    // The body may echo payload data; keep only a short prefix in the error.
    let body = resp.text().await.unwrap_or_default();
    let snippet: String = body.chars().take(200).collect();
    bail!("{what} failed: HTTP {status} {snippet}")
}

impl SyncTransport for HttpTransport {
    async fn push(&self, batch: &PushBatch) -> anyhow::Result<()> {
        let resp = self.client.post(self.url("/sync/push")).json(batch).send().await
            .context("push: cannot reach sync server")?;
        check(resp, "push").await?;
        Ok(())
    }

    async fn upload_object(&self, kind: ObjectKind, entity_id: &str, bytes: Vec<u8>, sha256: &str) -> anyhow::Result<String> {
        let resp = self.client.post(self.url("/sync/documents"))
            .header("X-Persist-Object-Kind", kind.as_str())
            .header("X-Persist-Entity-Id", entity_id)
            .header("X-Persist-Sha256", sha256)
            .header(reqwest::header::CONTENT_TYPE, "application/octet-stream")
            .body(bytes)
            .send().await
            .context("object upload: cannot reach sync server")?;
        let stored: StoredObject = check(resp, "object upload").await?.json().await
            .context("object upload: malformed response")?;
        anyhow::ensure!(!stored.object_key.is_empty(), "object upload: empty object key");
        Ok(stored.object_key)
    }

    async fn pull(&self) -> anyhow::Result<PullResponse> {
        let resp = self.client.get(self.url("/sync/pull")).send().await
            .context("pull: cannot reach sync server")?;
        Ok(check(resp, "pull").await?.json().await.context("pull: malformed response")?)
    }

    async fn ack(&self, ack: &AckRequest) -> anyhow::Result<()> {
        let resp = self.client.post(self.url("/sync/ack")).json(ack).send().await
            .context("ack: cannot reach sync server")?;
        check(resp, "ack").await?;
        Ok(())
    }

    async fn download_upload(&self, id: &str) -> anyhow::Result<Vec<u8>> {
        // Ids come from the server; refuse anything that could alter the path.
        anyhow::ensure!(
            !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'),
            "invalid upload id"
        );
        let resp = self.client.get(self.url(&format!("/sync/uploads/{id}/object"))).send().await
            .context("download: cannot reach sync server")?;
        let resp = check(resp, "download").await?;
        if let Some(len) = resp.content_length() {
            anyhow::ensure!((len as usize) <= MAX_DOWNLOAD, "upload exceeds the size limit");
        }
        let bytes = resp.bytes().await.context("download: connection dropped")?;
        anyhow::ensure!(bytes.len() <= MAX_DOWNLOAD, "upload exceeds the size limit");
        Ok(bytes.to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_https_urls_are_accepted() {
        assert!(validate_server_url("https://sync.persistas.in").is_ok());
        assert!(validate_server_url("https://sync.persistas.in:8443/api").is_ok());
        assert!(validate_server_url("http://sync.persistas.in").is_err());
        assert!(validate_server_url("https://user:pw@sync.persistas.in").is_err());
        assert!(validate_server_url("https://:pw@sync.persistas.in").is_err());
        assert!(validate_server_url("https://sync.persistas.in/?x=1").is_err());
        assert!(validate_server_url("sync.persistas.in").is_err());
    }
}
