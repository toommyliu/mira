#![no_std]
#![expect(clippy::missing_safety_doc, reason = "upstream rquickjs FFI bindings")]
#![allow(non_upper_case_globals, non_camel_case_types, non_snake_case)]

use core::ptr;

pub const SIZE_T_ERROR: &str =
    "conversion between C type 'size_t' and Rust type 'usize' overflowed.";

include!(concat!(
    env!("SYS_SRC"),
    "/bindings/",
    env!("TARGET"),
    ".rs"
));
include!(concat!(env!("SYS_SRC"), "/inlines/ptr_64.rs"));
include!(concat!(env!("SYS_SRC"), "/inlines/common.rs"));

unsafe extern "C" {
    pub fn JS_IsOutOfMemoryError(val: JSValue) -> bool;
}
