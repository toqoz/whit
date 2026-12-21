//! The app owns the process hook. Only the debug clients attach a LogBox.
use crate::WhitLogSink;
use std::{panic, sync::OnceLock, thread};
use whit_tracing::native::{PanicOptions, PanicReporter};

#[uniffi::export]
pub fn install_catalog_panic_reports(sink: Box<dyn WhitLogSink>) -> bool {
    static INSTALLED: OnceLock<()> = OnceLock::new();
    if thread::panicking() || INSTALLED.get().is_some() {
        return false;
    }
    // Omit the payload before it reaches either platform's system logger.
    let options = PanicOptions {
        message: cfg!(debug_assertions),
        ..PanicOptions::default()
    };
    let Ok(reporter) = PanicReporter::start(options, move |line| sink.write_line(line).is_ok())
    else {
        return false;
    };
    if INSTALLED.set(()).is_err() {
        return false;
    }
    // The previous hook can print the message independently of the sink.
    #[cfg(debug_assertions)]
    let previous = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        reporter.report(info);
        #[cfg(debug_assertions)]
        previous(info);
    }));
    // CI builds a separate Release fixture. No runtime flag can trigger this.
    #[cfg(not(debug_assertions))]
    if option_env!("WHIT_CATALOG_CI_PANIC") == Some("1") {
        #[inline(never)]
        fn probe() {
            panic!("Catalog release probe");
        }
        let _ = panic::catch_unwind(probe);
    }
    true
}

/// A recoverable panic for the debug clients' LogBox demonstration.
#[uniffi::export]
pub fn demo_catalog_panic() {
    #[cfg(debug_assertions)]
    let _ = panic::catch_unwind(|| {
        panic!("Catalog LogBox demo");
    });
}
