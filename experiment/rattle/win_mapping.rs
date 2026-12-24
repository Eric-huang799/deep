// Platform shim for this benchmark only. Does not request executable memory.
// A mapping is either reserved then committed by mprotect, or committed up front.
// Reject address hints and oversized eager mappings so the upstream code
// selects a smaller fixed-size arena. Never coalesce independent reservations.
#[allow(dead_code,non_camel_case_types)]
mod windows_mapping {
    use std::ffi::c_void;
    pub const ENOMEM: i32 = 12;
    pub const RLIMIT_AS: i32 = 1;
    pub const RLIMIT_DATA: i32 = 2;
    pub const RLIM_INFINITY: u64 = u64::MAX;
    pub const _SC_PAGESIZE: i32 = 3;
    pub const MAP_ANON: i32 = 4;
    pub const MAP_ANONYMOUS: i32 = MAP_ANON;
    pub const MAP_PRIVATE: i32 = 8;
    pub const MAP_NORESERVE: i32 = 16;
    pub const PROT_NONE: i32 = 0;
    pub const PROT_READ: i32 = 1;
    pub const PROT_WRITE: i32 = 2;
    pub const MADV_FREE: i32 = 3;
    pub const MAP_FAILED: *mut c_void = std::ptr::null_mut();
    pub struct rlimit { pub rlim_cur: u64, pub rlim_max: u64 }

    #[link(name="kernel32")]
    unsafe extern "system" {
        fn VirtualAlloc(addr:*mut c_void, bytes:usize, typ:u32, protect:u32) -> *mut c_void;
        fn VirtualFree(addr:*mut c_void, bytes:usize, typ:u32) -> i32;
    }
    pub unsafe fn sysconf(_: i32) -> i64 { 4096 }
    pub unsafe fn getrlimit(_:i32, lim:&mut rlimit) -> i32 {
        lim.rlim_cur = RLIM_INFINITY;
        lim.rlim_max = RLIM_INFINITY;
        0
    }
    pub unsafe fn mmap(hint:*mut c_void, bytes:usize, access:i32, _:i32, _:i32, _:i64) -> *mut c_void {
        if !hint.is_null() || bytes == 0 { return MAP_FAILED; }
        let (typ,protect) = match access {
            0 => (0x2000,0x01),
            3 if bytes <= 384*1024*1024 => (0x3000,0x04),
            _ => return MAP_FAILED,
        };
        // SAFETY: the OS chooses an unused range. Writable or reserved, never executable.
        unsafe {VirtualAlloc(std::ptr::null_mut(),bytes,typ,protect)}
    }
    pub unsafe fn munmap(p:*mut c_void,_:usize) -> i32 {
        // SAFETY: clients release an entire mapping by its original base address.
        if unsafe {VirtualFree(p,0,0x8000)} == 0 {-1} else {0}
    }
    pub unsafe fn mprotect(p:*mut c_void, len:usize, access:i32) -> i32 {
        // SAFETY: appendvec commits only page-aligned subranges of its own reservation.
        if access==3 && !p.is_null() && unsafe {VirtualAlloc(p,len,0x1000,0x04)}==p {0} else {-1}
    }
    pub unsafe fn madvise(_:*mut c_void,_:usize,_:i32) -> i32 { -1 }
}
