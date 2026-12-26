//! The tools as they were at the end of a capture, for the next one to begin with.

use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use veil_core::{Config, ToolChoices};
use veil_export::save_atomic;
use veil_platform::cache_folder;

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct LastTools {
    /// What the configuration gave to begin with. Once it gives something else, that is what a
    /// person wants to see.
    given: ToolChoices,
    left: ToolChoices,
}

impl LastTools {
    pub fn new(config: &Config, left: ToolChoices) -> Self {
        Self {
            given: ToolChoices::from_config(config),
            left,
        }
    }

    /// What a capture with `config` begins with, unless that is what `config` says itself.
    pub fn with(self, config: &Config) -> Option<ToolChoices> {
        let wanted =
            config.capture.remember_tools && self.given == ToolChoices::from_config(config);
        wanted.then_some(self.left)
    }

    pub fn load() -> Option<Self> {
        let text = fs::read_to_string(file()).ok()?;
        serde_json::from_str(&text).ok()
    }

    /// It is no loss when that cannot be done.
    pub fn save(&self) {
        if let Ok(text) = serde_json::to_vec(self) {
            let _ = save_atomic(&file(), &text);
        }
    }
}

fn file() -> PathBuf {
    cache_folder().join("last-tools.json")
}

#[cfg(test)]
mod tests {
    use veil_core::{Rgba8, Tool};

    use super::*;

    #[test]
    fn the_configuration_counts_once_it_says_something_else() {
        let mut config = Config::default();
        let left = ToolChoices {
            active: Tool::Arrow,
            color: Rgba8::rgb(1, 2, 3),
            stroke_width: 7.3,
            ..ToolChoices::from_config(&config)
        };
        let text = serde_json::to_string(&LastTools::new(&config, left)).unwrap();
        let last: LastTools = serde_json::from_str(&text).unwrap();
        assert_eq!(last.with(&config), Some(left));

        config.capture.remember_tools = false;
        assert_eq!(last.with(&config), None);
        config.capture.remember_tools = true;
        config.appearance.default_color = "#00FF00".into();
        assert_eq!(last.with(&config), None);
    }
}
