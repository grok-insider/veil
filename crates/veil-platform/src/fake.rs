//! Programs made up for a test.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use crate::programs::Run;

/// A program that does what a script says, gone at the end of the test.
pub struct Fake(PathBuf);

impl Fake {
    pub fn new(script: &str) -> Self {
        static MADE: AtomicU32 = AtomicU32::new(0);
        let number = MADE.fetch_add(1, Ordering::Relaxed);
        let name = format!("veil-fake-{}-{number}", std::process::id());
        let path = std::env::temp_dir().join(name);
        // Not written from here: a program cannot be started while someone has it open to write,
        // as the children other tests start at that moment would.
        Run::new("sh")
            .args([
                OsStr::new("-c"),
                OsStr::new("cat >\"$0\" && chmod 700 \"$0\""),
            ])
            .arg(&path)
            .input(format!("#!/bin/sh\n{script}\n").into_bytes())
            .output()
            .unwrap();
        Self(path)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl AsRef<OsStr> for Fake {
    fn as_ref(&self) -> &OsStr {
        self.0.as_os_str()
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}
