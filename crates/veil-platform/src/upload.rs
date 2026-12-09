//! Opt-in upload ports (`Ctrl+U`, disabled by default):
//! - [`CurlUpload`]: generic `curl` PUT/POST upload (backwards-compatible default).
//! - [`FabrialsCloudUpload`]: Veil Cloud Share client (`POST /v1/shares` on `ditox-sync`)
//!   supporting both zero-knowledge `e2ee` mode (client-side XChaCha20-Poly1305 with a
//!   random 256-bit key placed strictly in the URL `#<base64url-key>` fragment) and
//!   `public` mode (plaintext upload for OpenGraph embeds), configurable expiry
//!   (`24h`, `7d`, `30d`, `burn_after_read`), and Bearer token auth.
//!
//! Credentials are read from `auth_header_env` at runtime, never stored in config.

use std::io::Write;
use std::process::{Command, Stdio};

use base64::Engine;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use rand_core::{OsRng, RngCore};
use serde::{Deserialize, Serialize};
use veil_core::{ShareExpiry, ShareMode, UploadConfig, UploadProvider};
use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::PlatformError;

/// Binary magic header prefixing every E2EE Veil Cloud Share blob (`"VSH1"`).
pub const SHARE_ENVELOPE_MAGIC: &[u8; 4] = b"VSH1";
/// Wire identifier sent in `X-Veil-Share-Cipher` for E2EE uploads.
pub const SHARE_CIPHER_ID: &str = "xchacha20poly1305-v1";

const KEY_LEN: usize = 32;
const NONCE_LEN: usize = 24;
const TAG_LEN: usize = 16;
const MAX_META_BYTES: usize = 16 * 1024;

pub trait UploadPort {
    fn upload(
        &self,
        filename: &str,
        mime: &str,
        bytes: &[u8],
    ) -> Result<String, PlatformError>;
}

/// Construct the configured upload backend (`Generic` -> [`CurlUpload`],
/// `FabrialsCloud` -> [`FabrialsCloudUpload`]).
pub fn uploader_from_config(config: &UploadConfig) -> Box<dyn UploadPort> {
    match config.provider {
        UploadProvider::Generic => Box::new(CurlUpload::from_config(config)),
        UploadProvider::FabrialsCloud => Box::new(FabrialsCloudUpload::from_config(config)),
    }
}

pub struct CurlUpload {
    config: UploadConfig,
}

impl CurlUpload {
    pub fn from_config(config: &UploadConfig) -> Self {
        Self {
            config: config.clone(),
        }
    }
}

impl UploadPort for CurlUpload {
    fn upload(
        &self,
        filename: &str,
        mime: &str,
        bytes: &[u8],
    ) -> Result<String, PlatformError> {
        if !self.config.enabled {
            return Err(PlatformError::Upload(
                "upload is disabled in config ([upload] enabled = false)".into(),
            ));
        }
        let endpoint = self.config.endpoint.trim();
        if endpoint.is_empty() {
            return Err(PlatformError::Upload(
                "upload endpoint is empty in config".into(),
            ));
        }
        let target_url = if endpoint.contains("{filename}") {
            endpoint.replace("{filename}", filename)
        } else if self.config.method.eq_ignore_ascii_case("PUT") {
            format!("{}/{}", endpoint.trim_end_matches('/'), filename)
        } else {
            endpoint.to_string()
        };

        let mut cmd = Command::new("curl");
        crate::hide_console(&mut cmd);
        cmd.arg("-fsS")
            .arg("-X")
            .arg(self.config.method.to_uppercase())
            .arg("-H")
            .arg(format!("Content-Type: {mime}"))
            .arg("--data-binary")
            .arg("@-");

        if !self.config.auth_header_env.is_empty()
            && let Ok(token) = std::env::var(&self.config.auth_header_env)
            && !token.is_empty()
        {
            cmd.arg("-H").arg(format!("Authorization: {token}"));
        }

        cmd.arg(&target_url)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut child = cmd
            .spawn()
            .map_err(|e| PlatformError::Upload(format!("failed spawning curl: {e}")))?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(bytes)
                .map_err(|e| PlatformError::Upload(format!("failed writing body to curl: {e}")))?;
        }
        let output = child
            .wait_with_output()
            .map_err(|e| PlatformError::Upload(format!("curl wait failed: {e}")))?;
        if !output.status.success() {
            let err = String::from_utf8_lossy(&output.stderr);
            return Err(PlatformError::Upload(format!(
                "curl upload failed ({}): {}",
                output.status,
                err.trim()
            )));
        }

        let body = String::from_utf8_lossy(&output.stdout);
        if let Ok(json) = serde_json::from_str::<serde_json::Value>(&body)
            && let Some(url) = json
                .get(&self.config.response_url_field)
                .and_then(|v| v.as_str())
        {
            return Ok(url.to_string());
        }
        let base = self.config.public_base_url.trim().trim_end_matches('/');
        if !base.is_empty() {
            return Ok(format!("{base}/{filename}"));
        }
        Ok(target_url)
    }
}

