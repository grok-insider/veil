//! Non-blocking bridge to a running `ditoxd` clipboard daemon (`clipboard.ingest`).
//!
//! Wire-compatible with `ditox-rpc` / `ditoxd`:
//! - Socket: `$DITOX_SOCKET`, else `$XDG_RUNTIME_DIR/ditox/rpc.sock` (Unix) or
//!   `%LOCALAPPDATA%\ditox\rpc.sock` (Windows).
//! - Framing: `Content-Length: <N>\r\n\r\n<body>` (JSON-RPC 2.0).
//! - Method: `clipboard.ingest` with `params: { "kind": "text" | "image", "data": "<std-base64>" }`.
//!
//! Every call uses a short timeout and falls back silently (`BridgeStatus::Unavailable`)
//! whenever `ditoxd` is not installed or not running.

use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::Engine;
use serde::Deserialize;
use serde_json::json;

#[cfg(unix)]
use std::os::unix::net::UnixStream;
#[cfg(windows)]
use uds_windows::UnixStream;

/// Public GitHub repository for Ditox clipboard history manager.
pub const DITOX_GITHUB_URL: &str = "https://github.com/grok-insider/ditox";
/// Short I/O timeout so Ditox bridge calls can never stall capture workflows.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_millis(250);
/// Timeout for listing thumbnails or fetching image blobs from `ditoxd`.
pub const IMAGE_FETCH_TIMEOUT: Duration = Duration::from_secs(3);

const MAX_HEADER_BYTES: usize = 4096;
const MAX_RESPONSE_BYTES: usize = 64 * 1024 * 1024;

/// Payload kind accepted by `ditoxd`'s `clipboard.ingest` RPC method.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DitoxKind {
    Text,
    Image,
}

impl DitoxKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Image => "image",
        }
    }
}

/// Result returned by `ditoxd` for `clipboard.ingest`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct IngestOutcome {
    pub stored: bool,
    #[serde(default)]
    pub id: Option<i64>,
    #[serde(default)]
    pub reason: String,
}

/// Summary of an image entry stored in `ditoxd` clipboard history.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct DitoxImageEntry {
    pub id: i64,
    #[serde(default)]
    pub mime: String,
    #[serde(default, rename = "image_width")]
    pub width: Option<u32>,
    #[serde(default, rename = "image_height")]
    pub height: Option<u32>,
    #[serde(default)]
    pub source_app: Option<String>,
    #[serde(default)]
    pub favorite: bool,
}

/// Outcome of a best-effort Ditox bridge call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BridgeStatus {
    /// `ditoxd` accepted the RPC call and returned an ingest outcome.
    Ingested(IngestOutcome),
    /// `ditoxd` is not running or no socket path is configured (silent fallback).
    Unavailable,
    /// Payload was empty/whitespace and skipped without IPC.
    SkippedEmpty,
    /// `ditoxd` returned an error or I/O failed mid-call.
    Failed(String),
}

impl BridgeStatus {
    pub fn is_stored(&self) -> bool {
        matches!(self, Self::Ingested(out) if out.stored)
    }
}

/// Resolve the `ditoxd` socket path using the process environment:
/// `DITOX_SOCKET`, else `$XDG_RUNTIME_DIR/ditox/rpc.sock` (Unix) or
/// `%LOCALAPPDATA%\ditox\rpc.sock` (Windows).
pub fn socket_path() -> Option<PathBuf> {
    socket_path_from(&|name| std::env::var(name).ok().filter(|v| !v.is_empty()))
}

/// Pure socket path resolver (injectable environment for deterministic testing).
pub fn socket_path_from(env: &dyn Fn(&str) -> Option<String>) -> Option<PathBuf> {
    if let Some(explicit) = env("DITOX_SOCKET") {
        return Some(PathBuf::from(explicit));
    }
    // Keep tests using `VEIL_CLIPBOARD_MOCK` isolated from the developer's live `ditoxd`
    // unless `DITOX_SOCKET` was explicitly pointed at a test socket.
    if env("VEIL_CLIPBOARD_MOCK").is_some() {
        return None;
    }
    let runtime_dir = env("XDG_RUNTIME_DIR")
        .or_else(|| env("LOCALAPPDATA").filter(|_| cfg!(windows)))?;
    Some(PathBuf::from(runtime_dir).join("ditox").join("rpc.sock"))
}

