//! One-shot simulator probe for a single escaping report, never shared between runs.
//! All Rust stamps are nanoseconds since begin_report. One worker delivers all lines.
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::time::Instant;

static START: OnceLock<Instant> = OnceLock::new();
pub static SUBMIT: AtomicU64 = AtomicU64::new(0);
pub static PICKUP: AtomicU64 = AtomicU64::new(0);
pub static SCAN: AtomicU64 = AtomicU64::new(0);
pub static SCANNED: AtomicU64 = AtomicU64::new(0);
static INDEX: AtomicUsize = AtomicUsize::new(0);
static LINES: [(AtomicU64, AtomicU64); 129] =
    [const { (AtomicU64::new(0), AtomicU64::new(0)) }; 129];

pub fn start() {
    let _ = START.set(Instant::now());
}

pub fn now() -> u64 {
    START.get().map_or(0, |t| t.elapsed().as_nanos() as u64)
}

pub fn stamp(field: &AtomicU64) {
    field.store(now(), Relaxed);
}

pub fn write(f: impl FnOnce() -> bool) -> bool {
    let index = INDEX.fetch_add(1, Relaxed);
    let Some((enter, leave)) = LINES.get(index) else {
        return f();
    };
    stamp(enter);
    let ok = f();
    stamp(leave);
    ok
}

pub fn finish(begin: u64, end: u64, timeout: bool) {
    // Emit only after the timed wait. Never print line contents or a panic payload.
    let lines: Vec<_> = LINES
        .iter()
        .take(INDEX.load(Relaxed))
        .map(|(a, b)| [a.load(Relaxed), b.load(Relaxed)])
        .collect();
    let stats = format!(
        "WHIT_NS pid={} submit={} pickup={} scan={} scanned={} begin={begin} end={end} timeout={timeout} lines={lines:?}",
        std::process::id(),
        SUBMIT.load(Relaxed),
        PICKUP.load(Relaxed),
        SCAN.load(Relaxed),
        SCANNED.load(Relaxed)
    );
    eprintln!("{stats}");
}
