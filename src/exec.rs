use crate::{Error, Never};
use std::fs::File;
use std::io;
use std::process::Command;

#[cfg(unix)]
pub fn exec(mut cmd: Command) -> Never {
    use std::os::unix::process::CommandExt;
    let error = cmd.exec();
    Err(cannot_run(&cmd, error))
}

/// Runs `cmd` as `exec` does, with `lock` held until the command ends.
#[cfg(unix)]
pub fn exec_holding(cmd: Command, lock: File) -> Never {
    use std::ffi::c_int;
    use std::os::fd::AsRawFd;
    unsafe extern "C" {
        fn fcntl(fd: c_int, cmd: c_int, ...) -> c_int;
    }
    const F_SETFD: c_int = 2;
    // SAFETY: F_SETFD with 0 clears FD_CLOEXEC on a descriptor this process owns; no memory is
    // touched. Without it the lock would be closed by exec, and the command would run unlocked.
    if unsafe { fcntl(lock.as_raw_fd(), F_SETFD, 0) } == -1 {
        return Err(Error::new(format_args!(
            "cannot keep the lock across exec: {}",
            io::Error::last_os_error()
        )));
    }
    exec(cmd)
}

/// Windows has no `exec`, and `exec` waits for its child, so the lock stays open meanwhile.
#[cfg(windows)]
pub fn exec_holding(cmd: Command, _lock: File) -> Never {
    exec(cmd)
}

/// Windows has no `exec`: runs `cmd` as a child and exits with its exit code.
#[cfg(windows)]
pub fn exec(mut cmd: Command) -> Never {
    let mut child = cmd.spawn().map_err(|e| cannot_run(&cmd, e))?;
    // After the spawn: children inherit the ignore flag. Ctrl-C still reaches
    // the child, which decides how to stop; this process then reports its code.
    ignore_ctrl_c();
    match child.wait() {
        Ok(status) => std::process::exit(status.code().unwrap_or(1)),
        Err(e) => Err(Error::new(format_args!(
            "cannot wait for {}: {e}",
            cmd.get_program().display()
        ))),
    }
}

#[cfg(windows)]
fn ignore_ctrl_c() {
    type HandlerRoutine = unsafe extern "system" fn(ctrl_type: u32) -> i32;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetConsoleCtrlHandler(handler: Option<HandlerRoutine>, add: i32) -> i32;
    }
    // SAFETY: with no handler, TRUE makes the process ignore Ctrl-C; nothing
    // else is passed. Failure only means Ctrl-C keeps its default behaviour.
    unsafe {
        SetConsoleCtrlHandler(None, 1);
    }
}

fn cannot_run(cmd: &Command, error: io::Error) -> Error {
    Error::new(format_args!(
        "cannot run {}: {error}",
        cmd.get_program().display()
    ))
}
