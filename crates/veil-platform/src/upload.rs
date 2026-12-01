//! Opt-in HTTP/S3 upload port (`Ctrl+U`, disabled by default).
//! Uses `curl` (no heavy HTTP/TLS stack in the binary) and reads optional auth
//! credentials strictly from an environment variable (`auth_header_env`).

use std::io::Write;
use std::process::{Command, Stdio};

use veil_core::UploadConfig;

use crate::PlatformError;

pub trait UploadPort {
    fn upload(
        &self,
        filename: &str,
        mime: &str,
        bytes: &[u8],
    ) -> Result<String, PlatformError>;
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
