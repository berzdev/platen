//! Raw SANE 1.x C API (`sane/sane.h`), loaded at run time.
//!
//! The types mirror sane.h exactly (SANE standard version 1.0, as shipped by sane-backends
//! 1.0.x … 1.4). libsane is opened with `dlopen` instead of being linked, so platend builds
//! without libsane-dev and still starts (reporting "SANE not installed") on a machine without it.

#![allow(non_camel_case_types, dead_code)]

use std::os::raw::{c_char, c_int, c_void};

pub type SANE_Byte = u8;
pub type SANE_Word = i32;
pub type SANE_Bool = SANE_Word;
pub type SANE_Int = SANE_Word;
pub type SANE_Char = c_char;
pub type SANE_String_Const = *const SANE_Char;
pub type SANE_Handle = *mut c_void;
pub type SANE_Fixed = SANE_Word;

pub const SANE_FALSE: SANE_Bool = 0;
pub const SANE_TRUE: SANE_Bool = 1;
pub const SANE_FIXED_SCALE_SHIFT: u32 = 16;

// C enums are `int`
pub type SANE_Status = c_int;
pub const SANE_STATUS_GOOD: SANE_Status = 0;
pub const SANE_STATUS_UNSUPPORTED: SANE_Status = 1;
pub const SANE_STATUS_CANCELLED: SANE_Status = 2;
pub const SANE_STATUS_DEVICE_BUSY: SANE_Status = 3;
pub const SANE_STATUS_INVAL: SANE_Status = 4;
pub const SANE_STATUS_EOF: SANE_Status = 5;
pub const SANE_STATUS_JAMMED: SANE_Status = 6;
pub const SANE_STATUS_NO_DOCS: SANE_Status = 7;
pub const SANE_STATUS_COVER_OPEN: SANE_Status = 8;
pub const SANE_STATUS_IO_ERROR: SANE_Status = 9;
pub const SANE_STATUS_NO_MEM: SANE_Status = 10;
pub const SANE_STATUS_ACCESS_DENIED: SANE_Status = 11;

pub type SANE_Value_Type = c_int;
pub const SANE_TYPE_BOOL: SANE_Value_Type = 0;
pub const SANE_TYPE_INT: SANE_Value_Type = 1;
pub const SANE_TYPE_FIXED: SANE_Value_Type = 2;
pub const SANE_TYPE_STRING: SANE_Value_Type = 3;
pub const SANE_TYPE_BUTTON: SANE_Value_Type = 4;
pub const SANE_TYPE_GROUP: SANE_Value_Type = 5;

pub type SANE_Unit = c_int;
pub const SANE_UNIT_NONE: SANE_Unit = 0;
pub const SANE_UNIT_PIXEL: SANE_Unit = 1;
pub const SANE_UNIT_BIT: SANE_Unit = 2;
pub const SANE_UNIT_MM: SANE_Unit = 3;
pub const SANE_UNIT_DPI: SANE_Unit = 4;
pub const SANE_UNIT_PERCENT: SANE_Unit = 5;
pub const SANE_UNIT_MICROSECOND: SANE_Unit = 6;

#[repr(C)]
pub struct SANE_Device {
    pub name: SANE_String_Const,
    pub vendor: SANE_String_Const,
    pub model: SANE_String_Const,
    pub type_: SANE_String_Const,
}

pub const SANE_CAP_SOFT_SELECT: SANE_Int = 1 << 0;
pub const SANE_CAP_HARD_SELECT: SANE_Int = 1 << 1;
pub const SANE_CAP_SOFT_DETECT: SANE_Int = 1 << 2;
pub const SANE_CAP_EMULATED: SANE_Int = 1 << 3;
pub const SANE_CAP_AUTOMATIC: SANE_Int = 1 << 4;
pub const SANE_CAP_INACTIVE: SANE_Int = 1 << 5;
pub const SANE_CAP_ADVANCED: SANE_Int = 1 << 6;

pub const SANE_INFO_INEXACT: SANE_Int = 1 << 0;
pub const SANE_INFO_RELOAD_OPTIONS: SANE_Int = 1 << 1;
pub const SANE_INFO_RELOAD_PARAMS: SANE_Int = 1 << 2;

