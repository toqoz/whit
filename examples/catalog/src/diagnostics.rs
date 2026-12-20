//! The app owns the process hook. Only the debug clients attach a LogBox.
use crate::WhitLogSink;
use std::{panic, sync::OnceLock, thread};
use whit_tracing::native::{PanicOptions, PanicReporter};

#[uniffi::export]
pub fn install_catalog_panic_reports(sink: Box<dyn WhitLogSink>) -> bool {
    static INSTALLED: OnceLock<()> = OnceLock::new();
    if !cfg!(debug_assertions) || thread::panicking() || INSTALLED.get().is_some() {
        return false;
    }
    let Ok(reporter) = PanicReporter::start(PanicOptions::default(), move |line| {
        sink.write_line(line).is_ok()
    }) else {
        return false;
    };
    if INSTALLED.set(()).is_err() {
        return false;
    }
    let previous = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        reporter.report(info);
        previous(info);
    }));
    true
}

/// A recoverable panic for the debug clients' LogBox demonstration.
#[uniffi::export]
pub fn demo_catalog_panic() {
    #[cfg(debug_assertions)]
    let _ = panic::catch_unwind(|| panic!("Catalog LogBox demo"));
}
