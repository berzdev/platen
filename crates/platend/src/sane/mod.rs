//! Small safe wrapper around the SANE C API (see [`ffi`]).
//!
//! SANE is not thread-safe: a [`Sane`] and every [`Device`] opened from it must stay on one
//! thread (they are `!Send` because they hold an `Rc`). platend runs them on the scanner thread.

pub mod ffi;

use ffi::*;
use std::ffi::{CStr, CString};
use std::fmt;
use std::os::raw::c_void;
use std::rc::Rc;

/// A failed SANE call.
#[derive(Debug, Clone)]
pub struct SaneError {
    pub status: SANE_Status,
    pub message: String,
}

impl fmt::Display for SaneError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for SaneError {}

impl SaneError {
    /// The device is gone or broken (unplugged, USB error): the handle must be reopened.
    pub fn is_fatal(&self) -> bool {
        matches!(
            self.status,
            SANE_STATUS_IO_ERROR | SANE_STATUS_ACCESS_DENIED | SANE_STATUS_NO_MEM
        )
    }
}

fn cstr(p: *const std::os::raw::c_char) -> String {
    if p.is_null() {
        return String::new();
    }
    // SAFETY: SANE strings are NUL-terminated and valid while the descriptor/device list is
    unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
}

fn check(lib: &Lib, what: &str, s: SANE_Status) -> Result<(), SaneError> {
    if s == SANE_STATUS_GOOD {
        return Ok(());
    }
    // SAFETY: sane_strstatus returns a static string for every status
    let text = cstr(unsafe { (lib.strstatus)(s) });
    Err(SaneError {
        status: s,
        message: format!("{what}: {text}"),
    })
}

/// A device as listed by `sane_get_devices`.
#[derive(Debug, Clone, PartialEq)]
pub struct DeviceEntry {
    pub name: String,
    pub vendor: String,
    pub model: String,
    pub kind: String,
}

impl DeviceEntry {
    /// Backends that reach the scanner over the network (or IPP-over-USB emulations of it).
    /// A local backend for the same scanner is faster and supports buttons.
    pub fn is_network(&self) -> bool {
        let backend = self.name.split(':').next().unwrap_or("");
        matches!(backend, "escl" | "airscan" | "net" | "saned")
    }

    /// Video4Linux "scanners" are webcams: never pick one automatically (it could be another
    /// program's camera).
    pub fn is_camera(&self) -> bool {
        let backend = self.name.split(':').next().unwrap_or("");
        matches!(backend, "v4l" | "gphoto2" | "pint") || self.kind.contains("camera")
    }
}

/// Pick the device to use: the pinned one, else the first local scanner, else a network one.
pub fn choose_device<'a>(list: &'a [DeviceEntry], pinned: Option<&str>) -> Option<&'a DeviceEntry> {
    if let Some(p) = pinned {
        return list.iter().find(|d| d.name == p);
    }
    list.iter()
        .filter(|d| !d.is_camera())
        .min_by_key(|d| d.is_network())
}

/// The loaded library plus its init state.
pub struct Sane {
    lib: Rc<Lib>,
    initialized: bool,
    pub version: String,
}

impl Sane {
    pub fn load() -> Result<Sane, String> {
        Ok(Sane {
            lib: Rc::new(Lib::load()?),
            initialized: false,
            version: String::new(),
        })
    }

    pub fn init(&mut self) -> Result<(), SaneError> {
        if self.initialized {
            return Ok(());
        }
        let mut v: SANE_Int = 0;
        // SAFETY: valid out pointer; no auth callback
        check(&self.lib, "sane_init", unsafe {
            (self.lib.init)(&mut v, None)
        })?;
        self.initialized = true;
        self.version = format!("{}.{}.{}", (v >> 24) & 0xff, (v >> 16) & 0xff, v & 0xffff);
        Ok(())
    }

