use std::time::Duration;

/// Duration and byte size limits for editor operations.
#[derive(Clone, Copy)]
pub struct Limits {
    /// The duration of a single frame at 60Hz (e.g. 16ms).
    pub frame: Duration,
    /// The time that background work may take before it counts as stuck, such as reading a file or asking git for its status.
    pub background: Duration,
    /// The time that a person waits for an action before the wait counts as long, such as a rename or a shell's command.
    pub interactive: Duration,
    /// The time that a slow program may take to answer before the editor no longer expects an answer soon.
    pub unresponsive: Duration,
    /// The time to wait for a save, such as for a file to be formatted or for a closing window to write its state.
    ///
    /// A closing window also waits this long for the commands of its terminals to end.
    pub save: Duration,
    /// The time that a job runs before its progress or partial results show, so that a quick job does not flicker.
    pub quiet: Duration,
    /// The longest that a view may lag behind the work that it shows.
    pub refresh: Duration,
    /// The most files and folders that a walk finds before it leaves the other folders unopened.
    pub walk_paths: usize,
    /// The most files that Go to File searches synchronously.
    pub frame_files: usize,
    /// The most rows of a tree that are built on the frame.
    pub frame_rows: usize,
    /// The most bytes of a text that one frame reads whole, such as a terminal's output or a file's semantic tokens.
    pub frame_bytes: usize,
    /// The max size in bytes of a text file that is compared with git's index and piped to `git blame`.
    pub diff_size: usize,
    /// The most bytes of texts that are read at once to compare every changed file of a repository.
    pub diff_budget: usize,
    /// The most bytes of one message to or from another program, such as a language server's reply or a web image.
    pub message_size: usize,
    /// The most bytes of text that one copy puts on the clipboard.
    pub copy_size: usize,
    /// The most bytes of images that the windows keep for their tabs and for each terminal.
    pub image_budget: usize,
    /// The most bytes of each language's caches that the editor builds again, such as Python's results of cells.
    pub disk_budget: u64,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            frame: Duration::from_millis(16),
            background: Duration::from_secs(15),
            interactive: Duration::from_secs(5),
            unresponsive: Duration::from_secs(60),
            save: Duration::from_secs(2),
            quiet: Duration::from_millis(750),
            refresh: Duration::from_millis(200),
            walk_paths: 500_000,
            frame_files: 200_000,
            frame_rows: 2000,
            frame_bytes: 256 << 10,
            diff_size: 2 << 20,
            diff_budget: 64 << 20,
            message_size: 128 << 20,
            copy_size: 64 << 20,
            image_budget: 256 << 20,
            disk_budget: 4 << 30,
        }
    }
}
