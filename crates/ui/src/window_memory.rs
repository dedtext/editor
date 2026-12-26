//! The entries of egui memory that each window stores, so that a window's close can remove them.

use std::any::TypeId;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use egui::util::IdTypeMap;
use egui::{Context, Id, ViewportId};

/// Removes the entry of one type under an id.
type Remove = fn(&mut IdTypeMap, Id);

/// The entries that one viewport stored.
type Stored = HashMap<(Id, TypeId), Remove>;

/// The entries that each viewport stored.
#[derive(Clone, Default)]
struct Entries(Arc<Mutex<HashMap<ViewportId, Stored>>>);

impl Entries {
    /// Locks the entries even after a thread panicked while holding the lock.
    fn lock(&self) -> MutexGuard<'_, HashMap<ViewportId, Stored>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Names the registry in egui memory.
fn registry() -> Id {
    Id::unique("ui::window_memory")
}

/// Records that the window that draws now stored a `T` under `id`.
pub(crate) fn record<T: 'static>(ctx: &Context, id: Id) {
    let viewport = ctx.viewport_id();
    let entries = ctx.data_mut(|d| d.get_temp_mut_or_default::<Entries>(registry()).clone());
    let mut entries = entries.lock();
    entries
        .entry(viewport)
        .or_default()
        .entry((id, TypeId::of::<T>()))
        .or_insert(|d, id| d.remove::<T>(id));
}

pub(crate) fn store<T: Clone + Send + Sync + 'static>(ctx: &Context, id: Id, value: T) {
    record::<T>(ctx, id);
    ctx.data_mut(|d| d.insert_temp(id, value));
}

/// Stores `value` under `id`, or removes the `T` there. The entry outlasts the window.
pub(crate) fn put<T: Clone + Send + Sync + 'static>(ctx: &Context, id: Id, value: Option<T>) {
    ctx.data_mut(|d| match value {
        Some(value) => _ = d.insert_temp(id, value),
        None => d.remove::<T>(id),
    });
}

/// Removes every entry that the window of `viewport` stored.
pub fn forget_window(ctx: &Context, viewport: ViewportId) {
    let Some(entries) = ctx.data(|d| d.get_temp::<Entries>(registry())) else { return };
    let gone = entries.lock().remove(&viewport);
    if let Some(gone) = gone {
        ctx.data_mut(|d| gone.into_iter().for_each(|((id, _), remove)| remove(d, id)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{fixtures::WINDOW, testing};

    #[test]
    fn forgetting_a_window_removes_what_it_stored_and_leaves_the_other_window() {
        let ctx = Context::default();
        let (first, second) = (ViewportId::ROOT, ViewportId::from_hash_of("second"));
        let (a, b) = (Id::unique("a"), Id::unique("b"));
        let store = |viewport: ViewportId, id: Id| {
            let input = testing::input_in(viewport, WINDOW, Vec::new());
            let _ = ctx.run_ui(input, |ui| store(ui.ctx(), id, 7_u32));
        };
        store(first, a);
        store(second, b);
        forget_window(&ctx, second);
        assert_eq!(ctx.data(|d| d.get_temp::<u32>(a)), Some(7));
        assert_eq!(ctx.data(|d| d.get_temp::<u32>(b)), None);
    }

    #[test]
    fn state_under_a_window_id_moves_with_the_window_to_another_viewport() {
        let ctx = Context::default();
        let (first, second) = (ViewportId::ROOT, ViewportId::from_hash_of("second"));
        let pass = |viewport: ViewportId, salt: u64, run: &dyn Fn(&Context)| {
            let input = testing::input_in(viewport, WINDOW, Vec::new());
            let _ = ctx.run_ui(input, |ui| {
                crate::set_window_salt(ui.ctx(), salt);
                run(ui.ctx());
            });
        };
        pass(second, 2, &|ctx| {
            let id = crate::window_id(ctx, "s");
            ctx.data_mut(|d| d.insert_temp(id, 7_u32));
        });
        pass(first, 1, &|ctx| {
            let id = crate::window_id(ctx, "s");
            assert_eq!(ctx.data(|d| d.get_temp::<u32>(id)), None);
        });
        pass(first, 2, &|ctx| {
            let id = crate::window_id(ctx, "s");
            assert_eq!(ctx.data(|d| d.get_temp::<u32>(id)), Some(7));
        });
    }
}
