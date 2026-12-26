//! The socket that finds the running editor.
//!
//! The editor runs as one process for each person, and that process listens on one local socket: a Unix socket on
//! macOS and Linux and a named pipe on Windows. A run of `ded` connects to the socket instead of starting another
//! process, sends the paths that it was given, and exits. The editor shows each path in the window whose folders
//! contain it, or opens the rest in a new window.
//!
//! A connection sends one [`Request`] as a line of JSON. `ded --wait` then waits on the connection for one byte,
//! which comes when the file's tab or its window closes. A connection that closes without the byte means that the
//! editor crashed.

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result};
use interprocess::local_socket::prelude::*;
use interprocess::local_socket::{ListenerOptions, Name, Stream};
use serde::{Deserialize, Serialize};

use crate::system::work;

/// The pause between two tries to connect to an editor that is starting.
const RETRY: Duration = Duration::from_millis(50);

/// The byte that the editor writes to a waiting connection once the request is done.
const DONE: u8 = b'\n';

/// The address of the person's editor. Its socket may be a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Address(String);

impl Address {
    /// Names the address that every run of `ded` by this person shares.
    ///
    /// The name includes a hash of the home folder, so that two people on one machine reach editors of their own.
    pub fn for_person(dir: &Path) -> Address {
        let home = std::env::home_dir().unwrap_or_default();
        let user = crate::system::storage::hash(home.as_os_str().as_encoded_bytes());
        Address::with_name(dir, &format!("ded-{user:016x}"))
    }

    /// Names the address `name` with its socket file in `dir` on a platform whose sockets are files.
    pub fn with_name(dir: &Path, name: &str) -> Address {
        match cfg!(windows) {
            true => Address(name.to_string()),
            false => Address(crate::workspace::paths::native(&dir.join(format!("{name}.sock")))),
        }
    }

    fn name(&self) -> std::io::Result<Name<'_>> {
        #[cfg(windows)]
        {
            use interprocess::local_socket::{GenericNamespaced, ToNsName as _};
            self.0.as_str().to_ns_name::<GenericNamespaced>()
        }
        #[cfg(not(windows))]
        {
            use interprocess::local_socket::{GenericFilePath, ToFsName as _};
            self.0.as_str().to_fs_name::<GenericFilePath>()
        }
    }

    /// Whether an editor listens at the address. The editor ignores a connection that sends nothing.
    pub fn answers(&self) -> bool {
        self.connect().is_some()
    }

    fn connect(&self) -> Option<Stream> {
        Stream::connect(self.name().ok()?).ok()
    }
}

/// A request to the editor.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Request {
    /// Shows the folders and files of `ded`, and opens a window of no folder for no paths.
    ///
    /// `here` is the folder that `ded` ran in at a terminal, where a new window's terminals start.
    Open {
        paths: Vec<PathBuf>,
        marks: String,
        #[serde(default)]
        here: Option<PathBuf>,
    },
    /// Opens a file and answers when its tab closes, for `ded --wait`.
    Wait(Sent),
}

impl Request {
    fn line(&self) -> Vec<u8> {
        let mut line = serde_json::to_vec(self).unwrap_or_default();
        line.push(b'\n');
        line
    }
}

/// A folder or file that a run of `ded` sent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sent {
    pub path: PathBuf,
    /// The marks that `ded` trimmed from the end of the path on its command line.
    pub marks: String,
}

/// A request from another run of `ded`.
pub enum Incoming {
    Open { paths: Vec<PathBuf>, marks: String, here: Option<PathBuf> },
    Wait(Sent, Waiter),
}

/// A run of `ded --wait` that waits until the tab of its file closes.
///
/// Dropping a waiter tells its run to end, so a window that closes ends every run that waits on the window.
pub struct Waiter {
    pub(crate) path: PathBuf,
    stream: Option<Stream>,
    /// Whether a tab of the file has been seen open.
    pub(crate) seen: bool,
}

impl Waiter {
    /// Makes a waiter of `path` with no run to answer.
    #[cfg(test)]
    pub(crate) fn unconnected(path: PathBuf) -> Waiter {
        Waiter { path, stream: None, seen: false }
    }
}

impl Drop for Waiter {
    fn drop(&mut self) {
        if let Some(stream) = &mut self.stream {
            let _ = stream.write_all(&[DONE]);
        }
    }
}