/// Fast, non-blocking check for whether a `ditoxd` socket exists on disk.
pub fn is_available() -> bool {
    socket_path().is_some_and(|p| is_available_at(&p))
}

/// Fast check for whether Ditox (`ditoxd` or `ditox`) is installed or currently running.
pub fn is_installed() -> bool {
    crate::ocr::find_in_path("ditoxd") || crate::ocr::find_in_path("ditox") || is_available()
}

/// Check whether `path` exists (socket present).
pub fn is_available_at(path: &Path) -> bool {
    path.exists()
}

/// Build deduplicated, non-empty searchable text siblings from optional QR and OCR payloads.
///
/// QR payloads come first (typically concise URLs/codes), followed by OCR text if present
/// and distinct from the QR payload.
pub fn build_sibling_texts(qr: Option<&str>, ocr: Option<&str>) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(q) = qr.map(str::trim).filter(|s| !s.is_empty()) {
        out.push(q.to_string());
    }
    if let Some(o) = ocr.map(str::trim).filter(|s| !s.is_empty())
        && !out.iter().any(|existing| existing == o)
    {
        out.push(o.to_string());
    }
    out
}

/// Best-effort synchronous text sibling ingest into `ditoxd` with [`DEFAULT_TIMEOUT`].
pub fn ingest_text(text: &str) -> BridgeStatus {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return BridgeStatus::SkippedEmpty;
    }
    let Some(path) = socket_path() else {
        return BridgeStatus::Unavailable;
    };
    ingest_to_socket(&path, DitoxKind::Text, trimmed.as_bytes(), DEFAULT_TIMEOUT)
}

/// Best-effort synchronous image sibling ingest into `ditoxd` with [`DEFAULT_TIMEOUT`].
pub fn ingest_image(bytes: &[u8]) -> BridgeStatus {
    if bytes.is_empty() {
        return BridgeStatus::SkippedEmpty;
    }
    let Some(path) = socket_path() else {
        return BridgeStatus::Unavailable;
    };
    ingest_to_socket(&path, DitoxKind::Image, bytes, DEFAULT_TIMEOUT)
}

/// Fire-and-forget background text ingest into `ditoxd` (never blocks caller).
pub fn spawn_ingest_text(text: String) {
    if text.trim().is_empty() || !is_available() {
        return;
    }
    std::thread::spawn(move || {
        let _ = ingest_text(&text);
    });
}

/// Fire-and-forget background image ingest into `ditoxd` (never blocks caller).
pub fn spawn_ingest_image(bytes: Vec<u8>) {
    if bytes.is_empty() || !is_available() {
        return;
    }
    std::thread::spawn(move || {
        let _ = ingest_image(&bytes);
    });
}

/// Send one `clipboard.ingest` JSON-RPC 2.0 request to `path` with strict timeout.
pub fn ingest_to_socket(
    path: &Path,
    kind: DitoxKind,
    bytes: &[u8],
    timeout: Duration,
) -> BridgeStatus {
    if bytes.is_empty() {
        return BridgeStatus::SkippedEmpty;
    }
    let mut stream = match UnixStream::connect(path) {
        Ok(s) => s,
        Err(err) => {
            return match err.kind() {
                io::ErrorKind::NotFound
                | io::ErrorKind::ConnectionRefused
                | io::ErrorKind::PermissionDenied => BridgeStatus::Unavailable,
                _ => BridgeStatus::Failed(format!("ditox connect failed: {err}")),
            };
        }
    };
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));

    let data_b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
    let body = match serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "clipboard.ingest",
        "params": {
            "kind": kind.as_str(),
            "data": data_b64,
        }
    })) {
        Ok(b) => b,
        Err(err) => return BridgeStatus::Failed(format!("ditox serialize failed: {err}")),
    };

    if let Err(err) = write_frame(&mut stream, &body) {
        return BridgeStatus::Failed(format!("ditox write failed: {err}"));
    }

    let response = match read_frame(&mut stream) {
        Ok(Some(buf)) => buf,
        Ok(None) => return BridgeStatus::Failed("ditox closed connection before reply".into()),
        Err(err) => return BridgeStatus::Failed(format!("ditox read failed: {err}")),
    };

    parse_ingest_response(&response)
}

