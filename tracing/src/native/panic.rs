use super::LogQueue;
use std::backtrace::Backtrace;
use std::cell::Cell;
use std::io;
use std::panic::PanicHookInfo;

/// Select local panic details independently of tracing. Applications decide
/// which builds may expose these details before starting the reporter.
#[derive(Clone, Copy, Debug)]
pub struct PanicOptions {
    /// Source basename, line and column.
    pub location: bool,
    /// String payloads may contain application data.
    pub message: bool,
    /// Capture even with RUST_BACKTRACE=0. Symbols can include source paths
    /// independently of the location setting.
    pub backtrace: bool,
}

impl Default for PanicOptions {
    fn default() -> Self {
        Self {
            location: true,
            message: true,
            backtrace: cfg!(debug_assertions),
        }
    }
}

/// A dedicated, bounded queue for local panic details. This never replaces
/// a panic hook or calls a previous hook. Delivery is best effort and may
/// be lost if the process exits before the worker runs.
pub struct PanicReporter {
    options: PanicOptions,
    queue: Option<LogQueue<Report>>,
}

thread_local! {
    static REPORTER_THREAD: Cell<bool> = const { Cell::new(false) };
}

impl PanicReporter {
    /// The sink receives single lines on a worker thread. Returning false
    /// stops delivery. Disabling all fields starts no thread.
    pub fn start(
        options: PanicOptions,
        mut sink: impl FnMut(String) -> bool + Send + 'static,
    ) -> io::Result<Self> {
        let queue = if options.location || options.message || options.backtrace {
            Some(LogQueue::start(move |report: Report| {
                // This thread belongs to this sink for its entire lifetime.
                // A panic during symbolization or logging must not feed it again.
                REPORTER_THREAD.set(true);
                report.deliver(&mut sink)
            })?)
        } else {
            None
        };
        Ok(Self { options, queue })
    }

    /// Call from the application's panic hook before unwinding. Only capture
    /// data here. Symbolization, formatting and native callbacks run later.
    pub fn report(&self, info: &PanicHookInfo<'_>) {
        let Some(queue) = &self.queue else { return };
        if REPORTER_THREAD.try_with(Cell::get).unwrap_or(true) {
            return;
        }
        let location = info
            .location()
            .filter(|_| self.options.location)
            .map(|loc| {
                let file = loc.file().rsplit(['/', '\\']).next().unwrap_or_default();
                (bounded(file, 160), loc.line(), loc.column())
            });
        let message = self.options.message.then(|| {
            let payload = info.payload();
            let text = payload
                .downcast_ref::<&str>()
                .copied()
                .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
                .unwrap_or("<non-string>");
            bounded(text, 768)
        });
        queue.try_send(Report {
            location,
            message,
            backtrace: self.options.backtrace.then(Backtrace::force_capture),
        });
    }
}

// Leave room for field names and numbers within one 1 KiB native log line.
fn bounded(text: &str, limit: usize) -> String {
    if text.len() <= limit {
        return text.to_owned();
    }
    let end = text.floor_char_boundary(limit - '…'.len_utf8());
    let mut clipped = text[..end].to_owned();
    clipped.push('…');
    clipped
}

struct Report {
    location: Option<(String, u32, u32)>,
    message: Option<String>,
    backtrace: Option<Backtrace>,
}

impl Report {
    fn deliver(self, sink: &mut impl FnMut(String) -> bool) -> bool {
        let mut line = String::from("rust.panic");
        if let Some((file, line_no, column)) = self.location {
            line.push_str(&format!(" file={file} line={line_no} column={column}"));
        }
        if let Some(message) = self.message {
            line.push_str(" message=");
            line.push_str(&message);
        }
        if !sink(line.replace(char::is_control, " ")) {
            return false;
        }
        if let Some(backtrace) = self.backtrace {
            for frame in backtrace.to_string().lines().take(128) {
                let text = bounded(frame.trim(), 1000).replace(char::is_control, " ");
                if !sink(format!("rust.backtrace {text}")) {
                    return false;
                }
            }
        }
        true
    }
}
