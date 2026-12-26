//! A pty that fails to start on a platform without ptys.

use std::process::Command;

use crate::system::work;

/// Whether a new build can go on reading a shell of this one.
pub(crate) const OUTLIVES_RESTART: bool = false;

/// Whether this system has ptys.
pub(crate) fn available() -> bool {
    false
}

/// A message from the job of a pty to the frame.
#[allow(dead_code, reason = "only a pty of Unix sends these")]
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Output {
    Started(u32),
    Bytes(Vec<u8>),
    Exited(Option<i32>),
}

/// The size of a pty in cells, and of a cell in pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Size {
    pub(crate) cols: u16,
    pub(crate) rows: u16,
    pub(crate) cell: (u16, u16),
}

/// The processes of a group and the time that they have spent on the processor.
#[allow(dead_code, reason = "only a pty of Unix reads these")]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Usage {
    pub(crate) ids: Vec<u32>,
    pub(crate) processor: std::time::Duration,
}

/// A pty, which cannot exist here.
pub(crate) enum Pty {}

impl Pty {
    pub(crate) fn start(_: &egui::Context, _: Command, _: Size) -> Result<Pty, String> {
        Err("Terminals need a Unix pty.".into())
    }

    pub(crate) fn wake_for(&self, _: work::Waker) {
        match *self {}
    }

    pub(crate) fn take(&mut self) -> Vec<Output> {
        match *self {}
    }

    pub(crate) fn failure(&self) -> Option<String> {
        match *self {}
    }

    pub(crate) fn write(&self, _: Vec<u8>) {
        match *self {}
    }

    pub(crate) fn resize(&self, _: Size) {
        match *self {}
    }

    pub(crate) fn foreground(&self) -> Option<u32> {
        match *self {}
    }

    pub(crate) fn name(_: u32) -> Option<String> {
        None
    }

    pub(crate) fn arguments(_: u32) -> Option<Vec<String>> {
        None
    }

    pub(crate) fn usage(_: u32) -> Option<Usage> {
        None
    }

    pub(crate) fn group_size(&self, _: u32) -> Option<usize> {
        match *self {}
    }

    pub(crate) fn terminate(_: u32) {}

    pub(crate) fn stop(&mut self) {
        match *self {}
    }
}
