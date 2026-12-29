//! The search for the programs of a file's tools, or for a shell.

use std::path::{Path, PathBuf};

use super::Kind;
use crate::system::work::{self, Work};

/// A search of the disk for the programs of a file's tools, or for shells where no kind is given.
#[derive(Default)]
pub(crate) struct ProgramSearch {
    /// The kind and the folder of the tools, and their programs.
    query: Option<(Option<Kind>, PathBuf, Vec<String>)>,
    work: Option<Work<Vec<Option<PathBuf>>>>,
    files: Option<Vec<Option<PathBuf>>>,
}

impl ProgramSearch {
    /// Finds off the frame the file that runs each of `programs`.
    pub(crate) fn files(
        &mut self,
        ctx: &egui::Context,
        (kind, folder): (Option<Kind>, &Path),
        programs: Vec<String>,
    ) -> Option<&[Option<PathBuf>]> {
        let query = (kind, folder.to_path_buf(), programs);
        if self.query.as_ref() != Some(&query) {
            let (kind, folder, programs) = query.clone();
            let work = Work::start(ctx, None, move |job| {
                let path = crate::system::search_path::path();
                let file = |program: &String| match kind {
                    Some(kind) => kind.file_of(&folder, program, path.as_deref()),
                    None => crate::system::shells::find(program),
                };
                _ = job.send(programs.iter().map(file).collect());
                Ok(())
            });
            (self.query, self.work, self.files) = (Some(query), Some(work), None);
        } else if let Some(files) = work::poll(&mut self.work).0.pop() {
            self.files = Some(files);
        }
        self.files.as_deref()
    }

    /// Reads the result of the last search that ended.
    pub(crate) fn found(&self) -> Option<&[Option<PathBuf>]> {
        self.files.as_deref()
    }
}