fn rpc_call_at(
    path: &Path,
    method: &str,
    params: serde_json::Value,
    timeout: Duration,
) -> Result<serde_json::Value, String> {
    let mut stream = UnixStream::connect(path)
        .map_err(|e| format!("ditox daemon unavailable ({}): {e}", path.display()))?;
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));

    let body = serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": method,
        "params": params,
    }))
    .map_err(|e| format!("ditox serialize failed: {e}"))?;

    write_frame(&mut stream, &body).map_err(|e| format!("ditox write failed: {e}"))?;
    let raw = read_frame(&mut stream)
        .map_err(|e| format!("ditox read failed: {e}"))?
        .ok_or_else(|| "ditox closed connection before reply".to_string())?;
    let resp: serde_json::Value =
        serde_json::from_slice(&raw).map_err(|e| format!("ditox invalid JSON: {e}"))?;
    if let Some(err) = resp.get("error").filter(|v| !v.is_null()) {
        let code = err.get("code").and_then(|c| c.as_i64()).unwrap_or(-32000);
        let msg = err
            .get("message")
            .and_then(|m| m.as_str())
            .unwrap_or("unknown rpc error");
        return Err(format!("ditox rpc error ({code}): {msg}"));
    }
    resp.get("result")
        .cloned()
        .ok_or_else(|| "ditox returned empty rpc result".to_string())
}

/// List recent image entries from the running `ditoxd` clipboard history.
pub fn list_recent_images(limit: u32) -> Result<Vec<DitoxImageEntry>, String> {
    let path = socket_path().ok_or_else(|| "ditox daemon socket unavailable".to_string())?;
    list_recent_images_at(&path, limit, IMAGE_FETCH_TIMEOUT)
}

pub fn list_recent_images_at(
    path: &Path,
    limit: u32,
    timeout: Duration,
) -> Result<Vec<DitoxImageEntry>, String> {
    #[derive(Deserialize)]
    struct ListResult {
        #[serde(default)]
        entries: Vec<DitoxImageEntry>,
    }
    let result = rpc_call_at(
        path,
        "entries.list",
        json!({
            "filter": "images",
            "limit": limit.clamp(1, 64),
            "compact": true,
        }),
        timeout,
    )?;
    serde_json::from_value::<ListResult>(result)
        .map(|r| r.entries)
        .map_err(|e| format!("ditox invalid entries list: {e}"))
}

fn decode_image_payload(result: serde_json::Value) -> Result<Vec<u8>, String> {
    #[derive(Deserialize)]
    struct ImageResult {
        data: String,
    }
    let payload: ImageResult = serde_json::from_value(result)
        .map_err(|e| format!("ditox invalid image payload: {e}"))?;
    base64::engine::general_purpose::STANDARD
        .decode(payload.data)
        .map_err(|e| format!("ditox base64 decode failed: {e}"))
}

/// Fetch PNG/JPEG thumbnail bytes for image `id` from `ditoxd`.
pub fn get_image_thumb(id: i64) -> Result<Vec<u8>, String> {
    let path = socket_path().ok_or_else(|| "ditox daemon socket unavailable".to_string())?;
    get_image_thumb_at(&path, id, IMAGE_FETCH_TIMEOUT)
}

pub fn get_image_thumb_at(path: &Path, id: i64, timeout: Duration) -> Result<Vec<u8>, String> {
    let result = rpc_call_at(path, "entries.get_thumb", json!({ "id": id }), timeout)?;
    decode_image_payload(result)
}

/// Fetch full-resolution image bytes for image `id` from `ditoxd`.
pub fn get_image_bytes(id: i64) -> Result<Vec<u8>, String> {
    let path = socket_path().ok_or_else(|| "ditox daemon socket unavailable".to_string())?;
    get_image_bytes_at(&path, id, IMAGE_FETCH_TIMEOUT)
}

