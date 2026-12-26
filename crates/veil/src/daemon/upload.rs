//! Uploading a capture, for its link to be copied.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use chrono::Local;
use veil_core::{Config, Document};
use veil_ipc::Response;
use veil_platform::upload::{Content, server_name, upload};

use super::actions::{Rendered, name_of};
use super::{Daemon, Notice, lock};

impl Daemon {
    /// Upload `document`, copy its link and return it, or what to answer when there is none. The
    /// image itself is copied before, for it not to be lost when that goes wrong.
    pub fn upload(
        self: &Arc<Self>,
        document: &Document,
        config: &Config,
        is_own: bool,
    ) -> Result<String, Response> {
        let failed = |reason| self.failed(is_own, "Upload failed", reason);
        let capture = Rendered::new(document, config, &self.clipboard).map_err(failed)?;
        let bytes = capture.encode(capture.format).map_err(failed)?;
        let named = config.next_save_path(&veil_platform::folders(), Local::now(), capture.format);
        let (kept, since) = {
            let _turn = self.clipboard.turn();
            let kept = capture.copy_or_save();
            (kept, self.clipboard.watch(Some(&self.last_call)))
        };

        let stop = self.last_call.part();
        let notice = |title: &str, detail: &str| {
            let notice = Notice::new(title, detail).own(is_own);
            notice.image(Some(Arc::clone(&capture.image)))
        };
        let server = server_name(&config.upload).unwrap_or("the server");
        // Until there is something else to show.
        let _telling = self.tell_under_way(notice("Uploading…", server), &stop);
        let content = Content {
            name: &name_of(&named),
            mime: capture.format.mime(),
            bytes: &bytes,
        };
        let sent = upload(&config.upload, &content, &stop);
        let err = match sent {
            Ok(link) => {
                if self.clipboard.copy_link(&since, &link) {
                    self.show_notice(notice("Uploaded, link copied", &link));
                } else {
                    self.show_notice(notice("Uploaded", &link).link(&link));
                }
                return Ok(link);
            }
            Err(err) => err,
        };
        let is_newest = since.is_newest();
        let is_copied = kept.problem.is_none() && is_newest;
        let kept = match kept.problem {
            Some(problem) => problem,
            None if is_newest => "The image is in the clipboard".into(),
            // It is nowhere any more, and what is there now is not for Veil to replace.
            None => match capture.save(None).or_else(|_| capture.save_elsewhere(None)) {
                Ok(path) => {
                    let name = name_of(&path);
                    *lock(&self.last_saved) = Some(path);
                    format!("The image is in {name}")
                }
                Err(also) => format!("Could not save it either: {also}"),
            },
        };
        // Somebody called it off, and not only because Veil leaves.
        let is_leaving = self.leaving.load(Ordering::SeqCst);
        if stop.is_called_off() && (is_copied || !is_leaving) {
            if !is_copied {
                self.show_notice(notice("Not uploaded", &kept));
            }
            return Err(Response::Cancelled);
        }
        Err(failed(format!("{err}. {kept}")))
    }
}
