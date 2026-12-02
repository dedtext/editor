//! The death of a launchd daemon such as `fseventsd`.

use std::ffi::{CStr, c_char};

type Port = u32;

const RIGHT_RECEIVE: u32 = 1;
const NOTIFY_DEAD_NAME: i32 = 0o110;
const MAKE_SEND_ONCE: u32 = 21;
#[cfg(test)]
const MAKE_SEND: u32 = 20;
const RECEIVE_MESSAGE: i32 = 2;

unsafe extern "C" {
    static bootstrap_port: Port;
    static mach_task_self_: Port;
    fn bootstrap_look_up(bootstrap: Port, name: *const c_char, service: *mut Port) -> i32;
    fn mach_port_allocate(task: Port, right: u32, name: *mut Port) -> i32;
    fn mach_port_request_notification(
        task: Port,
        name: Port,
        id: i32,
        sync: u32,
        notify: Port,
        disposition: u32,
        previous: *mut Port,
    ) -> i32;
    fn mach_msg(
        message: *mut u8,
        options: i32,
        send_size: u32,
        receive_size: u32,
        receive_port: Port,
        timeout: u32,
        notify: Port,
    ) -> i32;
    #[cfg(test)]
    fn mach_port_insert_right(task: Port, name: Port, right: Port, disposition: u32) -> i32;
    #[cfg(test)]
    fn mach_port_mod_refs(task: Port, name: Port, right: u32, delta: i32) -> i32;
}

/// Calls `died` on its own thread once the launchd daemon `service` dies.
pub fn on_daemon_death(service: &CStr, died: impl FnOnce() + Send + 'static) -> Result<(), String> {
    let mut port = 0;
    // SAFETY: `bootstrap_port` is set before `main`, `service` is a C string, and `port` is a place for a port name.
    let code = unsafe { bootstrap_look_up(bootstrap_port, service.as_ptr(), &mut port) };
    if code != 0 {
        return Err(format!("Could not find {}, error {code:#x}", service.to_string_lossy()));
    }
    on_death(port, died)
}

/// Calls `died` on its own thread once the receive right of `port` is destroyed.
///
/// The send right is kept, so that its name is not reused while the thread waits.
pub fn on_death(port: Port, died: impl FnOnce() + Send + 'static) -> Result<(), String> {
    let (mut notify, mut previous) = (0, 0);
    // SAFETY: the task's own port is set before `main`, and `notify` and `previous` are places for port names.
    let code = unsafe {
        let task = mach_task_self_;
        match mach_port_allocate(task, RIGHT_RECEIVE, &mut notify) {
            0 => mach_port_request_notification(
                task, port, NOTIFY_DEAD_NAME, 0, notify, MAKE_SEND_ONCE, &mut previous,
            ),
            code => code,
        }
    };
    if code != 0 {
        return Err(format!("Could not ask for a port's death, error {code:#x}"));
    }
    let waiting = std::thread::Builder::new().name("daemon death".into()).spawn(move || {
        // The notification is a header, a record of its format and the dead name, with room for a trailer.
        let mut message = [0_u64; 32];
        let size = std::mem::size_of_val(&message) as u32;
        // SAFETY: `message` is writable for `size` bytes, aligned for a header, and only `notify` is received on.
        _ = unsafe {
            mach_msg(message.as_mut_ptr().cast(), RECEIVE_MESSAGE, 0, size, notify, 0, 0)
        };
        died();
    });
    waiting.map(drop).map_err(|why| why.to_string())
}

/// A port that a test owns.
#[cfg(test)]
pub struct Owned(pub Port);

#[cfg(test)]
impl Owned {
    /// A new port with one send right.
    pub fn new() -> Self {
        let mut port = 0;
        // SAFETY: `port` is a place for a port name, and the right that it names is inserted in this task.
        unsafe {
            mach_port_allocate(mach_task_self_, RIGHT_RECEIVE, &mut port);
            mach_port_insert_right(mach_task_self_, port, port, MAKE_SEND);
        }
        Owned(port)
    }

    /// Destroys the receive right as a daemon's death does.
    pub fn kill(self) {
        // SAFETY: the receive right is this port's own, and nothing else uses it.
        unsafe { mach_port_mod_refs(mach_task_self_, self.0, RIGHT_RECEIVE, -1) };
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    #[cfg(target_os = "macos")]
    #[test]
    fn a_port_whose_receive_right_is_destroyed_calls_back_once_as_a_dead_daemon() {
        let port = crate::system::fsevents::Owned::new();
        let (died, deaths) = std::sync::mpsc::channel();
        crate::system::fsevents::on_death(port.0, move || died.send(()).unwrap()).unwrap();
        assert!(deaths.recv_timeout(Duration::from_millis(200)).is_err());
        port.kill();
        deaths.recv_timeout(Duration::from_secs(60)).expect("a call once the port died");
        assert!(deaths.recv_timeout(Duration::from_millis(200)).is_err());
    }
}
