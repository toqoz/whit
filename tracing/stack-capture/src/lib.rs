//! Collect return addresses for Whit's panic reporter.
#![deny(unsafe_code)]

const LIMIT: usize = 128;

// Keep this a positive list. In particular, Win32 can walk the stack
// through DbgHelp, which requires external synchronization.
const LIBUNWIND: bool = cfg!(all(
    unix,
    not(miri),
    any(
        target_os = "linux",
        target_os = "android",
        target_os = "macos",
        all(target_os = "ios", not(target_arch = "arm")),
    ),
));

/// Capture up to 128 nonzero IPs without taking the symbol resolver's
/// mutex. Return no frames on platforms without an audited backend.
pub fn capture() -> Vec<usize> {
    if !LIBUNWIND {
        return Vec::new();
    }
    let mut ips = Vec::with_capacity(LIMIT);
    // SAFETY: backtrace 0.3.77 src/backtrace/mod.rs selects libunwind.rs
    // on the targets above. _Unwind_Backtrace walks the calling thread
    // with its own cursor and synchronously invokes this local callback.
    // We only read the current IP (_Unwind_GetIP or _Unwind_VRS_Get on
    // 32-bit ARM). No frame escapes and no shared symbol cache is accessed.
    // The callback cannot panic or grow the preallocated vector.
    #[allow(unsafe_code)]
    unsafe {
        backtrace::trace_unsynchronized(|frame| {
            let ip = frame.ip() as usize;
            if ip != 0 {
                ips.push(ip);
            }
            ips.len() < LIMIT
        });
    }
    ips
}

#[cfg(test)]
mod tests {
    use super::*;

    #[inline(never)]
    fn deep_stack(depth: usize) -> Vec<usize> {
        if depth == 0 {
            return capture();
        }
        let ips = deep_stack(depth - 1);
        std::hint::black_box(depth); // Retain the caller in optimized builds.
        ips
    }

    #[test]
    fn captures_are_independent_and_bounded() {
        if !LIBUNWIND {
            assert!(capture().is_empty());
            return;
        }
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    let ips = deep_stack(LIMIT + 1);
                    assert_eq!(ips.len(), LIMIT);
                    assert!(!ips.contains(&0));
                });
            }
        });
    }
}
