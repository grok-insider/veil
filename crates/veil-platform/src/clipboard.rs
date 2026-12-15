//! Cross-platform clipboard writer & reader (Wayland `wl-copy`/`wl-paste` on Linux,
//! native Win32 Clipboard `PNG` + `CF_DIB` + `CF_UNICODETEXT` on Windows).
//!
//! Respects `VEIL_CLIPBOARD_MOCK=<file>` on all platforms so tests never touch
//! the user's real clipboard.

use std::fs;

use crate::PlatformError;

/// Write arbitrary bytes with `mime` (e.g. `image/png` or `text/plain;charset=utf-8`)
/// to the system clipboard.
pub fn copy_bytes(mime: &str, bytes: &[u8]) -> Result<(), PlatformError> {
    if let Some(mock_path) = std::env::var_os("VEIL_CLIPBOARD_MOCK").filter(|s| !s.is_empty()) {
        fs::write(&mock_path, bytes)
            .map_err(|e| PlatformError::Clipboard(format!("mock write failed: {e}")))?;
        return Ok(());
    }

    #[cfg(target_os = "windows")]
    {
        win32_clip::copy_bytes(mime, bytes)
    }
    #[cfg(not(target_os = "windows"))]
    {
        wayland_clip::copy_bytes(mime, bytes)
    }
}

pub fn copy_text(text: &str) -> Result<(), PlatformError> {
    copy_bytes("text/plain;charset=utf-8", text.as_bytes())
}

/// Write an already-encoded PNG alongside its source RGBA8 pixels to the clipboard.
///
/// On Windows this writes both the registered `"PNG"` format and universal `CF_DIB`
/// directly from `rgba`, completely eliminating the redundant PNG->RGBA decode pass.
pub fn copy_png_with_rgba(
    png_bytes: &[u8],
    width: u32,
    height: u32,
    rgba: &[u8],
) -> Result<(), PlatformError> {
    if let Some(mock_path) = std::env::var_os("VEIL_CLIPBOARD_MOCK").filter(|s| !s.is_empty()) {
        fs::write(&mock_path, png_bytes)
            .map_err(|e| PlatformError::Clipboard(format!("mock write failed: {e}")))?;
        return Ok(());
    }

    #[cfg(target_os = "windows")]
    {
        win32_clip::copy_png_with_rgba(png_bytes, width, height, rgba)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (width, height, rgba);
        wayland_clip::copy_bytes("image/png", png_bytes)
    }
}

/// Write an already-encoded PNG alongside its source RGBA8 pixels to the clipboard,
/// and optionally push a searchable text sibling (OCR text or decoded QR payload)
/// to a running `ditoxd` daemon without overwriting the clipboard's image payload.
///
/// When `VEIL_CLIPBOARD_MOCK=<file>` is set, writes the PNG bytes to `<file>` and
/// any non-empty sibling text to `<file>.sibling.txt`, and still notifies `DITOX_SOCKET`
/// if explicitly configured. Falls back silently if `ditoxd` is not running.
pub fn copy_png_with_text_sibling(
    png_bytes: &[u8],
    width: u32,
    height: u32,
    rgba: &[u8],
    sibling_text: Option<&str>,
) -> Result<(), PlatformError> {
    copy_png_with_rgba(png_bytes, width, height, rgba)?;
    if let Some(text) = sibling_text.map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(mock_path) = std::env::var_os("VEIL_CLIPBOARD_MOCK").filter(|s| !s.is_empty()) {
            let mut sib = mock_path;
            sib.push(".sibling.txt");
            fs::write(&sib, text.as_bytes()).map_err(|e| {
                PlatformError::Clipboard(format!("mock sibling write failed: {e}"))
            })?;
        }
        // Best-effort, short-timeout JSON-RPC ingest into ditoxd; silent no-op if unavailable.
        let _ = crate::ditox_bridge::ingest_text(text);
    }
    Ok(())
}