/// Sends `request` to the editor at `address` and returns the connection, or none where no editor answers.
pub fn send(address: &Address, request: &Request) -> Option<Stream> {
    let mut stream = address.connect()?;
    stream.write_all(&request.line()).ok()?;
    Some(stream)
}

/// Blocks until the editor lets the run on `stream` go, and fails where the editor ends without the byte.
pub fn waited(mut stream: Stream) -> Result<()> {
    let mut answer = Vec::new();
    match stream.read_to_end(&mut answer) {
        Ok(_) if answer == [DONE] => Ok(()),
        Ok(_) => anyhow::bail!("the window ended before the file's tab closed"),
        Err(why) => Err(why).context("waiting for the file's tab to close"),
    }
}

/// Calls `connect` until it gives a connection, for as long as `patience` lasts.
pub fn within<T>(patience: Duration, mut connect: impl FnMut() -> Option<T>) -> Option<T> {
    let deadline = Instant::now() + patience;
    loop {
        match connect() {
            Some(connected) => return Some(connected),
            None if Instant::now() < deadline => std::thread::sleep(RETRY),
            None => return None,
        }
    }
}

/// The socket that the editor listens on, and the requests that arrived on it.
pub struct Listener {
    address: Address,
    arrivals: Arc<Mutex<Vec<Incoming>>>,
    /// Whether the listener was dropped.
    stopped: Arc<AtomicBool>,
    /// The thread that accepts connections, and owns the socket until it ends.
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Listener {
    /// Listens at `address` off the frame and calls `arrived` after each request.
    ///
    /// It fails where another editor answers at the address. A socket file that nothing answers on is stale and is
    /// replaced. The editor connects first, so that two editors that start at once do not both listen.
    pub fn listen(address: Address, arrived: impl Fn() + Send + 'static) -> Result<Listener> {
        if address.connect().is_some() {
            anyhow::bail!("another editor listens at {}", address.0);
        }
        #[cfg(unix)]
        if let Some(folder) = Path::new(&address.0).parent() {
            std::fs::create_dir_all(folder)
                .with_context(|| format!("making {}", crate::workspace::FilePath::from(folder)))?;
        }
        let create = || ListenerOptions::new().name(address.name()?).create_sync();
        let listener = match create() {
            Err(why) if why.kind() == std::io::ErrorKind::AddrInUse => {
                // An editor that started at the same time may have bound the socket since the first look.
                if address.connect().is_some() {
                    anyhow::bail!("another editor listens at {}", address.0);
                }
                #[cfg(unix)]
                let _ = std::fs::remove_file(&address.0);
                create()
            }
            created => created,
        }
        .with_context(|| format!("listening at {}", address.0))?;
        let arrivals: Arc<Mutex<Vec<Incoming>>> = Arc::default();
        let stopped = Arc::new(AtomicBool::new(false));
        let (arriving, stopping) = (Arc::clone(&arrivals), Arc::clone(&stopped));
        let thread = std::thread::spawn(move || {
            for stream in listener.incoming() {
                if stopping.load(Ordering::Acquire) {
                    return;
                }
                let Ok(stream) = stream else { continue };
                if let Some(incoming) = read(stream) {
                    work::lock(&arriving).push(incoming);
                    arrived();
                }
            }
        });
        Ok(Listener { address, arrivals, stopped, thread: Some(thread) })
    }

    /// What arrived since the last call.
    pub fn take(&self) -> Vec<Incoming> {
        std::mem::take(&mut *work::lock(&self.arrivals))
    }
}

/// Reads the request on `stream`, giving up on one that takes longer than the editor waits for a person.
fn read(stream: Stream) -> Option<Incoming> {
    let _ = stream.set_recv_timeout(Some(crate::system::Limits::default().interactive));
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).ok()?;
    let stream = reader.into_inner();
    let _ = stream.set_recv_timeout(None);
    match serde_json::from_str(&line).ok()? {
        Request::Open { paths, marks, here } => Some(Incoming::Open { paths, marks, here }),
        Request::Wait(sent) => {
            let path = sent.path.clone();
            Some(Incoming::Wait(sent, Waiter { path, stream: Some(stream), seen: false }))
        }
    }
}

