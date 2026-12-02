//! The offer to trust a document that names images on the web.
//!
//! A link of the toast trusts the file or the folder of the workspace that the file is in. The saved state keeps each
//! answer, so that the answer applies in every window and after a restart.

use std::path::Path;

use crate::system::preferences::{Grant, Preference, Trusted};
use crate::window::Shared;
use crate::workspace::FilePath;

/// The start of the id of the link that trusts one file.
const FILE: &str = "trust file ";

/// The start of the id of the link that trusts a folder.
const FOLDER: &str = "trust folder ";

/// The id of the link that stops the offer in every window.
const QUIET: &str = "trust quiet";

impl Shared {
    /// The files and folders trusted to fetch from the web.
    pub(crate) fn trust(&self) -> &Trusted {
        &self.settings.store.state().trust
    }

    /// Offers to trust the file at `path` in `folder`.
    ///
    /// The toast says `blocked`, which names what the document does not show. Each file is offered once.
    pub(crate) fn offer_trust(&mut self, path: &str, folder: &Path, blocked: &str) {
        let state = self.settings.store.state();
        if !self.images.offers.offers(path, &state.trust, state.suppress.trust_web) {
            return;
        }
        let action = |label: String, id: String| ui::Action { label, id };
        let actions = vec![
            action("Allow file".into(), format!("{FILE}{path}")),
            action(
                format!("Allow `{}/`", folder_name(folder)),
                format!("{FOLDER}{}", FilePath::from(folder)),
            ),
            action("Don't ask".into(), QUIET.into()),
        ];
        self.toasts.push_warning(blocked.into(), actions);
    }

    /// Trusts what the link `id` of an offer names, and does nothing for the id of any other link.
    pub(crate) fn trusted(&mut self, id: &str) {
        if let Some(path) = id.strip_prefix(FILE) {
            self.trust_file(path);
        } else if let Some(folder) = id.strip_prefix(FOLDER) {
            self.trust_folder(Path::new(folder));
        } else if id == QUIET {
            self.settings.store.change(Preference::SuppressTrustWeb);
            // Every offer still shown says the same, so "Don't ask" takes them all back.
            self.toasts.take_back_action(QUIET);
        }
    }

    /// Trusts the file at `path` in every window.
    pub(crate) fn trust_file(&mut self, path: &str) {
        self.settings.store.change(Preference::TrustFile(path.into()));
    }

    /// Trusts `folder` and the files in it in every window.
    pub(crate) fn trust_folder(&mut self, folder: &Path) {
        self.settings.store.change(Preference::TrustFolder(folder.into()));
    }

    /// Revokes the trust that the file at `path` has.
    pub(crate) fn forget_trust(&mut self, path: &str) {
        let forget = match self.trust().trusted_by(path) {
            Some(Grant::File) => Preference::ForgetFile(path.into()),
            Some(Grant::Folder(folder)) => Preference::ForgetFolder(folder),
            None => return,
        };
        self.settings.store.change(forget);
    }
}

/// The name that a toast or a command gives `folder`.
pub(crate) fn folder_name(folder: &Path) -> String {
    folder.file_name().map_or_else(
        || FilePath::from(&*folder).to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}
