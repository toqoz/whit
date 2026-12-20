//! Call the actual scaffolding emitted by UniFFI, including future completion.
//! A change in how the macros resolve their runtime must fail this test.
extern crate whit_uniffi_redacted as uniffi;

use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicBool, Ordering};
use uniffi::{RustBuffer, RustCallStatus, RustCallStatusCode, RustFuturePoll};

uniffi::setup_scaffolding!();

#[derive(Debug, uniffi::Error)]
pub enum Problem {
    Missing,
}
impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("missing")
    }
}
impl std::error::Error for Problem {}

#[uniffi::export]
pub fn example(mode: u8) -> Result<u32, Problem> {
    match mode {
        0 => Ok(42),
        1 => Err(Problem::Missing),
        2 => panic!("private data"),
        _ => std::panic::panic_any(String::from("private data")),
    }
}

#[uniffi::export]
pub async fn later(mode: u8) -> Result<u32, Problem> {
    example(mode)
}

#[uniffi::export]
pub fn decode(_input: Option<u32>) {}

fn check(mode: u8, result: u32, status: RustCallStatus) {
    let bytes = ManuallyDrop::into_inner(status.error_buf).destroy_into_vec();
    match mode {
        0 => {
            assert_eq!(result, 42);
            assert_eq!(status.code, RustCallStatusCode::Success);
            assert!(bytes.is_empty());
        }
        1 => {
            assert_eq!(status.code, RustCallStatusCode::Error);
            assert_eq!(bytes, 1_i32.to_be_bytes());
        }
        _ => {
            assert_eq!(status.code, RustCallStatusCode::UnexpectedError);
            assert!(bytes.is_empty(), "unexpected error crossed the ABI");
        }
    }
}

#[test]
fn sync_exports_keep_only_declared_errors() {
    for mode in 0..4 {
        let mut status = RustCallStatus::default();
        let result = uniffi_whit_uniffi_redacted_fn_func_example(mode, &mut status);
        check(mode, result, status);
    }
}

#[test]
fn unexpected_lift_failures_are_also_private() {
    let mut status = RustCallStatus::default();
    uniffi_whit_uniffi_redacted_fn_func_decode(RustBuffer::from_vec(vec![0xff]), &mut status);
    check(2, 0, status);
}

#[test]
fn async_exports_keep_only_declared_errors() {
    static READY: AtomicBool = AtomicBool::new(false);
    extern "C" fn ready(_: u64, state: RustFuturePoll) {
        READY.store(state == RustFuturePoll::Ready, Ordering::SeqCst);
    }
    for mode in 0..4 {
        let handle = uniffi_whit_uniffi_redacted_fn_func_later(mode);
        let mut status = RustCallStatus::default();
        // SAFETY: later returns u32, is ready on its first poll and owns one
        // handle. Complete exactly once before releasing that same handle.
        let result = unsafe {
            ffi_whit_uniffi_redacted_rust_future_poll_u32(handle.clone(), ready, 0);
            assert!(READY.swap(false, Ordering::SeqCst));
            let result =
                ffi_whit_uniffi_redacted_rust_future_complete_u32(handle.clone(), &mut status);
            ffi_whit_uniffi_redacted_rust_future_free_u32(handle);
            result
        };
        check(mode, result, status);
    }
}

#[test]
fn cancellation_is_preserved() {
    let handle = uniffi_whit_uniffi_redacted_fn_func_later(0);
    let mut status = RustCallStatus::default();
    // SAFETY: This is the u32 future just created. Cancel it before
    // polling, then complete and free it exactly once.
    unsafe {
        ffi_whit_uniffi_redacted_rust_future_cancel_u32(handle.clone());
        ffi_whit_uniffi_redacted_rust_future_complete_u32(handle.clone(), &mut status);
        ffi_whit_uniffi_redacted_rust_future_free_u32(handle);
    }
    assert_eq!(status.code, RustCallStatusCode::Cancelled);
    ManuallyDrop::into_inner(status.error_buf).destroy();
}