pub fn get_image_bytes_at(path: &Path, id: i64, timeout: Duration) -> Result<Vec<u8>, String> {
    let result = rpc_call_at(path, "entries.get_image", json!({ "id": id }), timeout)?;
    decode_image_payload(result)
}

/// Push deduplicated QR and/or OCR text siblings to an explicit `ditoxd` socket path.
pub fn ingest_siblings_to_socket(
    path: &Path,
    qr: Option<&str>,
    ocr: Option<&str>,
    timeout: Duration,
) -> Vec<BridgeStatus> {
    build_sibling_texts(qr, ocr)
        .into_iter()
        .map(|text| ingest_to_socket(path, DitoxKind::Text, text.as_bytes(), timeout))
        .collect()
}

/// Encode a `Content-Length` framed JSON-RPC message matching `ditox-rpc::frame::encode`.
pub fn encode_frame(body: &[u8]) -> Vec<u8> {
    let mut out = format!("Content-Length: {}\r\n\r\n", body.len()).into_bytes();
    out.extend_from_slice(body);
    out
}

fn write_frame(writer: &mut impl Write, body: &[u8]) -> io::Result<()> {
    writer.write_all(&encode_frame(body))?;
    writer.flush()
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn header_end(bytes: &[u8]) -> Option<(usize, usize)> {
    let prefix = &bytes[..bytes.len().min(MAX_HEADER_BYTES)];
    match (find_bytes(prefix, b"\r\n\r\n"), find_bytes(prefix, b"\n\n")) {
        (Some(crlf), Some(lf)) if lf < crlf => Some((lf, 2)),
        (Some(crlf), _) => Some((crlf, 4)),
        (None, Some(lf)) => Some((lf, 2)),
        (None, None) => None,
    }
}

fn parse_content_length(header: &[u8]) -> Option<usize> {
    for line in header.split(|b| *b == b'\n') {
        let line = std::str::from_utf8(line).ok()?.trim();
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        if name.trim().eq_ignore_ascii_case("content-length") {
            return value.trim().parse().ok();
        }
    }
    None
}

/// Read one `Content-Length` framed body from `reader`.
pub fn read_frame(reader: &mut impl Read) -> io::Result<Option<Vec<u8>>> {
    let mut pending = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        if let Some((hdr_end, sep)) = header_end(&pending) {
            let body_len = parse_content_length(&pending[..hdr_end]).ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "missing Content-Length header")
            })?;
            if body_len > MAX_RESPONSE_BYTES {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "ditox response frame too large",
                ));
            }
            let body_start = hdr_end + sep;
            let total = body_start
                .checked_add(body_len)
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "frame length overflow"))?;
            if pending.len() >= total {
                return Ok(Some(pending[body_start..total].to_vec()));
            }
        } else if pending.len() >= MAX_HEADER_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "ditox response missing frame header",
            ));
        }

        let n = reader.read(&mut chunk)?;
        if n == 0 {
            if pending.iter().all(u8::is_ascii_whitespace) {
                return Ok(None);
            }
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "ditox connection closed mid-frame",
            ));
        }
        pending.extend_from_slice(&chunk[..n]);
    }
}