/// Ephemeral 256-bit XChaCha20-Poly1305 key generated client-side for one E2EE Cloud Share.
/// Zeroized automatically on drop; never transmitted to the share server.
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct ShareKey([u8; KEY_LEN]);

impl ShareKey {
    /// Generate a fresh cryptographically random 256-bit share key.
    pub fn generate() -> Self {
        let mut bytes = [0u8; KEY_LEN];
        OsRng.fill_bytes(&mut bytes);
        Self(bytes)
    }

    pub fn from_bytes(bytes: [u8; KEY_LEN]) -> Self {
        Self(bytes)
    }

    pub fn as_bytes(&self) -> &[u8; KEY_LEN] {
        &self.0
    }

    /// Encode key as RFC 4648 URL-safe base64 without padding (43 chars) for URL `#fragment`.
    pub fn to_base64url(&self) -> String {
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(self.0)
    }

    /// Decode a URL-safe base64 (unpadded) 256-bit key fragment.
    pub fn from_base64url(encoded: &str) -> Result<Self, PlatformError> {
        let trimmed = encoded.trim().trim_start_matches('#');
        let raw = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(trimmed)
            .map_err(|e| PlatformError::Upload(format!("invalid share key base64url: {e}")))?;
        if raw.len() != KEY_LEN {
            return Err(PlatformError::Upload(format!(
                "invalid share key length: expected {KEY_LEN} bytes, got {}",
                raw.len()
            )));
        }
        let mut arr = [0u8; KEY_LEN];
        arr.copy_from_slice(&raw);
        Ok(Self(arr))
    }
}

impl std::fmt::Debug for ShareKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ShareKey([REDACTED])")
    }
}

/// Encrypted metadata embedded inside an E2EE Veil Cloud Share envelope so the server
/// never observes the original MIME type or filename.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShareEnvelopeMeta {
    pub mime: String,
    pub filename: String,
}

/// Decrypted payload recovered from an E2EE Veil Cloud Share blob.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecryptedShare {
    pub mime: String,
    pub filename: String,
    pub bytes: Vec<u8>,
}

/// Encrypt a capture (`mime`, `filename`, `plaintext`) using a fresh random 256-bit key
/// and XChaCha20-Poly1305 (`VSH1 || 24-byte nonce || AEAD(meta_len || meta_json || bytes)`).
pub fn encrypt_share_payload(
    mime: &str,
    filename: &str,
    plaintext: &[u8],
) -> Result<(Vec<u8>, ShareKey), PlatformError> {
    let key = ShareKey::generate();
    let ciphertext = encrypt_share_payload_with_key(&key, mime, filename, plaintext)?;
    Ok((ciphertext, key))
}

/// Encrypt a capture with an explicit [`ShareKey`] and a fresh random 192-bit XChaCha20 nonce.
pub fn encrypt_share_payload_with_key(
    key: &ShareKey,
    mime: &str,
    filename: &str,
    plaintext: &[u8],
) -> Result<Vec<u8>, PlatformError> {
    let meta = ShareEnvelopeMeta {
        mime: normalize_mime(mime).to_string(),
        filename: sanitize_header_value(filename),
    };
    let meta_json = serde_json::to_vec(&meta)
        .map_err(|e| PlatformError::Upload(format!("failed serializing share metadata: {e}")))?;
    if meta_json.len() > MAX_META_BYTES {
        return Err(PlatformError::Upload("share metadata exceeds limit".into()));
    }

    let mut inner = Vec::with_capacity(4 + meta_json.len() + plaintext.len());
    inner.extend_from_slice(&(meta_json.len() as u32).to_be_bytes());
    inner.extend_from_slice(&meta_json);
    inner.extend_from_slice(plaintext);

    let cipher = XChaCha20Poly1305::new(key.as_bytes().into());
    let mut nonce_bytes = [0u8; NONCE_LEN];
    OsRng.fill_bytes(&mut nonce_bytes);
    let nonce = XNonce::from_slice(&nonce_bytes);
    let encrypted = cipher
        .encrypt(
            nonce,
            Payload {
                msg: &inner,
                aad: SHARE_ENVELOPE_MAGIC,
            },
        )
        .map_err(|_| PlatformError::Upload("XChaCha20-Poly1305 encryption failed".into()))?;
    inner.zeroize();

    let mut out = Vec::with_capacity(SHARE_ENVELOPE_MAGIC.len() + NONCE_LEN + encrypted.len());
    out.extend_from_slice(SHARE_ENVELOPE_MAGIC);
    out.extend_from_slice(&nonce_bytes);
    out.extend_from_slice(&encrypted);
    Ok(out)
}

