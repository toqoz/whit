//! Optional UniFFI runtime alias. Preserve UniFFI's normal exception messages.
//! The redacted adapter composes this same boundary with its payload policy.
#![forbid(unsafe_code)]

pub use upstream::*;
use whit_uniffi::boundary;

/// Synchronous exports only. UniFFI catches the unwind and builds its status
/// before we wait. A conversion error can also set UnexpectedError, so discard
/// pending reports whenever the callback returned, including any Err.
pub fn rust_call<F, R>(out: &mut RustCallStatus, callback: F) -> R
where
    F: std::panic::UnwindSafe + FnOnce() -> std::result::Result<R, RustCallError>,
    R: FfiDefault,
{
    boundary::synchronous(|| {
        upstream::rust_call(out, move || {
            let result = callback();
            boundary::returned();
            result
        })
    })
}

pub mod ffi {
    pub use crate::rust_call;
    pub use upstream::ffi::*;
}