fn parse_ingest_response(body: &[u8]) -> BridgeStatus {
    #[derive(Deserialize)]
    struct RpcErrorBody {
        code: Option<i64>,
        message: Option<String>,
    }
    #[derive(Deserialize)]
    struct Envelope {
        #[serde(default)]
        result: Option<IngestOutcome>,
        #[serde(default)]
        error: Option<RpcErrorBody>,
    }

    match serde_json::from_slice::<Envelope>(body) {
        Ok(Envelope {
            error: Some(err), ..
        }) => BridgeStatus::Failed(format!(
            "ditox rpc error ({}): {}",
            err.code.unwrap_or(-32000),
            err.message.unwrap_or_else(|| "unknown error".into())
        )),
        Ok(Envelope {
            result: Some(outcome),
            ..
        }) => BridgeStatus::Ingested(outcome),
        Ok(Envelope {
            result: None,
            error: None,
        }) => BridgeStatus::Failed("ditox returned empty rpc result".into()),
        Err(err) => BridgeStatus::Failed(format!("ditox invalid json response: {err}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp_sock_path(label: &str) -> PathBuf {
        let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "veil-ditox-test-{label}-{}-{seq}.sock",
            std::process::id()
        ))
    }

    #[test]
    fn socket_path_resolution_matches_ditox_rpc_conventions() {
        let with_override = |k: &str| match k {
            "DITOX_SOCKET" => Some("/custom/ditox.sock".into()),
            "XDG_RUNTIME_DIR" => Some("/run/user/1000".into()),
            _ => None,
        };
        assert_eq!(
            socket_path_from(&with_override),
            Some(PathBuf::from("/custom/ditox.sock"))
        );

        let with_xdg = |k: &str| match k {
            "XDG_RUNTIME_DIR" => Some("/run/user/1000".into()),
            _ => None,
        };
        assert_eq!(
            socket_path_from(&with_xdg),
            Some(PathBuf::from("/run/user/1000/ditox/rpc.sock"))
        );

        // Mock clipboard isolates from real ditoxd unless DITOX_SOCKET is set.
        let with_mock_only = |k: &str| match k {
            "XDG_RUNTIME_DIR" => Some("/run/user/1000".into()),
            "VEIL_CLIPBOARD_MOCK" => Some("/tmp/mock".into()),
            _ => None,
        };
        assert_eq!(socket_path_from(&with_mock_only), None);

        let with_mock_and_explicit = |k: &str| match k {
            "DITOX_SOCKET" => Some("/tmp/test-ditox.sock".into()),
            "VEIL_CLIPBOARD_MOCK" => Some("/tmp/mock".into()),
            _ => None,
        };
        assert_eq!(
            socket_path_from(&with_mock_and_explicit),
            Some(PathBuf::from("/tmp/test-ditox.sock"))
        );
    }

    #[test]
    fn build_sibling_texts_trims_and_deduplicates() {
        assert!(build_sibling_texts(None, None).is_empty());
        assert!(build_sibling_texts(Some("   "), Some("\n\t")).is_empty());
        assert_eq!(
            build_sibling_texts(Some(" https://fabrials.com "), None),
            vec!["https://fabrials.com"]
        );
        assert_eq!(
            build_sibling_texts(Some("https://fabrials.com"), Some("https://fabrials.com\n")),
            vec!["https://fabrials.com"]
        );
        assert_eq!(
            build_sibling_texts(Some("https://fabrials.com"), Some("Invoice #42")),
            vec!["https://fabrials.com", "Invoice #42"]
        );
    }

    #[test]
    fn missing_socket_falls_back_silently_as_unavailable() {
        let missing = temp_sock_path("missing");
        let _ = std::fs::remove_file(&missing);
        let status = ingest_to_socket(&missing, DitoxKind::Text, b"hello", DEFAULT_TIMEOUT);
        assert_eq!(status, BridgeStatus::Unavailable);
        assert!(!is_available_at(&missing));
    }

    #[cfg(unix)]
    #[test]
    fn ingest_sends_wire_compatible_ditoxd_jsonrpc_frame_for_text_and_image() {
        use std::os::unix::net::UnixListener;

        let sock = temp_sock_path("wire");
        let _ = std::fs::remove_file(&sock);
        let listener = UnixListener::bind(&sock).unwrap();

        let server = std::thread::spawn(move || {
            let mut captured = Vec::new();
            for expected_id in [101i64, 102i64] {
                let (mut stream, _) = listener.accept().unwrap();
                let req_bytes = read_frame(&mut stream).unwrap().unwrap();
                let req: serde_json::Value = serde_json::from_slice(&req_bytes).unwrap();
                assert_eq!(req["jsonrpc"], "2.0");
                assert_eq!(req["method"], "clipboard.ingest");
                // ditoxd's Params::new strictly rejects any unexpected keys!
                let params = req["params"].as_object().unwrap();
                assert_eq!(params.len(), 2);
                assert!(params.contains_key("kind"));
                assert!(params.contains_key("data"));

                let kind = params["kind"].as_str().unwrap().to_string();
                let decoded = base64::engine::general_purpose::STANDARD
                    .decode(params["data"].as_str().unwrap())
                    .unwrap();
                captured.push((kind, decoded));

                let reply = serde_json::to_vec(&json!({
                    "jsonrpc": "2.0",
                    "id": req["id"],
                    "result": {
                        "stored": true,
                        "id": expected_id,
                        "reason": ""
                    }
                }))
                .unwrap();
                write_frame(&mut stream, &reply).unwrap();
            }
            captured
        });

        let text_status = ingest_to_socket(
            &sock,
            DitoxKind::Text,
            "https://veil.fabrials.com/demo".as_bytes(),
            Duration::from_secs(2),
        );
        assert_eq!(
            text_status,
            BridgeStatus::Ingested(IngestOutcome {
                stored: true,
                id: Some(101),
                reason: String::new(),
            })
        );
        assert!(text_status.is_stored());

        let fake_png = b"\x89PNG\r\n\x1a\nfake-image";
        let img_status =
            ingest_to_socket(&sock, DitoxKind::Image, fake_png, Duration::from_secs(2));
        assert_eq!(
            img_status,
            BridgeStatus::Ingested(IngestOutcome {
                stored: true,
                id: Some(102),
                reason: String::new(),
            })
        );

        let received = server.join().unwrap();
        assert_eq!(received.len(), 2);
        assert_eq!(received[0].0, "text");
        assert_eq!(received[0].1, b"https://veil.fabrials.com/demo");
        assert_eq!(received[1].0, "image");
        assert_eq!(received[1].1, fake_png);

        let _ = std::fs::remove_file(&sock);
    }

    #[cfg(unix)]
    #[test]
    fn ingest_handles_remote_rpc_error_and_stalled_peer_timeout() {
        use std::os::unix::net::UnixListener;

        // 1. Remote JSON-RPC error response
        let err_sock = temp_sock_path("rpc-err");
        let _ = std::fs::remove_file(&err_sock);
        let err_listener = UnixListener::bind(&err_sock).unwrap();
        let err_server = std::thread::spawn(move || {
            let (mut stream, _) = err_listener.accept().unwrap();
            let _ = read_frame(&mut stream).unwrap();
            let reply = serde_json::to_vec(&json!({
                "jsonrpc": "2.0",
                "id": 1,
                "error": { "code": -32602, "message": "invalid data" }
            }))
            .unwrap();
            write_frame(&mut stream, &reply).unwrap();
        });

        let status = ingest_to_socket(&err_sock, DitoxKind::Text, b"abc", Duration::from_secs(2));
        assert!(matches!(status, BridgeStatus::Failed(msg) if msg.contains("invalid data")));
        err_server.join().unwrap();
        let _ = std::fs::remove_file(&err_sock);

        // 2. Stalled server times out promptly without hanging
        let slow_sock = temp_sock_path("timeout");
        let _ = std::fs::remove_file(&slow_sock);
        let slow_listener = UnixListener::bind(&slow_sock).unwrap();
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        let slow_server = std::thread::spawn(move || {
            let (_stream, _) = slow_listener.accept().unwrap();
            let _ = rx.recv_timeout(Duration::from_secs(2));
        });

        let start = std::time::Instant::now();
        let timeout_status = ingest_to_socket(
            &slow_sock,
            DitoxKind::Text,
            b"abc",
            Duration::from_millis(80),
        );
        let elapsed = start.elapsed();
        let _ = tx.send(());
        slow_server.join().unwrap();
        let _ = std::fs::remove_file(&slow_sock);

        assert!(matches!(timeout_status, BridgeStatus::Failed(_)));
        assert!(
            elapsed < Duration::from_secs(1),
            "timed out too slowly: {elapsed:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn ingest_siblings_to_socket_pushes_distinct_qr_and_ocr_entries() {
        use std::os::unix::net::UnixListener;

        let sock = temp_sock_path("siblings");
        let _ = std::fs::remove_file(&sock);
        let listener = UnixListener::bind(&sock).unwrap();
        let server = std::thread::spawn(move || {
            let mut texts = Vec::new();
            for id in 1..=2 {
                let (mut stream, _) = listener.accept().unwrap();
                let req_bytes = read_frame(&mut stream).unwrap().unwrap();
                let req: serde_json::Value = serde_json::from_slice(&req_bytes).unwrap();
                let raw = base64::engine::general_purpose::STANDARD
                    .decode(req["params"]["data"].as_str().unwrap())
                    .unwrap();
                texts.push(String::from_utf8(raw).unwrap());
                let reply = serde_json::to_vec(&json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "result": { "stored": true, "id": id, "reason": "" }
                }))
                .unwrap();
                write_frame(&mut stream, &reply).unwrap();
            }
            texts
        });

        let outcomes = ingest_siblings_to_socket(
            &sock,
            Some("https://qr.example/123"),
            Some("Extracted OCR paragraph"),
            Duration::from_secs(2),
        );
        assert_eq!(outcomes.len(), 2);
        assert!(outcomes.iter().all(BridgeStatus::is_stored));
        assert_eq!(
            server.join().unwrap(),
            vec!["https://qr.example/123", "Extracted OCR paragraph"]
        );
        let _ = std::fs::remove_file(&sock);
    }

    #[cfg(unix)]
    #[test]
    fn list_images_and_fetch_thumb_and_full_bytes_over_ditox_rpc() {
        use std::os::unix::net::UnixListener;

        let sock = temp_sock_path("img-rpc");
        let _ = std::fs::remove_file(&sock);
        let listener = UnixListener::bind(&sock).unwrap();

        let thumb_b64 = base64::engine::general_purpose::STANDARD.encode(b"thumb-png");
        let full_b64 = base64::engine::general_purpose::STANDARD.encode(b"full-png-payload");
        let server = std::thread::spawn(move || {
            for step in 0..3 {
                let (mut stream, _) = listener.accept().unwrap();
                let req_bytes = read_frame(&mut stream).unwrap().unwrap();
                let req: serde_json::Value = serde_json::from_slice(&req_bytes).unwrap();
                let reply = match (step, req["method"].as_str()) {
                    (0, Some("entries.list")) => {
                        assert_eq!(req["params"]["filter"], "images");
                        json!({
                            "jsonrpc": "2.0",
                            "id": req["id"],
                            "result": {
                                "entries": [{
                                    "id": 42,
                                    "mime": "image/png",
                                    "image_width": 640,
                                    "image_height": 360,
                                    "source_app": "firefox",
                                    "favorite": true
                                }]
                            }
                        })
                    }
                    (1, Some("entries.get_thumb")) => {
                        assert_eq!(req["params"]["id"], 42);
                        json!({
                            "jsonrpc": "2.0",
                            "id": req["id"],
                            "result": { "mime": "image/png", "data": thumb_b64 }
                        })
                    }
                    (2, Some("entries.get_image")) => {
                        assert_eq!(req["params"]["id"], 42);
                        json!({
                            "jsonrpc": "2.0",
                            "id": req["id"],
                            "result": { "mime": "image/png", "data": full_b64 }
                        })
                    }
                    other => panic!("unexpected RPC call: {other:?}"),
                };
                let bytes = serde_json::to_vec(&reply).unwrap();
                write_frame(&mut stream, &bytes).unwrap();
            }
        });

        let entries = list_recent_images_at(&sock, 12, Duration::from_secs(2)).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].id, 42);
        assert_eq!(entries[0].width, Some(640));
        assert_eq!(entries[0].height, Some(360));
        assert_eq!(entries[0].source_app.as_deref(), Some("firefox"));
        assert!(entries[0].favorite);

        let thumb = get_image_thumb_at(&sock, 42, Duration::from_secs(2)).unwrap();
        assert_eq!(thumb, b"thumb-png");

        let full = get_image_bytes_at(&sock, 42, Duration::from_secs(2)).unwrap();
        assert_eq!(full, b"full-png-payload");

        server.join().unwrap();
        let _ = std::fs::remove_file(&sock);
    }
}