/// Decrypt an E2EE Veil Cloud Share ciphertext blob with `key`.
pub fn decrypt_share_payload(
    ciphertext: &[u8],
    key: &ShareKey,
) -> Result<DecryptedShare, PlatformError> {
    let header_len = SHARE_ENVELOPE_MAGIC.len() + NONCE_LEN;
    if ciphertext.len() < header_len + TAG_LEN {
        return Err(PlatformError::Upload("share ciphertext is truncated".into()));
    }
    if &ciphertext[..SHARE_ENVELOPE_MAGIC.len()] != SHARE_ENVELOPE_MAGIC {
        return Err(PlatformError::Upload("invalid share envelope magic".into()));
    }
    let nonce_bytes = &ciphertext[SHARE_ENVELOPE_MAGIC.len()..header_len];
    let body = &ciphertext[header_len..];

    let cipher = XChaCha20Poly1305::new(key.as_bytes().into());
    let nonce = XNonce::from_slice(nonce_bytes);
    let plain = cipher
        .decrypt(
            nonce,
            Payload {
                msg: body,
                aad: SHARE_ENVELOPE_MAGIC,
            },
        )
        .map_err(|_| PlatformError::Upload("share decryption authentication failed".into()))?;

    if plain.len() < 4 {
        return Err(PlatformError::Upload("decrypted share missing metadata length".into()));
    }
    let meta_len = u32::from_be_bytes([plain[0], plain[1], plain[2], plain[3]]) as usize;
    if meta_len > MAX_META_BYTES || plain.len() < 4 + meta_len {
        return Err(PlatformError::Upload("decrypted share metadata length invalid".into()));
    }
    let meta: ShareEnvelopeMeta = serde_json::from_slice(&plain[4..4 + meta_len])
        .map_err(|e| PlatformError::Upload(format!("invalid decrypted share metadata: {e}")))?;
    Ok(DecryptedShare {
        mime: meta.mime,
        filename: meta.filename,
        bytes: plain[4 + meta_len..].to_vec(),
    })
}

/// Append `#<base64url-key>` to a share URL (replacing any existing fragment).
pub fn append_key_fragment(base_url: &str, key: &ShareKey) -> String {
    let without_fragment = base_url.split('#').next().unwrap_or(base_url);
    format!("{without_fragment}#{}", key.to_base64url())
}

/// Extract the 256-bit [`ShareKey`] from a share URL's `#<base64url-key>` fragment.
pub fn extract_key_fragment(share_url: &str) -> Result<ShareKey, PlatformError> {
    let (_, fragment) = share_url
        .split_once('#')
        .ok_or_else(|| PlatformError::Upload("share URL contains no #key fragment".into()))?;
    if fragment.trim().is_empty() {
        return Err(PlatformError::Upload("share URL #key fragment is empty".into()));
    }
    ShareKey::from_base64url(fragment)
}

/// Convenience helper: extract `#<base64url-key>` from `share_url` and decrypt `ciphertext`.
pub fn decrypt_share_from_url(
    share_url: &str,
    ciphertext: &[u8],
) -> Result<DecryptedShare, PlatformError> {
    let key = extract_key_fragment(share_url)?;
    decrypt_share_payload(ciphertext, &key)
}

/// Returns `true` for supported Veil Cloud Share capture MIME types
/// (`image/webp`, `image/png`, `image/jpeg`, `video/mp4`, `image/gif`).
pub fn is_supported_share_mime(mime: &str) -> bool {
    matches!(
        normalize_mime(mime),
        "image/webp" | "image/png" | "image/jpeg" | "video/mp4" | "image/gif"
    )
}

fn normalize_mime(mime: &str) -> &str {
    mime.split(';').next().unwrap_or(mime).trim()
}

fn sanitize_header_value(value: &str) -> String {
    value
        .chars()
        .filter(|&c| !matches!(c, '\r' | '\n' | '\0'))
        .collect()
}

/// Resolve the `POST /v1/shares` endpoint URL from either a base server URL
/// (e.g. `https://share.fabrials.com`) or an explicit `/v1/shares` URL.
pub fn resolve_shares_endpoint(endpoint: &str) -> Result<String, PlatformError> {
    let trimmed = endpoint.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Err(PlatformError::Upload(
            "Fabrials Cloud Share endpoint is empty in config".into(),
        ));
    }
    if !(trimmed.starts_with("https://") || trimmed.starts_with("http://")) {
        return Err(PlatformError::Upload(format!(
            "invalid cloud share endpoint URL: {trimmed}"
        )));
    }
    if trimmed.ends_with("/v1/shares") {
        Ok(trimmed.to_string())
    } else {
        Ok(format!("{trimmed}/v1/shares"))
    }
}

/// Outbound HTTP POST request built by [`FabrialsCloudUpload`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShareHttpRequest {
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

/// Raw HTTP response returned by a [`ShareTransport`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShareHttpResponse {
    pub status: u16,
    pub body: Vec<u8>,
}

/// Pluggable HTTP transport for [`FabrialsCloudUpload`] (defaults to [`CurlShareTransport`]).
pub trait ShareTransport {
    fn post(&self, req: &ShareHttpRequest) -> Result<ShareHttpResponse, PlatformError>;
}