pub type SANE_Constraint_Type = c_int;
pub const SANE_CONSTRAINT_NONE: SANE_Constraint_Type = 0;
pub const SANE_CONSTRAINT_RANGE: SANE_Constraint_Type = 1;
pub const SANE_CONSTRAINT_WORD_LIST: SANE_Constraint_Type = 2;
pub const SANE_CONSTRAINT_STRING_LIST: SANE_Constraint_Type = 3;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct SANE_Range {
    pub min: SANE_Word,
    pub max: SANE_Word,
    pub quant: SANE_Word,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub union SANE_Constraint {
    /// NULL-terminated list
    pub string_list: *const SANE_String_Const,
    /// first element is the number of following elements
    pub word_list: *const SANE_Word,
    pub range: *const SANE_Range,
}

#[repr(C)]
pub struct SANE_Option_Descriptor {
    pub name: SANE_String_Const,
    pub title: SANE_String_Const,
    pub desc: SANE_String_Const,
    pub type_: SANE_Value_Type,
    pub unit: SANE_Unit,
    pub size: SANE_Int,
    pub cap: SANE_Int,
    pub constraint_type: SANE_Constraint_Type,
    pub constraint: SANE_Constraint,
}

pub type SANE_Action = c_int;
pub const SANE_ACTION_GET_VALUE: SANE_Action = 0;
pub const SANE_ACTION_SET_VALUE: SANE_Action = 1;
pub const SANE_ACTION_SET_AUTO: SANE_Action = 2;

pub type SANE_Frame = c_int;
pub const SANE_FRAME_GRAY: SANE_Frame = 0;
pub const SANE_FRAME_RGB: SANE_Frame = 1;
pub const SANE_FRAME_RED: SANE_Frame = 2;
pub const SANE_FRAME_GREEN: SANE_Frame = 3;
pub const SANE_FRAME_BLUE: SANE_Frame = 4;

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct SANE_Parameters {
    pub format: SANE_Frame,
    pub last_frame: SANE_Bool,
    pub bytes_per_line: SANE_Int,
    pub pixels_per_line: SANE_Int,
    /// -1 when unknown (e.g. sheet-fed scanners)
    pub lines: SANE_Int,
    pub depth: SANE_Int,
}

pub type SANE_Auth_Callback =
    Option<unsafe extern "C" fn(SANE_String_Const, *mut SANE_Char, *mut SANE_Char)>;

/// Function pointers of a loaded libsane. The `Library` is kept alive alongside.
pub struct Lib {
    _lib: libloading::Library,
    pub init: unsafe extern "C" fn(*mut SANE_Int, SANE_Auth_Callback) -> SANE_Status,
    pub exit: unsafe extern "C" fn(),
    pub get_devices: unsafe extern "C" fn(*mut *mut *const SANE_Device, SANE_Bool) -> SANE_Status,
    pub open: unsafe extern "C" fn(SANE_String_Const, *mut SANE_Handle) -> SANE_Status,
    pub close: unsafe extern "C" fn(SANE_Handle),
    pub get_option_descriptor:
        unsafe extern "C" fn(SANE_Handle, SANE_Int) -> *const SANE_Option_Descriptor,
    pub control_option: unsafe extern "C" fn(
        SANE_Handle,
        SANE_Int,
        SANE_Action,
        *mut c_void,
        *mut SANE_Int,
    ) -> SANE_Status,
    pub get_parameters: unsafe extern "C" fn(SANE_Handle, *mut SANE_Parameters) -> SANE_Status,
    pub start: unsafe extern "C" fn(SANE_Handle) -> SANE_Status,
    pub read:
        unsafe extern "C" fn(SANE_Handle, *mut SANE_Byte, SANE_Int, *mut SANE_Int) -> SANE_Status,
    pub cancel: unsafe extern "C" fn(SANE_Handle),
    pub set_io_mode: unsafe extern "C" fn(SANE_Handle, SANE_Bool) -> SANE_Status,
    pub strstatus: unsafe extern "C" fn(SANE_Status) -> SANE_String_Const,
}

impl Lib {
    /// Load `libsane.so.1` (fallback `libsane.so`).
    pub fn load() -> Result<Lib, String> {
        let mut errors = Vec::new();
        for name in ["libsane.so.1", "libsane.so"] {
            // SAFETY: loading libsane runs its (trivial) initialisers; we trust the system lib
            match unsafe { libloading::Library::new(name) } {
                Ok(lib) => return Self::bind(lib).map_err(|e| format!("{name}: {e}")),
                Err(e) => errors.push(format!("{e}")),
            }
        }
        Err(errors.join("; "))
    }

    fn bind(lib: libloading::Library) -> Result<Lib, libloading::Error> {
        // SAFETY: the signatures match sane.h; the Library outlives the pointers (stored in Self)
        unsafe {
            macro_rules! sym {
                ($n:literal) => {
                    *lib.get($n)?
                };
            }
            Ok(Lib {
                init: sym!(b"sane_init\0"),
                exit: sym!(b"sane_exit\0"),
                get_devices: sym!(b"sane_get_devices\0"),
                open: sym!(b"sane_open\0"),
                close: sym!(b"sane_close\0"),
                get_option_descriptor: sym!(b"sane_get_option_descriptor\0"),
                control_option: sym!(b"sane_control_option\0"),
                get_parameters: sym!(b"sane_get_parameters\0"),
                start: sym!(b"sane_start\0"),
                read: sym!(b"sane_read\0"),
                cancel: sym!(b"sane_cancel\0"),
                set_io_mode: sym!(b"sane_set_io_mode\0"),
                strstatus: sym!(b"sane_strstatus\0"),
                _lib: lib,
            })
        }
    }
}

/// `SANE_FIX(v)`
pub fn fix(v: f64) -> SANE_Fixed {
    (v * (1u32 << SANE_FIXED_SCALE_SHIFT) as f64).round() as SANE_Fixed
}

/// `SANE_UNFIX(v)`
pub fn unfix(v: SANE_Fixed) -> f64 {
    v as f64 / (1u32 << SANE_FIXED_SCALE_SHIFT) as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_conversion() {
        assert_eq!(fix(1.0), 65536);
        assert_eq!(fix(-1.5), -98304);
        assert_eq!(unfix(65536 * 216 + 4522), 216.06900024414062);
        // the LiDE 400 bed width round-trips within 1/65536 mm
        assert!((unfix(fix(216.069)) - 216.069).abs() < 1e-4);
        assert_eq!(unfix(fix(0.0)), 0.0);
    }

    #[test]
    fn layout_matches_c() {
        // 64-bit Linux: 3 pointers + 5 ints (+4 padding) + 1 pointer
        #[cfg(target_pointer_width = "64")]
        assert_eq!(std::mem::size_of::<SANE_Option_Descriptor>(), 56);
        assert_eq!(std::mem::size_of::<SANE_Parameters>(), 24);
        assert_eq!(std::mem::size_of::<SANE_Range>(), 12);
    }
}