/// Read PNG image bytes from the system clipboard.
/// Respects `VEIL_CLIPBOARD_MOCK=<file>` for deterministic tests.
pub fn read_png() -> Result<Vec<u8>, PlatformError> {
    if let Some(mock_path) = std::env::var_os("VEIL_CLIPBOARD_MOCK").filter(|s| !s.is_empty()) {
        return fs::read(&mock_path)
            .map_err(|e| PlatformError::Clipboard(format!("mock read failed: {e}")));
    }

    #[cfg(target_os = "windows")]
    {
        win32_clip::read_png()
    }
    #[cfg(not(target_os = "windows"))]
    {
        wayland_clip::read_png()
    }
}

/// Read PNG image bytes from the clipboard, also normalizing JPEG/WebP images into PNG.
pub fn read_image_png() -> Result<Vec<u8>, PlatformError> {
    if let Ok(png) = read_png() {
        return Ok(png);
    }
    #[cfg(not(target_os = "windows"))]
    if std::env::var_os("VEIL_CLIPBOARD_MOCK")
        .filter(|s| !s.is_empty())
        .is_none()
    {
        for mime in ["image/webp", "image/jpeg"] {
            if let Ok(raw) = wayland_clip::read_mime(mime)
                && let Ok(img) = image::load_from_memory(&raw)
            {
                let mut png = Vec::new();
                if img
                    .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
                    .is_ok()
                {
                    return Ok(png);
                }
            }
        }
    }
    read_png()
}

#[cfg(not(target_os = "windows"))]
mod wayland_clip {
    use std::io::Write;
    use std::process::{Command, Stdio};

    use crate::PlatformError;

    pub fn copy_bytes(mime: &str, bytes: &[u8]) -> Result<(), PlatformError> {
        let mut child = Command::new("wl-copy")
            .arg("--type")
            .arg(mime)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| PlatformError::Clipboard(format!("failed to spawn wl-copy: {e}")))?;

        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(bytes)
                .map_err(|e| PlatformError::Clipboard(format!("failed writing to wl-copy: {e}")))?;
        }

        let status = child
            .wait()
            .map_err(|e| PlatformError::Clipboard(format!("wl-copy wait failed: {e}")))?;
        if !status.success() {
            return Err(PlatformError::Clipboard(format!(
                "wl-copy exited with status {status}"
            )));
        }
        Ok(())
    }

    pub fn read_mime(mime: &str) -> Result<Vec<u8>, PlatformError> {
        let output = Command::new("wl-paste")
            .arg("--no-newline")
            .arg("--type")
            .arg(mime)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .map_err(|e| PlatformError::Clipboard(format!("failed to spawn wl-paste: {e}")))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(PlatformError::Clipboard(format!(
                "clipboard has no {mime} payload ({})",
                stderr.trim()
            )));
        }
        if output.stdout.is_empty() {
            return Err(PlatformError::Clipboard(format!("clipboard {mime} is empty")));
        }
        Ok(output.stdout)
    }

    pub fn read_png() -> Result<Vec<u8>, PlatformError> {
        read_mime("image/png")
    }
}

/// Exact byte length of a 32-bit `CF_DIB` (`BITMAPINFOHEADER` + BGRA) payload for `width x height`.
pub fn dib_byte_len(width: u32, height: u32) -> Result<usize, PlatformError> {
    const HEADER_LEN: usize = 40;
    let pixels = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4))
        .ok_or_else(|| PlatformError::Clipboard("DIB dimensions overflow".into()))?;
    HEADER_LEN
        .checked_add(pixels)
        .ok_or_else(|| PlatformError::Clipboard("DIB size overflow".into()))
}

