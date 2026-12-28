//! The pages of a file that a view reads off the frame as they come into view.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use crate::system::work::Work;

/// The pages read so far by their index.
pub(crate) struct PageCache<T> {
    pages: HashMap<u64, T>,
    /// The pages in the order that they were last drawn.
    drawn: Vec<u64>,
    /// The pages whose file or text changed since they were read.
    stale: HashSet<u64>,
    /// The reads of the pages drawn but not yet read.
    reads: HashMap<u64, Work<T>>,
    /// The count of pages that are kept besides any more in view.
    capacity: usize,
    /// Why the last read failed.
    pub(crate) failed: Option<String>,
    ctx: egui::Context,
}

impl<T: Send + 'static> PageCache<T> {
    pub(crate) fn new(ctx: &egui::Context, capacity: usize) -> PageCache<T> {
        let (pages, reads) = (HashMap::new(), HashMap::new());
        let (drawn, stale) = (Vec::new(), HashSet::new());
        PageCache { pages, drawn, stale, reads, capacity, failed: None, ctx: ctx.clone() }
    }

    /// Marks the pages from page `from` on to be read again once in view.
    pub(crate) fn refresh(&mut self, from: u64) {
        self.reads.retain(|&at, _| at < from);
        self.stale.extend(self.pages.keys().filter(|&&at| at >= from));
    }

    /// Receives the reads that ended and starts the reads of `in_view`.
    pub(crate) fn prepare<R>(
        &mut self,
        in_view: Range<u64>,
        read: impl Fn(u64) -> R,
        mut receive: impl FnMut(&T),
    ) where
        R: FnOnce() -> Result<T, String> + Send + 'static,
    {
        let (pages, stale, failed) = (&mut self.pages, &mut self.stale, &mut self.failed);
        let capacity = self.capacity.max((in_view.end.saturating_sub(in_view.start)) as usize);
        self.reads.retain(|&at, work| {
            if let Some(page) = work.take().pop() {
                receive(&page);
                stale.remove(&at);
                pages.insert(at, page);
            } else if let Some(outcome) = work.outcome() {
                *failed = Some(outcome.why());
            } else {
                return in_view.contains(&at);
            }
            false
        });
        for at in in_view {
            self.drawn.retain(|&d| d != at);
            self.drawn.push(at);
            let unread = self.stale.contains(&at) || !self.pages.contains_key(&at);
            if unread && !self.reads.contains_key(&at) {
                let read = read(at);
                let work = Work::start(&self.ctx, None, move |job| {
                    job.send(read()?);
                    Ok(())
                });
                self.reads.insert(at, work);
            }
        }
        while self.drawn.len() > capacity {
            let at = self.drawn.remove(0);
            self.pages.remove(&at);
            self.stale.remove(&at);
        }
    }

    pub(crate) fn get(&self, at: u64) -> Option<&T> {
        self.pages.get(&at)
    }
}
