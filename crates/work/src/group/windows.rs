//! The Job Objects that end processes with their descendants.

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::CommandExt;
use std::process::{Child, Command, ExitStatus};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use windows_sys::Win32::Foundation::{
    DUPLICATE_SAME_ACCESS, DuplicateHandle, FALSE, HANDLE, STILL_ACTIVE,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_BREAKAWAY_OK,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectBasicAccountingInformation,
    JobObjectExtendedLimitInformation, QueryInformationJobObject, SetInformationJobObject,
    TerminateJobObject,
};
use windows_sys::Win32::System::Threading::{
    CREATE_BREAKAWAY_FROM_JOB, CREATE_NO_WINDOW, GetCurrentProcess, GetExitCodeProcess,
    TerminateProcess,
};

/// The exit code of a process that a group ends.
const ENDED: u32 = 1;

/// The job of the editor and every process that it starts.
///
/// The job ends them all once its handle closes. A process that [`spawn_detached`] starts breaks away from it.
static CONTAINER: OnceLock<Option<OwnedHandle>> = OnceLock::new();

/// A child and the descendants that it starts.
///
/// Clones are equal and share one handle. The handle closes when the last clone drops.
#[derive(Clone, Debug)]
pub(crate) struct Group(Arc<Ends>);

#[derive(Debug)]
enum Ends {
    /// A job of the child's own. The job contains each descendant that starts after the child joins the job.
    Job(OwnedHandle),
    /// The child alone, when the job of the editor does not let the child join a nested job.
    Process(OwnedHandle),
}

impl PartialEq for Group {
    fn eq(&self, other: &Group) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Group {
    /// Whether any process of the group is still alive.
    pub(crate) fn alive(&self) -> bool {
        match &*self.0 {
            Ends::Job(job) => job_processes(job) > 0,
            Ends::Process(process) => {
                let mut code = 0;
                // SAFETY: the handle is open for as long as `process` lives, and `code` is a valid place to write.
                let read = unsafe { GetExitCodeProcess(process.as_raw_handle(), &mut code) };
                read != FALSE && code == STILL_ACTIVE as u32
            }
        }
    }

    /// Ends the group at once, because Windows has no signal for a process without a console.
    pub(crate) fn interrupt(&self) {
        self.end();
    }

    fn end(&self) {
        // SAFETY: each handle is open for as long as `self` lives.
        unsafe {
            match &*self.0 {
                Ends::Job(job) => TerminateJobObject(job.as_raw_handle(), ENDED),
                Ends::Process(process) => TerminateProcess(process.as_raw_handle(), ENDED),
            };
        }
    }

    /// Counts the processes that are alive in the group.
    #[cfg(test)]
    pub(crate) fn processes(&self) -> u32 {
        match &*self.0 {
            Ends::Job(job) => job_processes(job),
            Ends::Process(_) => u32::from(self.alive()),
        }
    }
}

/// Makes `command` start its process without a console window.
pub(crate) fn prepare(command: &mut Command) {
    command.creation_flags(CREATE_NO_WINDOW);
}

/// Puts the editor in a job that ends every process that the editor starts once the editor quits or crashes.
///
/// It runs once and does nothing when the editor is in a job that does not allow a nested job.
pub(crate) fn contain() {
    CONTAINER.get_or_init(|| {
        let job = new_job()?;
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags =
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_BREAKAWAY_OK;
        // SAFETY: `limits` is a valid structure of the class that is named, and the handles are open.
        let joined = unsafe {
            SetInformationJobObject(
                job.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            ) != FALSE
                && AssignProcessToJobObject(job.as_raw_handle(), GetCurrentProcess()) != FALSE
        };
        joined.then_some(job)
    });
}

/// Starts `command` outside the job of [`contain`], so that its process outlives the editor.
///
/// It starts the process in the editor's job when the editor is in another job that forbids breaking away.
pub(crate) fn spawn_detached(command: &mut Command) -> std::io::Result<Child> {
    if CONTAINER.get().is_some_and(Option::is_some) {
        let child = command.creation_flags(CREATE_NO_WINDOW | CREATE_BREAKAWAY_FROM_JOB).spawn();
        command.creation_flags(CREATE_NO_WINDOW);
        if child.is_ok() {
            return child;
        }
    }
    command.spawn()
}

/// Puts `child` in a job of its own, or keeps a handle of only `child` when the job of the editor forbids that.
pub(crate) fn adopt(child: &Child) -> std::io::Result<Group> {
    let process = child.as_raw_handle();
    if let Some(job) = new_job() {
        // SAFETY: both handles are open, since `child` has not been waited on.
        if unsafe { AssignProcessToJobObject(job.as_raw_handle(), process) } != FALSE {
            return Ok(Group(Arc::new(Ends::Job(job))));
        }
    }
    let mut copy: HANDLE = std::ptr::null_mut();
    // SAFETY: `process` is open, and `copy` is a valid place to write the new handle.
    let copied = unsafe {
        let this = GetCurrentProcess();
        DuplicateHandle(this, process, this, &mut copy, 0, FALSE, DUPLICATE_SAME_ACCESS)
    };
    if copied == FALSE {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: `DuplicateHandle` returned a new handle that nothing else owns.
    Ok(Group(Arc::new(Ends::Process(unsafe { OwnedHandle::from_raw_handle(copy) }))))
}

/// Ends each of `groups` at once, because Windows has no gentle way to stop a process without a console.
pub(crate) fn terminate(groups: &[Group], _grace: Duration) {
    groups.iter().for_each(Group::end);
}

/// Returns none, because a process on Windows ends with an exit code.
pub(crate) fn signal(_status: &ExitStatus) -> Option<i32> {
    None
}

fn new_job() -> Option<OwnedHandle> {
    // SAFETY: a null security descriptor and a null name ask for an unnamed job with the default security.
    let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
    // SAFETY: a handle that is not null is a new job that nothing else owns.
    (!job.is_null()).then(|| unsafe { OwnedHandle::from_raw_handle(job) })
}

fn job_processes(job: &OwnedHandle) -> u32 {
    let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
    // SAFETY: `info` is a valid place to write a structure of the class that is named, and the handle is open.
    let read = unsafe {
        QueryInformationJobObject(
            job.as_raw_handle(),
            JobObjectBasicAccountingInformation,
            (&raw mut info).cast(),
            size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() as u32,
            std::ptr::null_mut(),
        )
    };
    if read != FALSE { info.ActiveProcesses } else { 0 }
}
