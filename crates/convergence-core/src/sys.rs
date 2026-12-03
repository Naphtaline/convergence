//! The handful of libc symbols we need. std already links libc on Linux,
//! so declaring them here avoids pulling the `libc` crate.

#![allow(non_camel_case_types)]

use std::os::raw::{c_int, c_long, c_ulong};

pub type pid_t = c_int;
pub type time_t = c_long;

pub const SIGKILL: c_int = 9;
pub const SIGTERM: c_int = 15;
pub const EPERM: i32 = 1;

#[repr(C)]
#[derive(Default)]
pub struct tm {
    pub tm_sec: c_int,
    pub tm_min: c_int,
    pub tm_hour: c_int,
    pub tm_mday: c_int,
    pub tm_mon: c_int,
    pub tm_year: c_int,
    pub tm_wday: c_int,
    pub tm_yday: c_int,
    pub tm_isdst: c_int,
    pub tm_gmtoff: c_long,
    pub tm_zone: usize, // *const c_char, kept as an integer so `Default` works
}

extern "C" {
    pub fn kill(pid: pid_t, sig: c_int) -> c_int;
    pub fn localtime_r(t: *const time_t, out: *mut tm) -> *mut tm;
    pub fn tzset();
    pub fn ioctl(fd: c_int, request: c_ulong, ...) -> c_int;
}

/// Send `sig` to every process of the group `pgid`.
/// Returns `true` if at least one process received it.
pub fn signal_group(pgid: pid_t, sig: c_int) -> bool {
    if pgid <= 1 {
        return false; // never signal init / "every process"
    }
    unsafe { kill(-pgid, sig) == 0 }
}

/// Whether any process of the group still exists.
pub fn group_alive(pgid: pid_t) -> bool {
    if pgid <= 1 {
        return false;
    }
    let r = unsafe { kill(-pgid, 0) };
    r == 0 || std::io::Error::last_os_error().raw_os_error() == Some(EPERM)
}
