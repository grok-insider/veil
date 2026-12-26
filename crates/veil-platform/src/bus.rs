//! What Veil asks of the rest of the desktop over the session bus.

use std::collections::HashMap;
use std::time::Duration;

use zbus::blocking::connection::Builder;
use zbus::zvariant::Value;

/// How long the desktop has to answer.
const LIMIT: Duration = Duration::from_secs(2);

/// Show a notification of the desktop's own, for when Veil cannot draw one.
pub fn notify(title: &str, text: &str) -> zbus::Result<()> {
    const NOTIFICATIONS: &str = "org.freedesktop.Notifications";
    const AS_LONG_AS_USUAL: i32 = -1;
    let actions: &[&str] = &[];
    let hints = HashMap::<&str, Value<'_>>::new();
    // Name, number of the one it takes the place of, icon and so on.
    let notice = (
        "Veil",
        0u32,
        "",
        title,
        without_markup(text),
        actions,
        hints,
        AS_LONG_AS_USUAL,
    );
    let bus = Builder::session()?.method_timeout(LIMIT).build()?;
    bus.call_method(
        Some(NOTIFICATIONS),
        "/org/freedesktop/Notifications",
        Some(NOTIFICATIONS),
        "Notify",
        &notice,
    )?;
    Ok(())
}

/// Have the file manager show the file at `uri` in its folder.
pub fn show_file(uri: &str) -> zbus::Result<()> {
    const FILES: &str = "org.freedesktop.FileManager1";
    let bus = Builder::session()?.method_timeout(LIMIT).build()?;
    bus.call_method(
        Some(FILES),
        "/org/freedesktop/FileManager1",
        Some(FILES),
        "ShowItems",
        &([uri].as_slice(), ""),
    )?;
    Ok(())
}

/// The text of a notification may be read as markup.
fn without_markup(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_is_never_read_as_markup() {
        assert_eq!(
            without_markup("a < b && <i>c</i>"),
            "a &lt; b &amp;&amp; &lt;i&gt;c&lt;/i&gt;"
        );
    }
}