    /// `sane_exit`; every device must have been closed (dropped) before.
    pub fn exit(&mut self) {
        if self.initialized {
            // SAFETY: initialised and no handle is open (caller's contract)
            unsafe { (self.lib.exit)() };
            self.initialized = false;
        }
    }

    pub fn devices(&self) -> Result<Vec<DeviceEntry>, SaneError> {
        let mut list: *mut *const SANE_Device = std::ptr::null_mut();
        // SAFETY: valid out pointer; the list stays valid until the next get_devices/exit
        check(&self.lib, "sane_get_devices", unsafe {
            (self.lib.get_devices)(&mut list, SANE_FALSE)
        })?;
        let mut out = Vec::new();
        if list.is_null() {
            return Ok(out);
        }
        let mut i = 0;
        loop {
            // SAFETY: NULL-terminated array of device pointers
            let d = unsafe { *list.add(i) };
            if d.is_null() {
                break;
            }
            // SAFETY: non-null device entry
            let d = unsafe { &*d };
            out.push(DeviceEntry {
                name: cstr(d.name),
                vendor: cstr(d.vendor),
                model: cstr(d.model),
                kind: cstr(d.type_),
            });
            i += 1;
        }
        Ok(out)
    }

    pub fn open(&self, name: &str) -> Result<Device, SaneError> {
        let c = CString::new(name).map_err(|_| SaneError {
            status: SANE_STATUS_INVAL,
            message: "invalid device name".into(),
        })?;
        let mut h: SANE_Handle = std::ptr::null_mut();
        // SAFETY: valid C string and out pointer
        check(&self.lib, "sane_open", unsafe {
            (self.lib.open)(c.as_ptr(), &mut h)
        })?;
        let mut d = Device {
            lib: self.lib.clone(),
            h,
            options: Vec::new(),
        };
        // blocking I/O; some backends don't support changing it, which is fine
        // SAFETY: open handle
        unsafe { (self.lib.set_io_mode)(h, SANE_FALSE) };
        d.reload_options()?;
        Ok(d)
    }
}

