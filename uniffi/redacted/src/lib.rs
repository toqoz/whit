//! Optional UniFFI runtime alias for components that keep unexpected error
//! messages on the Rust side. See the README for the scope of this policy.
#![deny(unsafe_code)]

pub use ffi::{
    rust_future_complete, uniffi_rustbuffer_alloc, uniffi_rustbuffer_free,
    uniffi_rustbuffer_from_bytes, uniffi_rustbuffer_reserve,
};
pub use upstream::*;

// Only inspect buffers returned by UniFFI, never free caller-supplied memory.
// An empty UnexpectedError keeps the standard foreign "Rust panic" fallback.
fn filtered<T>(out: &mut RustCallStatus, call: impl FnOnce(&mut RustCallStatus) -> T) -> T {
    let mut status = RustCallStatus::default();
    let value = call(&mut status);
    if status.code == RustCallStatusCode::UnexpectedError {
        std::mem::take(&mut *status.error_buf).destroy();
    }
    *out = status;
    value
}

/// Used by synchronous scaffolding, including object methods.
pub fn rust_call<F, R>(out: &mut RustCallStatus, callback: F) -> R
where
    F: std::panic::UnwindSafe + FnOnce() -> std::result::Result<R, RustCallError>,
    R: FfiDefault,
{
    filtered(out, |status| upstream::rust_call(status, callback))
}

/// Entry points used by setup_scaffolding! in UniFFI 0.33.0.
pub mod ffi {
    use super::filtered;
    pub use crate::rust_call;
    pub use upstream::ffi::*;

    /// Async errors are returned at completion, after the original call.
    ///
    /// # Safety
    /// The handle must refer to a live Rust future with FFI return type T.
    /// All requirements of upstream::ffi::rust_future_complete apply.
    #[allow(unsafe_code)]
    pub unsafe fn rust_future_complete<T: FfiDefault>(
        handle: Handle,
        out: &mut RustCallStatus,
    ) -> T {
        // SAFETY: We forward the original handle and type under the same
        // contract. Only the destination of the returned status changes.
        filtered(out, |status| unsafe {
            upstream::ffi::rust_future_complete::<T>(handle, status)
        })
    }

    pub fn uniffi_rustbuffer_alloc(size: u64, out: &mut RustCallStatus) -> RustBuffer {
        filtered(out, |s| upstream::ffi::uniffi_rustbuffer_alloc(size, s))
    }

    pub fn uniffi_rustbuffer_from_bytes(
        bytes: ForeignBytes,
        out: &mut RustCallStatus,
    ) -> RustBuffer {
        filtered(out, |s| {
            upstream::ffi::uniffi_rustbuffer_from_bytes(bytes, s)
        })
    }

    pub fn uniffi_rustbuffer_free(buf: RustBuffer, out: &mut RustCallStatus) {
        filtered(out, |s| upstream::ffi::uniffi_rustbuffer_free(buf, s))
    }

    pub fn uniffi_rustbuffer_reserve(
        buf: RustBuffer,
        additional: u64,
        out: &mut RustCallStatus,
    ) -> RustBuffer {
        filtered(out, |s| {
            upstream::ffi::uniffi_rustbuffer_reserve(buf, additional, s)
        })
    }
}