/// Write RGBA8 pixels into a pre-allocated 32-bit bottom-up Win32 `CF_DIB` slice
/// (`out.len() >= dib_byte_len(width, height)`), using auto-vectorized 4-byte chunk swizzles.
pub fn write_rgba_to_dib(
    width: u32,
    height: u32,
    rgba: &[u8],
    out: &mut [u8],
) -> Result<(), PlatformError> {
    const HEADER_LEN: usize = 40;
    let total = dib_byte_len(width, height)?;
    let expected = total - HEADER_LEN;
    if width == 0 || height == 0 || rgba.len() < expected || out.len() < total {
        return Err(PlatformError::Clipboard("invalid RGBA buffer for DIB".into()));
    }
    out[0..HEADER_LEN].fill(0);
    out[0..4].copy_from_slice(&(HEADER_LEN as u32).to_le_bytes()); // biSize
    out[4..8].copy_from_slice(&(width as i32).to_le_bytes()); // biWidth
    out[8..12].copy_from_slice(&(height as i32).to_le_bytes()); // biHeight (positive = bottom-up)
    out[12..14].copy_from_slice(&1u16.to_le_bytes()); // biPlanes
    out[14..16].copy_from_slice(&32u16.to_le_bytes()); // biBitCount
    // biCompression = BI_RGB (0) already zeroed
    out[20..24].copy_from_slice(&(expected as u32).to_le_bytes()); // biSizeImage

    let row_bytes = (width as usize) * 4;
    let dst_pixels = &mut out[HEADER_LEN..total];
    for dst_y in 0..height as usize {
        let src_y = (height as usize) - 1 - dst_y;
        let srow = &rgba[src_y * row_bytes..(src_y + 1) * row_bytes];
        let drow = &mut dst_pixels[dst_y * row_bytes..(dst_y + 1) * row_bytes];
        for (s, d) in srow
            .as_chunks::<4>()
            .0
            .iter()
            .zip(drow.as_chunks_mut::<4>().0.iter_mut())
        {
            d[0] = s[2]; // B
            d[1] = s[1]; // G
            d[2] = s[0]; // R
            d[3] = s[3]; // A
        }
    }
    Ok(())
}