impl Drop for Sane {
    fn drop(&mut self) {
        self.exit();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueType {
    Bool,
    Int,
    Fixed,
    String,
    Button,
    Group,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Constraint {
    None,
    /// Range in the option's own type (Fixed already converted to f64).
    Range {
        min: f64,
        max: f64,
        quant: f64,
    },
    WordList(Vec<f64>),
    StringList(Vec<String>),
}

/// An option descriptor copied into Rust memory.
#[derive(Debug, Clone)]
pub struct OptionDesc {
    pub index: i32,
    pub name: String,
    pub title: String,
    pub kind: ValueType,
    pub unit: SANE_Unit,
    pub size: i32,
    pub cap: i32,
    pub constraint: Constraint,
}

impl OptionDesc {
    pub fn active(&self) -> bool {
        self.cap & SANE_CAP_INACTIVE == 0
    }
    pub fn readable(&self) -> bool {
        self.cap & SANE_CAP_SOFT_DETECT != 0
    }
}

/// Copy a raw descriptor. Returns None for a NULL pointer or an unknown value type.
///
/// # Safety
/// `d` must be NULL or point to a valid `SANE_Option_Descriptor` whose strings and constraint
/// data are valid.
pub unsafe fn parse_descriptor(index: i32, d: *const SANE_Option_Descriptor) -> Option<OptionDesc> {
    if d.is_null() {
        return None;
    }
    let d = &*d;
    let kind = match d.type_ {
        SANE_TYPE_BOOL => ValueType::Bool,
        SANE_TYPE_INT => ValueType::Int,
        SANE_TYPE_FIXED => ValueType::Fixed,
        SANE_TYPE_STRING => ValueType::String,
        SANE_TYPE_BUTTON => ValueType::Button,
        SANE_TYPE_GROUP => ValueType::Group,
        _ => return None,
    };
    let word = |w: SANE_Word| {
        if kind == ValueType::Fixed {
            unfix(w)
        } else {
            w as f64
        }
    };
    let constraint = match d.constraint_type {
        SANE_CONSTRAINT_RANGE if !d.constraint.range.is_null() => {
            let r = *d.constraint.range;
            Constraint::Range {
                min: word(r.min),
                max: word(r.max),
                quant: word(r.quant),
            }
        }
        SANE_CONSTRAINT_WORD_LIST if !d.constraint.word_list.is_null() => {
            let l = d.constraint.word_list;
            let n = (*l).clamp(0, 10_000) as usize;
            Constraint::WordList((1..=n).map(|i| word(*l.add(i))).collect())
        }
        SANE_CONSTRAINT_STRING_LIST if !d.constraint.string_list.is_null() => {
            let mut v = Vec::new();
            let l = d.constraint.string_list;
            let mut i = 0;
            while i < 10_000 && !(*l.add(i)).is_null() {
                v.push(cstr(*l.add(i)));
                i += 1;
            }
            Constraint::StringList(v)
        }
        _ => Constraint::None,
    };
    Some(OptionDesc {
        index,
        name: cstr(d.name),
        title: cstr(d.title),
        kind,
        unit: d.unit,
        size: d.size,
        cap: d.cap,
        constraint,
    })
}

/// Result of setting an option: the value the backend actually took, and the info flags.
#[derive(Debug, Clone, Copy)]
pub struct SetResult {
    pub info: i32,
}

impl SetResult {
    pub fn reload_options(&self) -> bool {
        self.info & SANE_INFO_RELOAD_OPTIONS != 0
    }
}

/// Outcome of one `sane_read`.
pub enum Read {
    Data(usize),
    /// end of the current frame
    Eof,
}

/// An open device handle. Closed on drop.
pub struct Device {
    lib: Rc<Lib>,
    h: SANE_Handle,
    pub options: Vec<OptionDesc>,
}

impl Device {
    pub fn reload_options(&mut self) -> Result<(), SaneError> {
        // option 0 is the number of options (including itself)
        let mut n: SANE_Word = 0;
        self.control(0, SANE_ACTION_GET_VALUE, &mut n as *mut _ as *mut c_void)?;
        let n = n.clamp(1, 1000);
        self.options = (1..n)
            .filter_map(|i| {
                // SAFETY: open handle; the descriptor stays valid until the handle is closed
                unsafe { parse_descriptor(i, (self.lib.get_option_descriptor)(self.h, i)) }
            })
            .collect();
        Ok(())
    }

    pub fn option(&self, name: &str) -> Option<&OptionDesc> {
        self.options.iter().find(|o| o.name == name)
    }

    fn control(&self, index: i32, action: SANE_Action, v: *mut c_void) -> Result<i32, SaneError> {
        let mut info: SANE_Int = 0;
        // SAFETY: the caller passes a buffer of at least the option's size
        let s = unsafe { (self.lib.control_option)(self.h, index, action, v, &mut info) };
        check(&self.lib, "sane_control_option", s)?;
        Ok(info)
    }

    fn after_set(&mut self, info: i32) -> Result<SetResult, SaneError> {
        let r = SetResult { info };
        if r.reload_options() {
            self.reload_options()?;
        }
        Ok(r)
    }

    fn find(&self, name: &str) -> Result<OptionDesc, SaneError> {
        self.option(name).cloned().ok_or_else(|| SaneError {
            status: SANE_STATUS_UNSUPPORTED,
            message: format!("option {name} not supported"),
        })
    }

    /// Read a scalar Bool/Int/Fixed option as f64 (first element of an array option).
    pub fn get_number(&self, name: &str) -> Result<f64, SaneError> {
        let o = self.find(name)?;
        let words = (o.size.max(4) as usize).div_ceil(4);
        let mut buf = vec![0 as SANE_Word; words];
        self.control(
            o.index,
            SANE_ACTION_GET_VALUE,
            buf.as_mut_ptr() as *mut c_void,
        )?;
        Ok(if o.kind == ValueType::Fixed {
            unfix(buf[0])
        } else {
            buf[0] as f64
        })
    }

    /// Set a scalar Int/Fixed/Bool option; returns the value the backend kept.
    pub fn set_number(&mut self, name: &str, v: f64) -> Result<(f64, SetResult), SaneError> {
        let o = self.find(name)?;
        let mut w: SANE_Word = match o.kind {
            ValueType::Fixed => fix(v),
            _ => v.round() as SANE_Word,
        };
        if o.size > 4 {
            return Err(SaneError {
                status: SANE_STATUS_UNSUPPORTED,
                message: format!("option {name} is an array"),
            });
        }
        let info = self.control(
            o.index,
            SANE_ACTION_SET_VALUE,
            &mut w as *mut _ as *mut c_void,
        )?;
        let r = self.after_set(info)?;
        let back = if o.kind == ValueType::Fixed {
            unfix(w)
        } else {
            w as f64
        };
        Ok((back, r))
    }

    pub fn set_string(&mut self, name: &str, v: &str) -> Result<SetResult, SaneError> {
        let o = self.find(name)?;
        let mut buf = vec![0u8; (o.size.max(1) as usize).max(v.len() + 1)];
        buf[..v.len()].copy_from_slice(v.as_bytes());
        let info = self.control(
            o.index,
            SANE_ACTION_SET_VALUE,
            buf.as_mut_ptr() as *mut c_void,
        )?;
        self.after_set(info)
    }

    pub fn get_string(&self, name: &str) -> Result<String, SaneError> {
        let o = self.find(name)?;
        let mut buf = vec![0u8; o.size.max(1) as usize + 1];
        self.control(
            o.index,
            SANE_ACTION_GET_VALUE,
            buf.as_mut_ptr() as *mut c_void,
        )?;
        let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        Ok(String::from_utf8_lossy(&buf[..end]).into_owned())
    }

    /// "Press" a Button option (e.g. pixma's `button-update`).
    pub fn press(&mut self, name: &str) -> Result<SetResult, SaneError> {
        let o = self.find(name)?;
        let info = self.control(o.index, SANE_ACTION_SET_VALUE, std::ptr::null_mut())?;
        self.after_set(info)
    }

    pub fn start(&mut self) -> Result<(), SaneError> {
        // SAFETY: open handle
        check(&self.lib, "sane_start", unsafe { (self.lib.start)(self.h) })
    }

    pub fn parameters(&self) -> Result<SANE_Parameters, SaneError> {
        let mut p = SANE_Parameters::default();
        // SAFETY: valid out pointer
        check(&self.lib, "sane_get_parameters", unsafe {
            (self.lib.get_parameters)(self.h, &mut p)
        })?;
        Ok(p)
    }

    pub fn read(&mut self, buf: &mut [u8]) -> Result<Read, SaneError> {
        let mut len: SANE_Int = 0;
        let max = buf.len().min(i32::MAX as usize) as SANE_Int;
        // SAFETY: buf is valid for `max` bytes
        let s = unsafe { (self.lib.read)(self.h, buf.as_mut_ptr(), max, &mut len) };
        if s == SANE_STATUS_EOF {
            return Ok(Read::Eof);
        }
        check(&self.lib, "sane_read", s)?;
        Ok(Read::Data((len.max(0) as usize).min(buf.len())))
    }

    pub fn cancel(&mut self) {
        // SAFETY: open handle; cancel is always allowed
        unsafe { (self.lib.cancel)(self.h) }
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        // SAFETY: open handle, closed exactly once
        unsafe { (self.lib.close)(self.h) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, kind: &str) -> DeviceEntry {
        DeviceEntry {
            name: name.into(),
            vendor: "Canon".into(),
            model: "LiDE 400".into(),
            kind: kind.into(),
        }
    }

    #[test]
    fn prefers_local_backend() {
        let l = vec![
            entry("escl:http://localhost:60000", "platen scanner"),
            entry("airscan:e0:Canon LiDE 400 (USB)", "eSCL"),
            entry("v4l:/dev/video0", "virtual device"),
            entry("pixma:04A91912_123456", "multi-function peripheral"),
        ];
        assert_eq!(
            choose_device(&l, None).unwrap().name,
            "pixma:04A91912_123456"
        );
        assert_eq!(
            choose_device(&l, Some("airscan:e0:Canon LiDE 400 (USB)"))
                .unwrap()
                .name,
            "airscan:e0:Canon LiDE 400 (USB)"
        );
        assert!(choose_device(&l, Some("pixma:other")).is_none());
        assert_eq!(
            choose_device(&l[..2], None).unwrap().name,
            "escl:http://localhost:60000"
        );
        assert!(choose_device(&l[2..3], None).is_none());
    }

    #[test]
    fn parses_descriptors() {
        let name = CString::new("resolution").unwrap();
        let title = CString::new("Scan resolution").unwrap();
        let words: [SANE_Word; 4] = [3, 75, 150, 300];
        let d = SANE_Option_Descriptor {
            name: name.as_ptr(),
            title: title.as_ptr(),
            desc: std::ptr::null(),
            type_: SANE_TYPE_INT,
            unit: SANE_UNIT_DPI,
            size: 4,
            cap: SANE_CAP_SOFT_SELECT | SANE_CAP_SOFT_DETECT,
            constraint_type: SANE_CONSTRAINT_WORD_LIST,
            constraint: SANE_Constraint {
                word_list: words.as_ptr(),
            },
        };
        let o = unsafe { parse_descriptor(2, &d) }.unwrap();
        assert_eq!(o.name, "resolution");
        assert_eq!(o.kind, ValueType::Int);
        assert_eq!(o.constraint, Constraint::WordList(vec![75.0, 150.0, 300.0]));
        assert!(o.readable() && o.active());

        let range = SANE_Range {
            min: 0,
            max: fix(216.069),
            quant: 0,
        };
        let brx = CString::new("br-x").unwrap();
        let d = SANE_Option_Descriptor {
            name: brx.as_ptr(),
            title: std::ptr::null(),
            desc: std::ptr::null(),
            type_: SANE_TYPE_FIXED,
            unit: SANE_UNIT_MM,
            size: 4,
            cap: SANE_CAP_SOFT_SELECT | SANE_CAP_SOFT_DETECT | SANE_CAP_INACTIVE,
            constraint_type: SANE_CONSTRAINT_RANGE,
            constraint: SANE_Constraint { range: &range },
        };
        let o = unsafe { parse_descriptor(5, &d) }.unwrap();
        assert!(!o.active());
        match o.constraint {
            Constraint::Range { min, max, .. } => {
                assert_eq!(min, 0.0);
                assert!((max - 216.069).abs() < 1e-4);
            }
            c => panic!("{c:?}"),
        }

        let modes = [
            CString::new("Color").unwrap(),
            CString::new("Gray").unwrap(),
        ];
        let list = [modes[0].as_ptr(), modes[1].as_ptr(), std::ptr::null()];
        let mode = CString::new("mode").unwrap();
        let d = SANE_Option_Descriptor {
            name: mode.as_ptr(),
            title: std::ptr::null(),
            desc: std::ptr::null(),
            type_: SANE_TYPE_STRING,
            unit: SANE_UNIT_NONE,
            size: 32,
            cap: SANE_CAP_SOFT_SELECT | SANE_CAP_SOFT_DETECT,
            constraint_type: SANE_CONSTRAINT_STRING_LIST,
            constraint: SANE_Constraint {
                string_list: list.as_ptr(),
            },
        };
        let o = unsafe { parse_descriptor(1, &d) }.unwrap();
        assert_eq!(
            o.constraint,
            Constraint::StringList(vec!["Color".into(), "Gray".into()])
        );
        assert!(unsafe { parse_descriptor(1, std::ptr::null()) }.is_none());
    }
}
