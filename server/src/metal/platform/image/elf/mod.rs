//! Bounds exported by the selected fixed ELF image layout.

use core::ops::Range;

pub(in crate::metal::platform) fn extent() -> Range<usize> {
    // These boundaries describe the final linked image, including the platform
    // sections supplied by its consumer. No Rust object spans that interval.
    unsafe extern "C" {
        static _kernel_base: u8;
        static _kernel_edge: u8;
    }
    (&raw const _kernel_base).addr()..(&raw const _kernel_edge).addr()
}

pub(in crate::metal::platform) fn major_stack() -> Range<usize> {
    unsafe extern "C" {
        static _major_stack_start: u8;
        static _major_stack_end: u8;
    }
    (&raw const _major_stack_start).addr()..(&raw const _major_stack_end).addr()
}

/// The trusted image, not the DTB header, defines its readable input window.
pub(in crate::metal::platform) fn dtb_window() -> Range<usize> {
    unsafe extern "C" {
        static DTB_WINDOW_START: u8;
        static DTB_WINDOW_END: u8;
    }
    (&raw const DTB_WINDOW_START).addr()..(&raw const DTB_WINDOW_END).addr()
}