/// Encode RGBA8 pixels into a standard 32-bit bottom-up Win32 `CF_DIB` (`BITMAPINFOHEADER` + BGRA)
/// using a pre-allocated buffer and auto-vectorized 4-byte chunk swizzles (zero per-byte `push`).
pub fn rgba_to_dib(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, PlatformError> {
    let total = dib_byte_len(width, height)?;
    let mut out = vec![0u8; total];
    write_rgba_to_dib(width, height, rgba, &mut out)?;
    Ok(out)
}

/// Decode a 24-bit or 32-bit `CF_DIB` (`BI_RGB` or `BI_BITFIELDS`) payload into upright `(width, height, rgba)`.
pub fn dib_to_rgba(dib: &[u8]) -> Result<(u32, u32, Vec<u8>), PlatformError> {
    if dib.len() < 40 {
        return Err(PlatformError::Clipboard("CF_DIB header too short".into()));
    }
    let bi_size = u32::from_le_bytes([dib[0], dib[1], dib[2], dib[3]]) as usize;
    let width = i32::from_le_bytes([dib[4], dib[5], dib[6], dib[7]]);
    let raw_height = i32::from_le_bytes([dib[8], dib[9], dib[10], dib[11]]);
    let bit_count = u16::from_le_bytes([dib[14], dib[15]]);
    let compression = u32::from_le_bytes([dib[16], dib[17], dib[18], dib[19]]);
    let clr_used = u32::from_le_bytes([dib[32], dib[33], dib[34], dib[35]]) as usize;

    if bi_size < 40 || width <= 0 || raw_height == 0 {
        return Err(PlatformError::Clipboard("invalid CF_DIB geometry".into()));
    }
    let w = width as u32;
    let top_down = raw_height < 0;
    let h = raw_height.unsigned_abs();
    // For BITMAPINFOHEADER (40 bytes) with BI_BITFIELDS (3), 12 bytes of channel masks follow.
    let mask_bytes = if bi_size == 40 && compression == 3 {
        12
    } else {
        0
    };
    let pixel_offset = bi_size + mask_bytes + clr_used * 4;
    if pixel_offset > dib.len() {
        return Err(PlatformError::Clipboard("CF_DIB pixel offset out of range".into()));
    }
    let src = &dib[pixel_offset..];
    let mut rgba = vec![0u8; (w as usize) * (h as usize) * 4];

    match bit_count {
        32 => {
            let stride = (w as usize) * 4;
            if src.len() < stride * (h as usize) {
                return Err(PlatformError::Clipboard("truncated 32-bit CF_DIB".into()));
            }
            for dst_y in 0..h as usize {
                let src_y = if top_down { dst_y } else { (h as usize) - 1 - dst_y };
                let srow = &src[src_y * stride..(src_y + 1) * stride];
                let drow = &mut rgba[dst_y * stride..(dst_y + 1) * stride];
                for (s, d) in srow
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(drow.as_chunks_mut::<4>().0.iter_mut())
                {
                    d[0] = s[2];
                    d[1] = s[1];
                    d[2] = s[0];
                    d[3] = 255;
                }
            }
            Ok((w, h, rgba))
        }
        24 => {
            let stride = ((w as usize) * 3).div_ceil(4) * 4;
            if src.len() < stride * (h as usize) {
                return Err(PlatformError::Clipboard("truncated 24-bit CF_DIB".into()));
            }
            for dst_y in 0..h as usize {
                let src_y = if top_down { dst_y } else { (h as usize) - 1 - dst_y };
                let srow = &src[src_y * stride..(src_y + 1) * stride];
                let drow = &mut rgba[dst_y * (w as usize) * 4..(dst_y + 1) * (w as usize) * 4];
                for x in 0..w as usize {
                    drow[x * 4] = srow[x * 3 + 2];
                    drow[x * 4 + 1] = srow[x * 3 + 1];
                    drow[x * 4 + 2] = srow[x * 3];
                    drow[x * 4 + 3] = 255;
                }
            }
            Ok((w, h, rgba))
        }
        other => Err(PlatformError::Clipboard(format!(
            "unsupported CF_DIB bit depth: {other}"
        ))),
    }
}

#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
mod win32_clip {
    use std::io::Cursor;
    use std::ptr::{copy_nonoverlapping, null_mut};
    use std::sync::OnceLock;
    use std::time::Duration;

    use windows_sys::Win32::Foundation::GlobalFree;
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable,
        OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
    };
    use windows_sys::Win32::System::Memory::{
        GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
    };
    use windows_sys::Win32::System::Ole::{CF_DIB, CF_UNICODETEXT};

    use super::{dib_byte_len, dib_to_rgba, write_rgba_to_dib};
    use crate::PlatformError;

    struct ClipboardGuard;

    impl ClipboardGuard {
        fn open() -> Result<Self, PlatformError> {
            for _ in 0..10 {
                if unsafe { OpenClipboard(null_mut()) } != 0 {
                    return Ok(Self);
                }
                std::thread::sleep(Duration::from_millis(12));
            }
            Err(PlatformError::Clipboard(
                "failed to open Win32 clipboard (locked by another app)".into(),
            ))
        }
    }

    impl Drop for ClipboardGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseClipboard();
            }
        }
    }

    fn png_clipboard_format() -> u32 {
        static FMT: OnceLock<u32> = OnceLock::new();
        *FMT.get_or_init(|| {
            const PNG_WIDE: [u16; 4] = [b'P' as u16, b'N' as u16, b'G' as u16, 0];
            unsafe { RegisterClipboardFormatW(PNG_WIDE.as_ptr()) }
        })
    }

    fn set_global_bytes(format: u32, data: &[u8]) -> Result<(), PlatformError> {
        let hmem = unsafe { GlobalAlloc(GMEM_MOVEABLE, data.len()) };
        if hmem.is_null() {
            return Err(PlatformError::Clipboard("GlobalAlloc failed".into()));
        }
        let ptr = unsafe { GlobalLock(hmem) };
        if ptr.is_null() {
            unsafe { GlobalFree(hmem) };
            return Err(PlatformError::Clipboard("GlobalLock failed".into()));
        }
        unsafe {
            copy_nonoverlapping(data.as_ptr(), ptr.cast::<u8>(), data.len());
            GlobalUnlock(hmem);
            if SetClipboardData(format, hmem).is_null() {
                GlobalFree(hmem);
                return Err(PlatformError::Clipboard("SetClipboardData failed".into()));
            }
        }
        Ok(())
    }

    /// Swizzle RGBA8 -> bottom-up 32-bit `CF_DIB` directly into the Win32 `HGLOBAL`
    /// clipboard buffer (eliminating both the intermediate `Vec<u8>` and the second memcpy).
    fn set_global_dib(width: u32, height: u32, rgba: &[u8]) -> Result<(), PlatformError> {
        let total = dib_byte_len(width, height)?;
        let hmem = unsafe { GlobalAlloc(GMEM_MOVEABLE, total) };
        if hmem.is_null() {
            return Err(PlatformError::Clipboard("GlobalAlloc failed".into()));
        }
        let ptr = unsafe { GlobalLock(hmem) };
        if ptr.is_null() {
            unsafe { GlobalFree(hmem) };
            return Err(PlatformError::Clipboard("GlobalLock failed".into()));
        }
        let dst = unsafe { std::slice::from_raw_parts_mut(ptr.cast::<u8>(), total) };
        let res = write_rgba_to_dib(width, height, rgba, dst);
        unsafe {
            GlobalUnlock(hmem);
            if res.is_err() {
                GlobalFree(hmem);
                return res;
            }
            if SetClipboardData(u32::from(CF_DIB), hmem).is_null() {
                GlobalFree(hmem);
                return Err(PlatformError::Clipboard("SetClipboardData failed".into()));
            }
        }
        Ok(())
    }

    fn read_global_bytes(format: u32) -> Option<Vec<u8>> {
        if unsafe { IsClipboardFormatAvailable(format) } == 0 {
            return None;
        }
        let handle = unsafe { GetClipboardData(format) };
        if handle.is_null() {
            return None;
        }
        let size = unsafe { GlobalSize(handle) };
        if size == 0 {
            return None;
        }
        let ptr = unsafe { GlobalLock(handle) };
        if ptr.is_null() {
            return None;
        }
        let slice = unsafe { std::slice::from_raw_parts(ptr.cast::<u8>(), size) };
        let out = slice.to_vec();
        unsafe { GlobalUnlock(handle) };
        Some(out)
    }

    pub fn copy_png_with_rgba(
        png_bytes: &[u8],
        width: u32,
        height: u32,
        rgba: &[u8],
    ) -> Result<(), PlatformError> {
        let _guard = ClipboardGuard::open()?;
        if unsafe { EmptyClipboard() } == 0 {
            return Err(PlatformError::Clipboard("EmptyClipboard failed".into()));
        }
        let png_fmt = png_clipboard_format();
        if png_fmt != 0 {
            let _ = set_global_bytes(png_fmt, png_bytes);
        }
        set_global_dib(width, height, rgba)?;
        Ok(())
    }

    pub fn copy_bytes(mime: &str, bytes: &[u8]) -> Result<(), PlatformError> {
        let _guard = ClipboardGuard::open()?;
        if unsafe { EmptyClipboard() } == 0 {
            return Err(PlatformError::Clipboard("EmptyClipboard failed".into()));
        }

        if mime.starts_with("text/") {
            let text = std::str::from_utf8(bytes)
                .map_err(|e| PlatformError::Clipboard(format!("invalid UTF-8 text: {e}")))?;
            let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
            let raw = unsafe {
                std::slice::from_raw_parts(wide.as_ptr().cast::<u8>(), wide.len() * 2)
            };
            return set_global_bytes(u32::from(CF_UNICODETEXT), raw);
        }

        if mime == "image/png" {
            let png_fmt = png_clipboard_format();
            if png_fmt != 0 {
                let _ = set_global_bytes(png_fmt, bytes);
            }
            // Also write universal CF_DIB so legacy Win32 apps (Paint, Word, Explorer) paste cleanly.
            if let Ok(img) = image::load_from_memory(bytes) {
                let rgba = img.to_rgba8();
                let (w, h) = rgba.dimensions();
                if set_global_dib(w, h, rgba.as_raw()).is_ok() {
                    return Ok(());
                }
            }
            if png_fmt != 0 {
                return Ok(());
            }
            return Err(PlatformError::Clipboard(
                "failed encoding PNG/DIB for clipboard".into(),
            ));
        }

        Err(PlatformError::Clipboard(format!(
            "unsupported Windows clipboard MIME type: {mime}"
        )))
    }

    pub fn read_png() -> Result<Vec<u8>, PlatformError> {
        let _guard = ClipboardGuard::open()?;
        let png_fmt = png_clipboard_format();
        if png_fmt != 0
            && let Some(bytes) = read_global_bytes(png_fmt)
            && !bytes.is_empty()
        {
            return Ok(bytes);
        }
        if let Some(dib) = read_global_bytes(u32::from(CF_DIB)) {
            let (w, h, rgba) = dib_to_rgba(&dib)?;
            let img = image::RgbaImage::from_raw(w, h, rgba)
                .ok_or_else(|| PlatformError::Clipboard("invalid DIB image buffer".into()))?;
            let mut png = Vec::new();
            img.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
                .map_err(|e| PlatformError::Clipboard(format!("PNG encode failed: {e}")))?;
            return Ok(png);
        }
        Err(PlatformError::Clipboard(
            "clipboard has no PNG or DIB image".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    static MOCK_ENV_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    #[allow(unsafe_code)]
    fn mock_clipboard_writes_exact_bytes() {
        let _guard = MOCK_ENV_LOCK.lock().unwrap();
        let tmp = std::env::temp_dir().join(format!("veil-clip-mock-{}", std::process::id()));
        let _ = fs::remove_file(&tmp);
        // SAFETY: serialized via MOCK_ENV_LOCK across clipboard tests.
        unsafe { std::env::set_var("VEIL_CLIPBOARD_MOCK", &tmp) };
        copy_text("#9CC4FF").unwrap();
        let got = fs::read_to_string(&tmp).unwrap();
        assert_eq!(got, "#9CC4FF");
        let _ = fs::remove_file(&tmp);
        unsafe { std::env::remove_var("VEIL_CLIPBOARD_MOCK") };
    }

    #[test]
    #[allow(unsafe_code)]
    fn mock_clipboard_png_with_sibling_writes_image_and_sibling_text() {
        let _guard = MOCK_ENV_LOCK.lock().unwrap();
        let tmp = std::env::temp_dir().join(format!("veil-clip-sib-{}", std::process::id()));
        let mut sib = tmp.clone().into_os_string();
        sib.push(".sibling.txt");
        let _ = fs::remove_file(&tmp);
        let _ = fs::remove_file(&sib);

        // SAFETY: serialized via MOCK_ENV_LOCK across clipboard tests.
        unsafe {
            std::env::set_var("VEIL_CLIPBOARD_MOCK", &tmp);
            std::env::remove_var("DITOX_SOCKET");
        }
        let png = b"\x89PNG\r\n\x1a\nfake";
        let rgba = [255u8; 4];
        copy_png_with_text_sibling(png, 1, 1, &rgba, Some("  QR: https://fabrials.com  "))
            .unwrap();

        assert_eq!(fs::read(&tmp).unwrap(), png);
        assert_eq!(fs::read_to_string(&sib).unwrap(), "QR: https://fabrials.com");

        let _ = fs::remove_file(&tmp);
        let _ = fs::remove_file(&sib);
        unsafe { std::env::remove_var("VEIL_CLIPBOARD_MOCK") };
    }

    #[test]
    fn dib_roundtrip_preserves_rgb_pixels_and_orientation() {
        let rgba = vec![
            229, 72, 77, 255, // top-left Garnet
            156, 196, 255, 255, // top-right Stormlight
            61, 188, 128, 255, // bottom-left Verdigris
            245, 166, 35, 255, // bottom-right Amber
        ];
        let dib = rgba_to_dib(2, 2, &rgba).unwrap();
        let (w, h, decoded) = dib_to_rgba(&dib).unwrap();
        assert_eq!((w, h), (2, 2));
        assert_eq!(decoded, rgba);
    }
}
