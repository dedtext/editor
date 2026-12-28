//! The searches of a text's find, run off the frame.

use std::sync::Arc;

use ui::code::{FindRequests, FindResults, Found, ReplaceAll, Search};

use crate::system::work::Work;

/// The runs of what one view's find requests, and the results that arrived.
#[derive(Default)]
pub(crate) struct FindRuns {
    search: Option<(Arc<Search>, Work<Found>)>,
    replace_all: Option<(Arc<ReplaceAll>, Work<ropey::Rope>)>,
    results: FindResults,
}

impl FindRuns {
    /// Receives what has arrived and gives the results for the next frame of the find.
    pub(crate) fn poll(&mut self) -> FindResults {
        if let Some((request, work)) = &mut self.search
            && let Some(found) = work.take().pop()
        {
            self.results.search = Some((request.clone(), found));
            self.search = None;
        }
        if let Some((request, work)) = &mut self.replace_all {
            let text = work.take().pop();
            if text.is_some() || work.outcome().is_some() {
                self.results.replace_all = Some((request.clone(), text));
                self.replace_all = None;
            }
        }
        self.results.clone()
    }

    /// Starts what `requests` adds, and cancels and forgets what it no longer has.
    pub(crate) fn run(&mut self, ctx: &egui::Context, requests: FindRequests) {
        let FindRequests { search, replace_all } = requests;
        reconcile(&mut self.search, &mut self.results.search, search, |request| {
            Work::start(ctx, None, move |job| {
                job.send(request.run(|| job.cancelled()));
                Ok(())
            })
        });
        reconcile(&mut self.replace_all, &mut self.results.replace_all, replace_all, |request| {
            Work::start(ctx, None, move |job| {
                if let Some(text) = request.run(|| job.cancelled()) {
                    job.send(text);
                }
                Ok(())
            })
        });
    }
}

/// Starts `request` unless it runs or has its result.
///
/// The run and the result of any other request are dropped.
fn reconcile<A, W, T>(
    running: &mut Option<(Arc<A>, W)>,
    result: &mut Option<(Arc<A>, T)>,
    request: Option<Arc<A>>,
    start: impl FnOnce(Arc<A>) -> W,
) {
    let requested = |other: &Arc<A>| request.as_ref().is_some_and(|r| Arc::ptr_eq(r, other));
    running.take_if(|(other, _)| !requested(other));
    result.take_if(|(other, _)| !requested(other));
    if let Some(request) = request.filter(|_| running.is_none() && result.is_none()) {
        *running = Some((request.clone(), start(request)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_runs_once_and_its_run_or_result_is_dropped_once_it_is_not_requested() {
        let (first, second) = (Arc::new("first"), Arc::new("second"));
        let (mut running, mut result, mut starts) = (None, None::<(Arc<&str>, ())>, 0);
        let mut frame = |running: &mut Option<_>, result: &mut Option<_>, request| {
            reconcile(running, result, request, |_| starts += 1);
            starts
        };
        assert_eq!(frame(&mut running, &mut result, Some(first.clone())), 1);
        assert_eq!(frame(&mut running, &mut result, Some(first.clone())), 1, "it still runs");
        (running, result) = (None, Some((first.clone(), ())));
        assert_eq!(frame(&mut running, &mut result, Some(first)), 1, "it has its result");
        assert_eq!(frame(&mut running, &mut result, Some(second.clone())), 2);
        assert!(result.is_none() && running.as_ref().is_some_and(|(r, _)| Arc::ptr_eq(r, &second)));
        assert_eq!(frame(&mut running, &mut result, None), 2);
        assert!(running.is_none() && result.is_none());
    }
}