/// Production `curl`-backed transport (zero heavy TLS/HTTP crate bloat in the binary).
#[derive(Clone, Copy, Debug, Default)]
pub struct CurlShareTransport;

impl CurlShareTransport {
    /// Build `curl` arguments for a POST request (exposed for unit testing).
    pub(crate) fn build_args(req: &ShareHttpRequest) -> Vec<String> {
        let mut args = vec![
            "-sS".into(),
            "-X".into(),
            "POST".into(),
            "-w".into(),
            "\n%{http_code}".into(),
            "--data-binary".into(),
            "@-".into(),
        ];
        for (name, value) in &req.headers {
            args.push("-H".into());
            args.push(format!("{name}: {value}"));
        }
        args.push(req.url.clone());
        args
    }

    pub(crate) fn parse_curl_stdout(stdout: &[u8]) -> Result<ShareHttpResponse, PlatformError> {
        let split_at = stdout.iter().rposition(|&b| b == b'\n');
        let (body, code_bytes) = match split_at {
            Some(idx) => (&stdout[..idx], &stdout[idx + 1..]),
            None => (&[][..], stdout),
        };
        let code_str = std::str::from_utf8(code_bytes)
            .map_err(|_| PlatformError::Upload("invalid curl HTTP status line".into()))?
            .trim();
        let status: u16 = code_str.parse().map_err(|_| {
            PlatformError::Upload(format!("failed parsing HTTP status code: {code_str:?}"))
        })?;
        Ok(ShareHttpResponse {
            status,
            body: body.to_vec(),
        })
    }
}

impl ShareTransport for CurlShareTransport {
    fn post(&self, req: &ShareHttpRequest) -> Result<ShareHttpResponse, PlatformError> {
        let mut cmd = Command::new("curl");
        crate::hide_console(&mut cmd);
        cmd.args(Self::build_args(req))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut child = cmd
            .spawn()
            .map_err(|e| PlatformError::Upload(format!("failed spawning curl: {e}")))?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(&req.body)
                .map_err(|e| PlatformError::Upload(format!("failed writing body to curl: {e}")))?;
        }
        let output = child
            .wait_with_output()
            .map_err(|e| PlatformError::Upload(format!("curl wait failed: {e}")))?;
        if !output.status.success() {
            let err = String::from_utf8_lossy(&output.stderr);
            return Err(PlatformError::Upload(format!(
                "cloud share curl transport failed ({}): {}",
                output.status,
                err.trim()
            )));
        }
        Self::parse_curl_stdout(&output.stdout)
    }
}

/// Structured result returned by [`FabrialsCloudUpload::upload_share`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShareUploadResult {
    /// Shareable URL (includes `#<base64url-key>` fragment in `e2ee` mode, never in `public` mode).
    pub url: String,
    /// Server-assigned share identifier, if returned.
    pub share_id: Option<String>,
    pub mode: ShareMode,
    pub expiry: ShareExpiry,
    /// Base64url-encoded 256-bit key fragment (`Some` in `e2ee` mode, `None` in `public` mode).
    pub key_fragment: Option<String>,
    /// Server-reported expiration timestamp, if returned.
    pub expires_at: Option<String>,
}

/// Veil Cloud Share uploader targeting `ditox-sync` / Veil Cloud Share (`POST /v1/shares`).
pub struct FabrialsCloudUpload<T = CurlShareTransport> {
    config: UploadConfig,
    bearer_token: Option<String>,
    transport: T,
}

impl FabrialsCloudUpload<CurlShareTransport> {
    pub fn from_config(config: &UploadConfig) -> Self {
        Self {
            config: config.clone(),
            bearer_token: None,
            transport: CurlShareTransport,
        }
    }
}

impl<T> FabrialsCloudUpload<T> {
    pub fn with_transport(config: UploadConfig, transport: T) -> Self {
        Self {
            config,
            bearer_token: None,
            transport,
        }
    }

    /// Supply a Bearer token directly (primarily for tests or keyring callers).
    /// When unset, the token is read from the environment variable `config.auth_header_env`.
    pub fn with_bearer_token(mut self, token: impl Into<String>) -> Self {
        self.bearer_token = Some(token.into());
        self
    }

    fn resolve_auth_header(&self) -> Result<String, PlatformError> {
        let raw = if let Some(tok) = &self.bearer_token {
            tok.trim().to_string()
        } else {
            let env_name = self.config.auth_header_env.trim();
            if env_name.is_empty() {
                return Err(PlatformError::Upload(
                    "Fabrials Cloud Share requires auth_header_env to be set".into(),
                ));
            }
            std::env::var(env_name)
                .ok()
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
                .ok_or_else(|| {
                    PlatformError::Upload(format!(
                        "missing Bearer token in environment variable `{env_name}`"
                    ))
                })?
        };
        if raw.is_empty() {
            return Err(PlatformError::Upload(
                "Fabrials Cloud Share Bearer token is empty".into(),
            ));
        }
        let cleaned = sanitize_header_value(&raw);
        if cleaned.len() >= 7 && cleaned[..7].eq_ignore_ascii_case("bearer ") {
            Ok(cleaned)
        } else {
            Ok(format!("Bearer {cleaned}"))
        }
    }
}

