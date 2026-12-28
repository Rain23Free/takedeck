//! Helper programs that must never outlive TakeDeck – not even when it crashes.

use std::process::{Child, Command};

/// This same program once more as a helper (see `main`), without a console window.
pub fn own_exe(args: &[&str]) -> Command {
    let mut c = Command::new(std::env::current_exe().unwrap_or_else(|_| "takedeck".into()));
    // the test program passes its helpers through a "test" of its own
    #[cfg(test)]
    c.args(["helper_program", "--ignored", "--nocapture", "--quiet"]).env("TAKEDECK_HELPER", args.join("\u{1}"));
    #[cfg(not(test))]
    c.args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000 | 0x8000);
    }
    c
}

/// Sound must not wait for other work: this thread goes first from now on.
pub fn urgent() {
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        extern "system" {
            fn GetCurrentThread() -> isize;
            fn SetThreadPriority(t: isize, p: i32) -> i32;
        }
        // SAFETY: changes only the calling thread.
        unsafe { SetThreadPriority(GetCurrentThread(), 15) };
    }
}

/// Ties `c` (and everything it starts) to this program: Windows ends it together with TakeDeck.
#[cfg(windows)]
pub fn tie(c: &Child) {
    use std::ffi::c_void;
    use std::os::windows::io::AsRawHandle;
    #[link(name = "kernel32")]
    extern "system" {
        fn CreateJobObjectW(sec: *const c_void, name: *const u16) -> *mut c_void;
        fn SetInformationJobObject(job: *mut c_void, class: i32, info: *const c_void, len: u32) -> i32;
        fn AssignProcessToJobObject(job: *mut c_void, process: *mut c_void) -> i32;
    }
    static JOB: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    // SAFETY: plain system calls; the job stays open as long as this program runs.
    unsafe {
        let job = *JOB.get_or_init(|| {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            // JOBOBJECT_EXTENDED_LIMIT_INFORMATION, only the flags (at byte 16) are set:
            // "end everything when the last handle is closed"
            let mut info = [0u64; 18];
            info[2] = 0x2000;
            SetInformationJobObject(job, 9, info.as_ptr() as *const c_void, 144);
            job as usize
        });
        AssignProcessToJobObject(job as *mut c_void, c.as_raw_handle() as *mut c_void);
    }
}

#[cfg(not(windows))]
pub fn tie(_: &Child) {}
