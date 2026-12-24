//! Keep the shell and its descendants in a private job until the command completes.
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::null;

use tokio::process::{Child, Command};
use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, TerminateJobObject,
};
use windows_sys::Win32::System::Threading::{
    CREATE_NO_WINDOW, CREATE_SUSPENDED, GetProcessIdOfThread, OpenThread, ResumeThread,
    THREAD_QUERY_LIMITED_INFORMATION, THREAD_SUSPEND_RESUME,
};

pub(super) struct ProcessTree(Option<OwnedHandle>);

impl ProcessTree {
    pub(super) fn disarm(&mut self) {
        // Allow explicitly backgrounded processes to outlive a completed command.
        self.0 = None;
    }
}

impl Drop for ProcessTree {
    fn drop(&mut self) {
        if let Some(job) = &self.0 {
            // SAFETY: this private job handle remains open for the entire call.
            unsafe { TerminateJobObject(job.as_raw_handle(), 1) };
        }
    }
}

pub(super) fn spawn(cmd: &mut Command) -> io::Result<(Child, ProcessTree)> {
    // SAFETY: create an unnamed, non-inheritable job and own the returned handle.
    let job = unsafe { CreateJobObjectW(null(), null()) };
    if job.is_null() {
        return Err(io::Error::last_os_error());
    }
    let job = unsafe { OwnedHandle::from_raw_handle(job) };
    // Suspend before any user code runs so even the first subprocess joins the job.
    let mut child = cmd
        .creation_flags(CREATE_NO_WINDOW | CREATE_SUSPENDED)
        .spawn()?;
    let process = child.raw_handle().expect("newly spawned child");
    // SAFETY: both handles are live and owned by the current scope.
    if unsafe { AssignProcessToJobObject(job.as_raw_handle(), process) } == 0 {
        let error = io::Error::last_os_error();
        let _ = child.start_kill();
        return Err(error);
    }
    let tree = ProcessTree(Some(job));
    resume_main_thread(child.id().expect("newly spawned child"))?;
    Ok((child, tree))
}

// Tokio exposes only the process handle. At creation the suspended shell has
// one thread. Recheck its owner after opening it in case the thread ID was reused.
fn resume_main_thread(pid: u32) -> io::Result<()> {
    // SAFETY: the snapshot and thread handles are checked before taking ownership.
    // The initialized THREADENTRY32 lives through all calls that fill it.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        let snapshot = OwnedHandle::from_raw_handle(snapshot);
        let mut entry = THREADENTRY32 {
            dwSize: size_of::<THREADENTRY32>() as u32,
            ..Default::default()
        };
        let mut found = Thread32First(snapshot.as_raw_handle(), &mut entry);
        while found != 0 {
            if entry.th32OwnerProcessID == pid {
                let thread = OpenThread(
                    THREAD_QUERY_LIMITED_INFORMATION | THREAD_SUSPEND_RESUME,
                    0,
                    entry.th32ThreadID,
                );
                if thread.is_null() {
                    return Err(io::Error::last_os_error());
                }
                let thread = OwnedHandle::from_raw_handle(thread);
                if GetProcessIdOfThread(thread.as_raw_handle()) != pid {
                    return Err(io::Error::other("shell thread owner changed"));
                }
                return match ResumeThread(thread.as_raw_handle()) {
                    1 => Ok(()),
                    u32::MAX => Err(io::Error::last_os_error()),
                    _ => Err(io::Error::other("unexpected shell thread suspend count")),
                };
            }
            found = Thread32Next(snapshot.as_raw_handle(), &mut entry);
        }
        Err(io::Error::last_os_error())
    }
}

#[cfg(test)]
#[tokio::test]
async fn dropping_job_terminates_descendants_that_inherit_stdout() {
    use std::process::Stdio;
    use std::time::Duration;
    use tokio::io::AsyncReadExt;
    use tokio::time::timeout;

    let mut cmd = Command::new("cmd.exe");
    cmd.args([
        "/D",
        "/C",
        "powershell.exe",
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        "Write-Output ready; Start-Sleep -Seconds 30",
    ])
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .kill_on_drop(true);
    let (mut child, tree) = spawn(&mut cmd).unwrap();
    let mut ready = [0; 5];
    timeout(
        Duration::from_secs(10),
        child.stdout.as_mut().unwrap().read_exact(&mut ready),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(&ready, b"ready");

    // Killing only cmd.exe would leave PowerShell holding stdout for 30 seconds.
    drop(tree);
    let output = timeout(Duration::from_secs(5), child.wait_with_output())
        .await
        .expect("the grandchild still holds the pipe")
        .unwrap();
    assert!(!output.status.success());
}