impl Drop for Listener {
    /// Wakes the thread with a connection of its own, and waits until the thread sees the stop and frees the name.
    ///
    /// The new build of a restart listens at the name once this drop returns.
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Release);
        // The connection stays open until the thread ends, since Windows drops one that closes before it is accepted.
        if let Some(_wake) = self.address.connect() {
            self.thread.take().map(std::thread::JoinHandle::join);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};

    use super::*;

    /// Names an address of the test's own in `/tmp`, because a test's folder may be too deep for a socket's path.
    fn address(name: &str) -> Address {
        Address::with_name(Path::new("/tmp"), &format!("ded-test-{}-{name}", std::process::id()))
    }

    fn arrived(listener: &Listener) -> Vec<Incoming> {
        let mut taken = Vec::new();
        crate::testing::soon(|| {
            taken.extend(listener.take());
            !taken.is_empty()
        });
        taken
    }

    /// Waits on `stream` off the test's thread, and gives what the wait ends with.
    fn waiting(stream: Stream) -> Receiver<Result<()>> {
        let (sender, ended) = channel();
        std::thread::spawn(move || sender.send(waited(stream)));
        ended
    }

    #[test]
    fn a_request_reads_back_as_itself() {
        let sent = Sent { path: PathBuf::from("/a/b"), marks: ".,".into() };
        let here = Some(PathBuf::from("/c"));
        let open = Request::Open { paths: vec![PathBuf::from("/a")], marks: String::new(), here };
        for request in [open, Request::Wait(sent)] {
            let line = request.line();
            assert_eq!(line.last(), Some(&b'\n'));
            assert_eq!(serde_json::from_slice::<Request>(&line).unwrap(), request);
        }
    }

    #[test]
    fn a_run_of_ded_reaches_the_editor_and_a_second_editor_does_not_listen() {
        let address = address("socket-open");
        assert!(
            send(&address, &Request::Open { paths: Vec::new(), marks: String::new(), here: None })
                .is_none()
        );
        let listener = Listener::listen(address.clone(), || {}).unwrap();
        assert!(Listener::listen(address.clone(), || {}).is_err(), "one editor listens");
        let paths = vec![PathBuf::from("/a/b")];
        send(&address, &Request::Open { paths: paths.clone(), marks: "!".into(), here: None })
            .unwrap();
        match &arrived(&listener)[..] {
            [Incoming::Open { paths: got, marks, .. }] => {
                assert_eq!((got, marks.as_str()), (&paths, "!"))
            }
            _ => panic!("one request should have arrived"),
        }
    }

    #[test]
    fn a_stale_socket_is_replaced_and_a_dropped_listener_frees_the_address() {
        let address = address("socket-stale");
        drop(Listener::listen(address.clone(), || {}).unwrap());
        let listener = Listener::listen(address.clone(), || {}).unwrap();
        send(&address, &Request::Open { paths: Vec::new(), marks: String::new(), here: None })
            .unwrap();
        assert_eq!(arrived(&listener).len(), 1);
    }

    #[test]
    fn a_run_that_waits_ends_once_its_waiter_drops_and_fails_where_the_editor_ends() {
        let address = address("socket-wait");
        let listener = Listener::listen(address.clone(), || {}).unwrap();
        let sent = Sent { path: PathBuf::from("/a/COMMIT_EDITMSG"), marks: String::new() };
        let ended = waiting(send(&address, &Request::Wait(sent.clone())).unwrap());
        let mut incoming = arrived(&listener);
        let Some(Incoming::Wait(got, waiter)) = incoming.pop() else {
            panic!("a wait should arrive")
        };
        assert_eq!(got, sent);
        assert!(matches!(
            ended.recv_timeout(Duration::from_millis(100)),
            Err(RecvTimeoutError::Timeout)
        ));
        drop(waiter);
        assert!(ended.recv_timeout(Duration::from_secs(60)).unwrap().is_ok());
        let ended = waiting(send(&address, &Request::Wait(sent)).unwrap());
        let mut incoming = arrived(&listener);
        let Some(Incoming::Wait(_, mut waiter)) = incoming.pop() else {
            panic!("a wait should arrive")
        };
        // A crash closes the connection without the byte.
        drop(waiter.stream.take());
        assert!(ended.recv_timeout(Duration::from_secs(60)).unwrap().is_err());
    }
}
