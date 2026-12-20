//! ORSA: Kindprozesse des Chats (Claude-Code-CLI) plattformgerecht starten und beenden.
//!
//! - Windows: Konsolenprogramme bekämen aus der Fenster-App heraus sonst je ein eigenes
//!   Konsolenfenster ([`hide_console`]). `Child::kill` beendet nur den direkten Prozess – beim
//!   npm-Shim `claude.cmd` ist das `cmd.exe`, `node` liefe weiter und hielte die Pipes offen.
//!   [`ProcessTree`] hängt den Prozess deshalb an ein Job-Objekt, das beim Verwerfen alle
//!   Prozesse darin beendet (auch den MCP-Server).
//! - macOS/Linux: nichts zu tun – die CLI und ihr MCP-Server enden, wenn stdin zugeht bzw. der
//!   Prozess beendet wird.

use std::process::{Child, Command};

/// Kein Konsolenfenster für das Kind (nur Windows; sonst ohne Wirkung).
pub fn hide_console(cmd: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// Beendet beim Verwerfen alle Prozesse, die das Kind gestartet hat (Windows: Job-Objekt mit
/// `KILL_ON_JOB_CLOSE`). Anderswo ohne Wirkung.
pub struct ProcessTree {
    #[cfg(windows)]
    _job: Option<job::Job>,
}

impl ProcessTree {
    /// Nimmt `child` (und alles, was es ab jetzt startet) in den Baum auf. Scheitert das, bleibt
    /// es bei `Child::kill` für den direkten Prozess.
    #[allow(unused_variables)]
    pub fn adopt(child: &Child) -> Self {
        Self {
            #[cfg(windows)]
            _job: job::Job::adopt(child),
        }
    }
}

#[cfg(windows)]
mod job {
    use std::{ffi::c_void, os::windows::io::AsRawHandle, process::Child};

    use windows_sys::Win32::{
        Foundation::CloseHandle,
        System::JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject,
        },
    };

    /// Handle des Job-Objekts (als Zahl, damit der Typ `Send` bleibt).
    pub struct Job(usize);

    impl Job {
        pub fn adopt(child: &Child) -> Option<Self> {
            unsafe {
                let handle = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if handle.is_null() {
                    return None;
                }
                let job = Self(handle as usize);
                let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
                info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                let ok = SetInformationJobObject(
                    handle,
                    JobObjectExtendedLimitInformation,
                    &info as *const _ as *const c_void,
                    size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                );
                if ok == 0 || AssignProcessToJobObject(handle, child.as_raw_handle() as _) == 0 {
                    return None; // `job` schließt das Handle
                }
                Some(job)
            }
        }
    }

    impl Drop for Job {
        /// Schließt das letzte Handle: Windows beendet alle Prozesse im Job.
        fn drop(&mut self) {
            unsafe {
                CloseHandle(self.0 as _);
            }
        }
    }
}
