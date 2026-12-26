//! For the tests that only mean something with the real programs.

use crate::ocr::find_in_path;

/// Whether these programs are here, for a test that cannot do without them. It fails where
/// `VEIL_REQUIRE_TOOLS` is set, so that nobody takes a test that was left out for one that passed.
pub fn has(programs: &[&str]) -> bool {
    let missing: Vec<_> = programs
        .iter()
        .filter(|program| !find_in_path(program))
        .collect();
    let needed = std::env::var_os("VEIL_REQUIRE_TOOLS").is_some();
    assert!(missing.is_empty() || !needed, "{missing:?} not installed");
    missing.is_empty()
}