impl<T: ShareTransport> FabrialsCloudUpload<T> {
    /// Upload a capture using the mode and expiry from `config.upload`.
    pub fn upload_share(
        &self,
        filename: &str,
        mime: &str,
        bytes: &[u8],
    ) -> Result<ShareUploadResult, PlatformError> {
        self.upload_share_with_options(
            filename,
            mime,
            bytes,
            self.config.share_mode,
            self.config.share_expiry,
        )
    }

    /// Upload a capture with explicit [`ShareMode`] (`e2ee` or `public`) and [`ShareExpiry`].
    pub fn upload_share_with_options(
        &self,
        filename: &str,
        mime: &str,
        bytes: &[u8],
        mode: ShareMode,
        expiry: ShareExpiry,
    ) -> Result<ShareUploadResult, PlatformError> {
        if !self.config.enabled {
            return Err(PlatformError::Upload(
                "upload is disabled in config ([upload] enabled = false)".into(),
            ));
        }
        if bytes.is_empty() {
            return Err(PlatformError::Upload("cannot upload empty capture".into()));
        }
        let normalized_mime = normalize_mime(mime);
        if !is_supported_share_mime(normalized_mime) {
            return Err(PlatformError::Upload(format!(
                "unsupported cloud share MIME type `{normalized_mime}` (supported: WebP, PNG, JPEG, MP4, GIF)"
            )));
        }

        let target_url = resolve_shares_endpoint(&self.config.endpoint)?;
        let auth_header = self.resolve_auth_header()?;

        let mut headers = vec![
            ("Authorization".to_string(), auth_header),
            ("X-Veil-Share-Mode".to_string(), mode.as_str().to_string()),
            (
                "X-Veil-Share-Expiry".to_string(),
                expiry.as_str().to_string(),
            ),
        ];

        let (body, share_key) = match mode {
            ShareMode::E2ee => {
                let (ciphertext, key) = encrypt_share_payload(normalized_mime, filename, bytes)?;
                headers.push((
                    "Content-Type".to_string(),
                    "application/octet-stream".to_string(),
                ));
                headers.push((
                    "X-Veil-Share-Cipher".to_string(),
                    SHARE_CIPHER_ID.to_string(),
                ));
                (ciphertext, Some(key))
            }
            ShareMode::Public => {
                headers.push(("Content-Type".to_string(), normalized_mime.to_string()));
                let safe_name = sanitize_header_value(filename);
                if !safe_name.is_empty() {
                    headers.push(("X-Veil-Share-Filename".to_string(), safe_name));
                }
                (bytes.to_vec(), None)
            }
        };

        let response = self.transport.post(&ShareHttpRequest {
            url: target_url,
            headers,
            body,
        })?;

        if !(200..300).contains(&response.status) {
            return Err(format_http_error(response.status, &response.body));
        }

        let json: serde_json::Value = serde_json::from_slice(&response.body).map_err(|e| {
            PlatformError::Upload(format!("invalid JSON from cloud share endpoint: {e}"))
        })?;

        let share_id = json
            .get("id")
            .and_then(|v| v.as_str())
            .map(ToOwned::to_owned);
        let expires_at = json
            .get("expires_at")
            .and_then(|v| v.as_str())
            .map(ToOwned::to_owned);

        let url_field = if self.config.response_url_field.trim().is_empty() {
            "url"
        } else {
            self.config.response_url_field.trim()
        };

        let server_url = json
            .get(url_field)
            .and_then(|v| v.as_str())
            .map(ToOwned::to_owned)
            .or_else(|| {
                let base = self.config.public_base_url.trim().trim_end_matches('/');
                let id = share_id.as_deref()?;
                (!base.is_empty()).then(|| format!("{base}/{id}"))
            })
            .ok_or_else(|| {
                PlatformError::Upload(format!(
                    "cloud share response missing `{url_field}` field"
                ))
            })?;

        let (final_url, key_fragment) = match share_key {
            Some(key) => {
                let frag = key.to_base64url();
                let full = append_key_fragment(&server_url, &key);
                (full, Some(frag))
            }
            None => (server_url, None),
        };

        Ok(ShareUploadResult {
            url: final_url,
            share_id,
            mode,
            expiry,
            key_fragment,
            expires_at,
        })
    }
}

impl<T: ShareTransport> UploadPort for FabrialsCloudUpload<T> {
    fn upload(
        &self,
        filename: &str,
        mime: &str,
        bytes: &[u8],
    ) -> Result<String, PlatformError> {
        self.upload_share(filename, mime, bytes).map(|res| res.url)
    }
}

