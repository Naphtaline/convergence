//! Virtual keyboard and mouse through `/dev/uinput`.
//!
//! Used to drive web apps (and any desktop app) with the gamepad: Chromium
//! sees regular arrow keys, Enter, Escape and a mouse pointer.
//!
//! Requires write access to `/dev/uinput` — see `packaging/99-convergence-uinput.rules`.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::mem;
use std::os::raw::c_ulong;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::io::AsRawFd;

use crate::input::{keys, Output};
use crate::sys;

const UI_SET_EVBIT: c_ulong = 0x4004_5564;
const UI_SET_KEYBIT: c_ulong = 0x4004_5565;
const UI_SET_RELBIT: c_ulong = 0x4004_5566;
const UI_DEV_SETUP: c_ulong = 0x405c_5503;
const UI_DEV_CREATE: c_ulong = 0x5501;
const UI_DEV_DESTROY: c_ulong = 0x5502;

const EV_SYN: u16 = 0x00;
const EV_KEY: u16 = 0x01;
const EV_REL: u16 = 0x02;
const SYN_REPORT: u16 = 0;
const REL_X: u16 = 0x00;
const REL_Y: u16 = 0x01;
const BUS_VIRTUAL: u16 = 0x06;
const O_NONBLOCK: i32 = 0o4000;

#[repr(C)]
struct InputId {
    bustype: u16,
    vendor: u16,
    product: u16,
    version: u16,
}

#[repr(C)]
struct UinputSetup {
    id: InputId,
    name: [u8; 80],
    ff_effects_max: u32,
}

#[repr(C)]
struct InputEvent {
    tv_sec: std::os::raw::c_long,
    tv_usec: std::os::raw::c_long,
    kind: u16,
    code: u16,
    value: i32,
}

struct Device {
    file: File,
}

impl Device {
    fn create(name: &str, product: u16, keys: &[u16], pointer: bool) -> io::Result<Device> {
        let file = OpenOptions::new()
            .write(true)
            .custom_flags(O_NONBLOCK)
            .open("/dev/uinput")?;
        let fd = file.as_raw_fd();
        let check = |r: i32| if r < 0 { Err(io::Error::last_os_error()) } else { Ok(()) };
        unsafe {
            check(sys::ioctl(fd, UI_SET_EVBIT, EV_KEY as c_ulong))?;
            for &k in keys {
                check(sys::ioctl(fd, UI_SET_KEYBIT, k as c_ulong))?;
            }
            if pointer {
                check(sys::ioctl(fd, UI_SET_EVBIT, EV_REL as c_ulong))?;
                check(sys::ioctl(fd, UI_SET_RELBIT, REL_X as c_ulong))?;
                check(sys::ioctl(fd, UI_SET_RELBIT, REL_Y as c_ulong))?;
            }
            let mut setup = UinputSetup {
                id: InputId { bustype: BUS_VIRTUAL, vendor: 0x1d6b, product, version: 1 },
                name: [0; 80],
                ff_effects_max: 0,
            };
            let n = name.len().min(79);
            setup.name[..n].copy_from_slice(&name.as_bytes()[..n]);
            check(sys::ioctl(fd, UI_DEV_SETUP, &setup as *const UinputSetup))?;
            check(sys::ioctl(fd, UI_DEV_CREATE))?;
        }
        Ok(Device { file })
    }

    fn emit(&mut self, kind: u16, code: u16, value: i32) -> io::Result<()> {
        let ev = InputEvent { tv_sec: 0, tv_usec: 0, kind, code, value };
        let bytes = unsafe {
            std::slice::from_raw_parts(&ev as *const InputEvent as *const u8, mem::size_of::<InputEvent>())
        };
        self.file.write_all(bytes)
    }

    fn sync(&mut self) -> io::Result<()> {
        self.emit(EV_SYN, SYN_REPORT, 0)
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        unsafe {
            sys::ioctl(self.file.as_raw_fd(), UI_DEV_DESTROY);
        }
    }
}

/// A virtual keyboard plus a virtual mouse (two devices, so every desktop
/// classifies them correctly).
pub struct VirtualInput {
    keyboard: Device,
    mouse: Device,
}

impl VirtualInput {
    pub fn create() -> io::Result<VirtualInput> {
        Ok(VirtualInput {
            keyboard: Device::create("Convergence virtual keyboard", 0x0c01, keys::KEYBOARD, false)?,
            mouse: Device::create("Convergence virtual pointer", 0x0c02, keys::MOUSE, true)?,
        })
    }

    /// Forward router outputs (non-device outputs are ignored).
    pub fn send(&mut self, outputs: &[Output]) -> io::Result<()> {
        let (mut kbd, mut ptr) = (false, false);
        for o in outputs {
            match *o {
                Output::Key { code, down } => {
                    if keys::is_mouse_button(code) {
                        self.mouse.emit(EV_KEY, code, down as i32)?;
                        ptr = true;
                    } else {
                        self.keyboard.emit(EV_KEY, code, down as i32)?;
                        kbd = true;
                    }
                }
                Output::Motion { dx, dy } => {
                    if dx != 0 {
                        self.mouse.emit(EV_REL, REL_X, dx)?;
                    }
                    if dy != 0 {
                        self.mouse.emit(EV_REL, REL_Y, dy)?;
                    }
                    ptr = true;
                }
                Output::Ui(_) | Output::Home => {}
            }
        }
        if kbd {
            self.keyboard.sync()?;
        }
        if ptr {
            self.mouse.sync()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kernel_abi_sizes() {
        assert_eq!(mem::size_of::<UinputSetup>(), 92);
        #[cfg(target_pointer_width = "64")]
        assert_eq!(mem::size_of::<InputEvent>(), 24);
        // _IOW('U', 3, struct uinput_setup)
        assert_eq!(UI_DEV_SETUP, (1 << 30) | ((mem::size_of::<UinputSetup>() as c_ulong) << 16) | (0x55 << 8) | 3);
    }
}
