//! Per-worker process containment. The controller holds the only job handle.
//! The evaluation thread additionally impersonates a restricted copy of
//! its own token. This is not a network filter or a boundary for raw code.

use std::{io, process::Child};

#[cfg(windows)]
pub use win::{attach, report, restrict_self, Guard};

#[cfg(windows)]
mod win {
    use super::*;
    use std::{
        ffi::c_void,
        mem::size_of,
        os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle},
        ptr::{null, null_mut},
    };

    const LIMITS: u32 = 9; // JobObjectExtendedLimitInformation
    const UI: u32 = 4; // JobObjectBasicUIRestrictions
    const ONE_PROCESS: u32 = 0x0008;
    const PROCESS_MEMORY: u32 = 0x0100;
    const KILL_ON_CLOSE: u32 = 0x2000;
    const REQUIRED: u32 = ONE_PROCESS | PROCESS_MEMORY | KILL_ON_CLOSE;
    const ALLOW_BREAKAWAY: u32 = 0x0800 | 0x1000;
    const MEMORY_BYTES: usize = 256 << 20;
    const TOKEN_QUERY: u32 = 0x0008;
    const TOKEN_DUPLICATE: u32 = 0x0002;
    const TOKEN_ADJUST_DEFAULT: u32 = 0x0080;
    const RESTRICTED_SIDS: u32 = 11;
    const INTEGRITY_LEVEL: u32 = 25;
    const MANDATORY_POLICY: u32 = 27;
    const LOW_RID: u32 = 0x1000;
    const NULL_SID: [u8; 12] = [1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]; // S-1-0-0

    #[repr(C)]
    #[derive(Default)]
    struct Basic {
        process_time: i64,
        job_time: i64,
        flags: u32,
        min_working_set: usize,
        max_working_set: usize,
        active: u32,
        affinity: usize,
        priority: u32,
        scheduling: u32,
    }
    #[repr(C)]
    #[derive(Default)]
    struct Extended {
        basic: Basic,
        io_counters: [u64; 6],
        memory: usize,
        job_memory: usize,
        peak_process: usize,
        peak_job: usize,
    }

    #[repr(C)]
    struct Label {
        sid: *const u8,
        attributes: u32,
    }
    #[repr(C)]
    struct LabelBuffer {
        label: Label,
        storage: [u8; 68], // SECURITY_MAX_SID_SIZE
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateJobObjectW(attrs: *const c_void, name: *const u16) -> RawHandle;
        fn SetInformationJobObject(
            job: RawHandle,
            class: u32,
            data: *const c_void,
            len: u32,
        ) -> i32;
        fn AssignProcessToJobObject(job: RawHandle, process: RawHandle) -> i32;
        fn QueryInformationJobObject(
            job: RawHandle,
            class: u32,
            data: *mut c_void,
            len: u32,
            written: *mut u32,
        ) -> i32;
        fn IsProcessInJob(process: RawHandle, job: RawHandle, result: *mut i32) -> i32;
        fn GetCurrentProcess() -> RawHandle;
        fn GetCurrentThread() -> RawHandle;
    }
    #[link(name = "advapi32")]
    extern "system" {
        fn OpenProcessToken(process: RawHandle, access: u32, token: *mut RawHandle) -> i32;
        fn OpenThreadToken(
            thread: RawHandle,
            access: u32,
            as_self: i32,
            token: *mut RawHandle,
        ) -> i32;
        fn CreateRestrictedToken(
            existing: RawHandle,
            flags: u32,
            disable_count: u32,
            disable: *const Label,
            privilege_count: u32,
            privileges: *const c_void,
            restrict_count: u32,
            restrict: *const Label,
            token: *mut RawHandle,
        ) -> i32;
        fn DuplicateToken(existing: RawHandle, level: u32, token: *mut RawHandle) -> i32;
        fn SetThreadToken(thread: *const RawHandle, token: RawHandle) -> i32;
        fn GetTokenInformation(
            token: RawHandle,
            class: u32,
            data: *mut c_void,
            len: u32,
            written: *mut u32,
        ) -> i32;
        fn SetTokenInformation(token: RawHandle, class: u32, data: *const c_void, len: u32) -> i32;
    }

    fn check(ok: i32) -> io::Result<()> {
        if ok == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }
    fn denied(msg: &'static str) -> io::Error {
        io::Error::new(io::ErrorKind::PermissionDenied, msg)
    }

    #[must_use = "Keep the job alive for the lifetime of the worker"]
    pub struct Guard {
        _job: OwnedHandle,
    }

    pub fn attach(child: &Child) -> io::Result<Guard> {
        // SAFETY: null attributes create a noninheritable unnamed job. All
        // input/output records are live for the call and match the Win32 ABI.
        unsafe {
            let raw = CreateJobObjectW(null(), null());
            if raw.is_null() {
                return Err(io::Error::last_os_error());
            }
            let job = OwnedHandle::from_raw_handle(raw);
            let process = child.as_raw_handle();
            let mut nested = 0;
            check(IsProcessInJob(process, null_mut(), &mut nested))?;
            let limits = Extended {
                basic: Basic {
                    flags: REQUIRED,
                    active: 1,
                    ..Basic::default()
                },
                memory: MEMORY_BYTES,
                ..Extended::default()
            };
            check(SetInformationJobObject(
                raw,
                LIMITS,
                (&raw const limits).cast(),
                size_of::<Extended>() as u32,
            ))?;
            // Windows forbids assigning a process already in another job to
            // a job with UI restrictions. Report the effective mask below.
            if nested == 0 {
                let ui: u32 = 0xff;
                check(SetInformationJobObject(raw, UI, (&raw const ui).cast(), 4))?;
            }
            check(AssignProcessToJobObject(raw, process))?;
            let mut member = 0;
            check(IsProcessInJob(process, raw, &mut member))?;
            if member == 0 {
                return Err(denied("worker not in private job"));
            }
            Ok(Guard { _job: job })
        }
    }

    fn token(access: u32) -> io::Result<OwnedHandle> {
        let mut handle = null_mut();
        // SAFETY: OpenProcessToken creates an owned handle on success.
        unsafe {
            check(OpenProcessToken(GetCurrentProcess(), access, &mut handle))?;
            Ok(OwnedHandle::from_raw_handle(handle))
        }
    }

    fn integrity(handle: &OwnedHandle) -> io::Result<u32> {
        let mut buf = LabelBuffer {
            label: Label {
                sid: null(),
                attributes: 0,
            },
            storage: [0; 68],
        };
        let mut len = 0u32;
        // SAFETY: buffer is aligned and contains space for the label and SID.
        unsafe {
            check(GetTokenInformation(
                handle.as_raw_handle(),
                INTEGRITY_LEVEL,
                (&raw mut buf).cast(),
                size_of::<LabelBuffer>() as u32,
                &mut len,
            ))?;
        }
        // Validate the returned SID in-place as S-1-16-RID. No foreign pointer
        // is dereferenced: the SID must point to our inline storage.
        if (len as usize) < size_of::<Label>() + 12
            || buf.label.sid != buf.storage.as_ptr()
            || buf.storage[..8] != [1, 1, 0, 0, 0, 0, 0, 16]
        {
            return Err(denied("invalid mandatory label"));
        }
        Ok(u32::from_le_bytes(buf.storage[8..12].try_into().unwrap()))
    }

    fn evaluator_token() -> io::Result<OwnedHandle> {
        let mut out = null_mut();
        // SAFETY: TRUE requests the open check as process. The returned
        // handle is still the *thread's* effective token.
        let handle = unsafe {
            check(OpenThreadToken(
                GetCurrentThread(),
                TOKEN_QUERY,
                1,
                &mut out,
            ))?;
            OwnedHandle::from_raw_handle(out)
        };
        #[repr(C)]
        struct Groups {
            count: u32,
            first: Label,
            storage: [u8; 68],
        }
        let mut groups = Groups {
            count: 0,
            first: Label {
                sid: null(),
                attributes: 0,
            },
            storage: [0; 68],
        };
        let mut len = 0;
        // SAFETY: allow one restricting SID only, in properly aligned storage.
        unsafe {
            check(GetTokenInformation(
                handle.as_raw_handle(),
                RESTRICTED_SIDS,
                (&raw mut groups).cast(),
                size_of::<Groups>() as u32,
                &mut len,
            ))?;
        }
        if groups.count != 1
            || groups.first.sid != groups.storage.as_ptr()
            || groups.storage[..12] != NULL_SID
        {
            return Err(denied("unexpected evaluator restriction SID"));
        }
        Ok(handle)
    }

    pub fn restrict_self() -> io::Result<()> {
        let handle = token(TOKEN_QUERY | TOKEN_ADJUST_DEFAULT | TOKEN_DUPLICATE)?;
        if integrity(&handle)? > LOW_RID {
            let mut buf = LabelBuffer {
                label: Label {
                    sid: null(),
                    attributes: 0x20,
                }, // SE_GROUP_INTEGRITY
                storage: [0; 68],
            };
            buf.storage[..8].copy_from_slice(&[1, 1, 0, 0, 0, 0, 0, 16]);
            buf.storage[8..12].copy_from_slice(&LOW_RID.to_le_bytes());
            buf.label.sid = buf.storage.as_ptr();
            // SAFETY: label points into the same live, aligned SID storage.
            unsafe {
                check(SetTokenInformation(
                    handle.as_raw_handle(),
                    INTEGRITY_LEVEL,
                    (&raw const buf).cast(),
                    (size_of::<Label>() + 12) as u32,
                ))?;
            }
        }
        if integrity(&handle)? > LOW_RID {
            return Err(denied("worker integrity too high"));
        }
        // A second access check requires an explicit grant to the null SID.
        // The thread keeps its restricted token for the rest of its lifetime.
        #[repr(align(4))]
        struct Sid([u8; 12]);
        let null_sid = Sid(NULL_SID);
        let restrict = Label {
            sid: null_sid.0.as_ptr(),
            attributes: 0,
        };
        let mut restricted = null_mut();
        let mut thread_token = null_mut();
        // SAFETY: live SID_AND_ATTRIBUTES and handle outputs. Only tokens
        // derived from this process are used. No external target or thread.
        unsafe {
            check(CreateRestrictedToken(
                handle.as_raw_handle(),
                1,
                0,
                null(),
                0,
                null(),
                1,
                &restrict,
                &mut restricted,
            ))?;
            let restricted = OwnedHandle::from_raw_handle(restricted);
            check(DuplicateToken(
                restricted.as_raw_handle(),
                2,
                &mut thread_token,
            ))?;
            let thread_token = OwnedHandle::from_raw_handle(thread_token);
            check(SetThreadToken(null(), thread_token.as_raw_handle()))?;
        }
        evaluator_token()?;
        Ok(())
    }

    pub fn report() -> io::Result<String> {
        let handle = evaluator_token()?;
        let rid = integrity(&handle)?;
        let mut policy = 0u32;
        let mut limits = Extended::default();
        let mut ui = 0u32;
        let mut len = 0u32;
        // SAFETY: NULL job queries this process's immediate job, never an
        // identifier received from a guest. Each buffer matches its class.
        unsafe {
            check(GetTokenInformation(
                handle.as_raw_handle(),
                MANDATORY_POLICY,
                (&raw mut policy).cast(),
                4,
                &mut len,
            ))?;
            check(QueryInformationJobObject(
                null_mut(),
                LIMITS,
                (&raw mut limits).cast(),
                size_of::<Extended>() as u32,
                &mut len,
            ))?;
            check(QueryInformationJobObject(
                null_mut(),
                UI,
                (&raw mut ui).cast(),
                4,
                &mut len,
            ))?;
        }
        let flags = limits.basic.flags;
        if rid > LOW_RID
            || policy & 1 == 0
            || flags & REQUIRED != REQUIRED
            || flags & ALLOW_BREAKAWAY != 0
            || limits.basic.active != 1
            || limits.memory == 0
            || limits.memory > MEMORY_BYTES
        {
            return Err(denied("worker containment verification failed"));
        }
        Ok(format!(
            "\"sandbox\":\"windows-job\",\"integrity_rid\":{rid},\"no_write_up\":true,\"restricted_thread\":true,\"process_limit\":1,\"memory_bytes\":{},\"kill_on_close\":true,\"ui_mask\":{ui}",
            limits.memory
        ))
    }
}

#[cfg(not(windows))]
pub struct Guard;

#[cfg(not(windows))]
fn unavailable<T>() -> io::Result<T> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "Deep 0.2 requires Windows worker isolation",
    ))
}
#[cfg(not(windows))]
pub fn attach(_: &Child) -> io::Result<Guard> {
    unavailable()
}
#[cfg(not(windows))]
pub fn restrict_self() -> io::Result<()> {
    unavailable()
}
#[cfg(not(windows))]
pub fn report() -> io::Result<String> {
    unavailable()
}