fn format_http_error(status: u16, body: &[u8]) -> PlatformError {
    #[derive(Deserialize)]
    struct ServerErrorBody {
        #[serde(default)]
        code: String,
        #[serde(default)]
        message: String,
    }
    let detail = if let Ok(parsed) = serde_json::from_slice::<ServerErrorBody>(body) {
        if !parsed.code.is_empty() && !parsed.message.is_empty() {
            format!("{}: {}", parsed.code, parsed.message)
        } else if !parsed.message.is_empty() {
            parsed.message
        } else if !parsed.code.is_empty() {
            parsed.code
        } else {
            String::from_utf8_lossy(body).trim().to_string()
        }
    } else {
        String::from_utf8_lossy(body).trim().to_string()
    };

    let prefix = match status {
        401 => "cloud share authentication failed (401)",
        402 => "cloud share plan/quota limit reached (402)",
        403 => "cloud share forbidden (403)",
        413 => "cloud share payload too large (413)",
        _ => "cloud share upload failed",
    };

    if detail.is_empty() {
        PlatformError::Upload(format!("{prefix} (HTTP {status})"))
    } else if matches!(status, 401 | 402 | 403 | 413) {
        PlatformError::Upload(format!("{prefix}: {detail}"))
    } else {
        PlatformError::Upload(format!("{prefix} (HTTP {status}): {detail}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    struct RecordingTransport {
        requests: RefCell<Vec<ShareHttpRequest>>,
        response: ShareHttpResponse,
    }

    impl RecordingTransport {
        fn ok_json(json_body: &str) -> Self {
            Self {
                requests: RefCell::new(Vec::new()),
                response: ShareHttpResponse {
                    status: 201,
                    body: json_body.as_bytes().to_vec(),
                },
            }
        }

        fn with_status(status: u16, body: &str) -> Self {
            Self {
                requests: RefCell::new(Vec::new()),
                response: ShareHttpResponse {
                    status,
                    body: body.as_bytes().to_vec(),
                },
            }
        }

        fn last_request(&self) -> ShareHttpRequest {
            self.requests.borrow().last().unwrap().clone()
        }
    }

    impl ShareTransport for RecordingTransport {
        fn post(&self, req: &ShareHttpRequest) -> Result<ShareHttpResponse, PlatformError> {
            self.requests.borrow_mut().push(req.clone());
            Ok(self.response.clone())
        }
    }

    fn cloud_config(mode: ShareMode, expiry: ShareExpiry) -> UploadConfig {
        UploadConfig {
            enabled: true,
            provider: UploadProvider::FabrialsCloud,
            endpoint: "https://share.fabrials.com".into(),
            share_mode: mode,
            share_expiry: expiry,
            ..UploadConfig::default()
        }
    }

    fn header_value<'a>(req: &'a ShareHttpRequest, name: &str) -> Option<&'a str> {
        req.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    #[test]
    fn share_key_base64url_and_url_fragment_roundtrip() {
        let key1 = ShareKey::generate();
        let key2 = ShareKey::generate();
        assert_ne!(key1.as_bytes(), key2.as_bytes());

        let encoded = key1.to_base64url();
        assert_eq!(encoded.len(), 43, "32 bytes in unpadded base64url is 43 chars");
        assert!(!encoded.contains('+'));
        assert!(!encoded.contains('/'));
        assert!(!encoded.contains('='));

        let decoded = ShareKey::from_base64url(&encoded).unwrap();
        assert_eq!(decoded.as_bytes(), key1.as_bytes());

        let url = append_key_fragment("https://share.fabrials.com/s/abc123", &key1);
        assert_eq!(url, format!("https://share.fabrials.com/s/abc123#{encoded}"));
        let extracted = extract_key_fragment(&url).unwrap();
        assert_eq!(extracted.as_bytes(), key1.as_bytes());

        // Replacing an existing fragment does not produce double `#`.
        let replaced = append_key_fragment("https://share.fabrials.com/s/abc123#old", &key2);
        assert_eq!(replaced.matches('#').count(), 1);
        assert_eq!(
            extract_key_fragment(&replaced).unwrap().as_bytes(),
            key2.as_bytes()
        );
    }

    #[test]
    fn e2ee_envelope_roundtrip_and_tamper_detection() {
        let secret = b"\x89PNG\r\n\x1a\nconfidential-screenshot-pixels-1234567890";
        let (ct1, key) = encrypt_share_payload("image/png", "secret-doc.png", secret).unwrap();
        let (ct2, _) = encrypt_share_payload("image/png", "secret-doc.png", secret).unwrap();

        assert_ne!(ct1, ct2, "fresh random key and nonce must yield distinct ciphertexts");
        assert!(ct1.starts_with(SHARE_ENVELOPE_MAGIC));
        // Plaintext and filename must never appear in the ciphertext.
        assert!(!ct1.windows(12).any(|w| w == b"confidential"));
        assert!(!ct1.windows(10).any(|w| w == b"secret-doc"));

        let dec = decrypt_share_payload(&ct1, &key).unwrap();
        assert_eq!(dec.mime, "image/png");
        assert_eq!(dec.filename, "secret-doc.png");
        assert_eq!(dec.bytes, secret);

        // Wrong key must fail AEAD authentication.
        let wrong_key = ShareKey::generate();
        assert!(decrypt_share_payload(&ct1, &wrong_key).is_err());

        // Bit flip anywhere in ciphertext/nonce/tag must fail authentication.
        let mut tampered = ct1.clone();
        let last = tampered.len() - 1;
        tampered[last] ^= 0x01;
        assert!(decrypt_share_payload(&tampered, &key).is_err());

        let mut bad_magic = ct1.clone();
        bad_magic[0] = b'X';
        assert!(decrypt_share_payload(&bad_magic, &key).is_err());
    }

    #[test]
    fn fabrials_cloud_e2ee_upload_sends_ciphertext_and_returns_fragment_key_url() {
        let transport = RecordingTransport::ok_json(
            r#"{"id":"shr_01","url":"https://share.fabrials.com/s/shr_01","expires_at":"2026-12-16T00:00:00Z"}"#,
        );
        let uploader = FabrialsCloudUpload::with_transport(
            cloud_config(ShareMode::E2ee, ShareExpiry::BurnAfterRead),
            transport,
        )
        .with_bearer_token("secret-token-xyz");

        let payload = b"RIFF\x00\x00\x00\x00WEBPvp8x-private-capture";
        let result = uploader
            .upload_share("private-invoice.webp", "image/webp", payload)
            .unwrap();

        assert_eq!(result.mode, ShareMode::E2ee);
        assert_eq!(result.expiry, ShareExpiry::BurnAfterRead);
        assert_eq!(result.share_id.as_deref(), Some("shr_01"));
        assert_eq!(result.expires_at.as_deref(), Some("2026-12-16T00:00:00Z"));
        assert!(result.url.starts_with("https://share.fabrials.com/s/shr_01#"));
        let frag = result.key_fragment.as_deref().unwrap();
        assert_eq!(frag.len(), 43);

        let req = uploader.transport.last_request();
        assert_eq!(req.url, "https://share.fabrials.com/v1/shares");
        assert_eq!(
            header_value(&req, "Authorization"),
            Some("Bearer secret-token-xyz")
        );
        assert_eq!(header_value(&req, "X-Veil-Share-Mode"), Some("e2ee"));
        assert_eq!(
            header_value(&req, "X-Veil-Share-Expiry"),
            Some("burn_after_read")
        );
        assert_eq!(
            header_value(&req, "Content-Type"),
            Some("application/octet-stream")
        );
        assert_eq!(
            header_value(&req, "X-Veil-Share-Cipher"),
            Some(SHARE_CIPHER_ID)
        );
        // Zero-knowledge: filename is encrypted inside the envelope, not leaked in headers.
        assert_eq!(header_value(&req, "X-Veil-Share-Filename"), None);
        assert_ne!(req.body, payload);

        // End-to-end decryption using ONLY the returned URL fragment + uploaded server body!
        let decrypted = decrypt_share_from_url(&result.url, &req.body).unwrap();
        assert_eq!(decrypted.mime, "image/webp");
        assert_eq!(decrypted.filename, "private-invoice.webp");
        assert_eq!(decrypted.bytes, payload);
    }

    #[test]
    fn fabrials_cloud_public_upload_supports_png_webp_mp4_gif_and_expiries() {
        for (filename, mime, expiry) in [
            ("shot.png", "image/png", ShareExpiry::Hours24),
            ("shot.webp", "image/webp", ShareExpiry::Days7),
            ("clip.mp4", "video/mp4", ShareExpiry::Days30),
            ("anim.gif", "image/gif", ShareExpiry::BurnAfterRead),
        ] {
            let transport = RecordingTransport::ok_json(
                r#"{"id":"pub_1","url":"https://share.fabrials.com/s/pub_1"}"#,
            );
            let uploader = FabrialsCloudUpload::with_transport(
                cloud_config(ShareMode::Public, expiry),
                transport,
            )
            .with_bearer_token("Bearer already-prefixed");

            let bytes = format!("raw-media-{filename}").into_bytes();
            let url = uploader.upload(filename, mime, &bytes).unwrap();
            assert_eq!(url, "https://share.fabrials.com/s/pub_1");
            assert!(!url.contains('#'), "public share URL must not carry a key fragment");

            let req = uploader.transport.last_request();
            assert_eq!(
                header_value(&req, "Authorization"),
                Some("Bearer already-prefixed")
            );
            assert_eq!(header_value(&req, "X-Veil-Share-Mode"), Some("public"));
            assert_eq!(header_value(&req, "X-Veil-Share-Expiry"), Some(expiry.as_str()));
            assert_eq!(header_value(&req, "Content-Type"), Some(mime));
            assert_eq!(header_value(&req, "X-Veil-Share-Filename"), Some(filename));
            assert_eq!(header_value(&req, "X-Veil-Share-Cipher"), None);
            assert_eq!(req.body, bytes);
        }
    }

    #[test]
    fn fabrials_cloud_validation_auth_and_http_error_handling() {
        // Unsupported MIME rejected before transport call.
        let uploader = FabrialsCloudUpload::with_transport(
            cloud_config(ShareMode::E2ee, ShareExpiry::Days7),
            RecordingTransport::ok_json(r#"{"url":"https://share.fabrials.com/s/1"}"#),
        )
        .with_bearer_token("tok");
        let err = uploader
            .upload("notes.txt", "text/plain", b"hello")
            .unwrap_err();
        assert!(err.to_string().contains("unsupported cloud share MIME"));
        assert!(uploader.transport.requests.borrow().is_empty());

        // Empty payload rejected.
        assert!(uploader.upload("shot.png", "image/png", b"").is_err());

        // Missing token produces clean error.
        let mut no_tok_cfg = cloud_config(ShareMode::E2ee, ShareExpiry::Days7);
        no_tok_cfg.auth_header_env = "VEIL_NONEXISTENT_TEST_TOKEN_99999".into();
        let no_tok = FabrialsCloudUpload::with_transport(
            no_tok_cfg,
            RecordingTransport::ok_json(r#"{"url":"https://share.fabrials.com/s/1"}"#),
        );
        let err = no_tok.upload("shot.png", "image/png", b"png").unwrap_err();
        assert!(err.to_string().contains("missing Bearer token"));

        // Server 401 JSON error parsed cleanly.
        let unauth = FabrialsCloudUpload::with_transport(
            cloud_config(ShareMode::Public, ShareExpiry::Hours24),
            RecordingTransport::with_status(
                401,
                r#"{"code":"INVALID_TOKEN","message":"token expired"}"#,
            ),
        )
        .with_bearer_token("bad");
        let err = unauth.upload("shot.png", "image/png", b"png").unwrap_err();
        assert!(err.to_string().contains("401"));
        assert!(err.to_string().contains("token expired"));

        // Server 402 quota error parsed cleanly.
        let quota = FabrialsCloudUpload::with_transport(
            cloud_config(ShareMode::Public, ShareExpiry::Hours24),
            RecordingTransport::with_status(
                402,
                r#"{"code":"PLAN_REQUIRED","message":"Pro required for video shares"}"#,
            ),
        )
        .with_bearer_token("tok");
        let err = quota.upload("clip.mp4", "video/mp4", b"mp4").unwrap_err();
        assert!(err.to_string().contains("402"));
        assert!(err.to_string().contains("Pro required"));
    }

    #[test]
    fn endpoint_resolution_and_curl_transport_helpers() {
        assert_eq!(
            resolve_shares_endpoint("https://share.fabrials.com").unwrap(),
            "https://share.fabrials.com/v1/shares"
        );
        assert_eq!(
            resolve_shares_endpoint("https://share.fabrials.com/").unwrap(),
            "https://share.fabrials.com/v1/shares"
        );
        assert_eq!(
            resolve_shares_endpoint("https://share.fabrials.com/v1/shares/").unwrap(),
            "https://share.fabrials.com/v1/shares"
        );
        assert!(resolve_shares_endpoint("ftp://bad").is_err());

        let parsed = CurlShareTransport::parse_curl_stdout(
            b"{\"id\":\"abc\",\"url\":\"https://s.example/abc\"}\n201",
        )
        .unwrap();
        assert_eq!(parsed.status, 201);
        assert_eq!(parsed.body, b"{\"id\":\"abc\",\"url\":\"https://s.example/abc\"}");

        let req = ShareHttpRequest {
            url: "https://share.fabrials.com/v1/shares".into(),
            headers: vec![("Authorization".into(), "Bearer tok".into())],
            body: b"abc".to_vec(),
        };
        let args = CurlShareTransport::build_args(&req);
        assert!(args.contains(&"POST".to_string()));
        assert!(args.contains(&"Authorization: Bearer tok".to_string()));
        assert_eq!(args.last().unwrap(), "https://share.fabrials.com/v1/shares");
    }

    #[test]
    fn curl_upload_and_factory_remain_backwards_compatible() {
        let disabled = UploadConfig::default();
        assert!(CurlUpload::from_config(&disabled)
            .upload("shot.png", "image/png", b"png")
            .is_err());

        let empty_ep = UploadConfig {
            enabled: true,
            ..Default::default()
        };
        assert!(uploader_from_config(&empty_ep)
            .upload("shot.png", "image/png", b"png")
            .unwrap_err()
            .to_string()
            .contains("empty"));

        let cloud_empty = UploadConfig {
            enabled: true,
            provider: UploadProvider::FabrialsCloud,
            ..Default::default()
        };
        assert!(uploader_from_config(&cloud_empty)
            .upload("shot.png", "image/png", b"png")
            .unwrap_err()
            .to_string()
            .contains("Fabrials Cloud Share endpoint is empty"));
    }
}
