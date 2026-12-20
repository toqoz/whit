//! What the generated files use of the types Whit's macros generate, per
//! language. Keep this in step with the templates: a test checks every
//! entry against metadata from the macros.
use crate::config::Reserved;
use crate::{Action, Language, Model};
use std::collections::BTreeSet;

struct Builder {
    reserved: Reserved,
    /// Whether Swift argument labels are part of the calls.
    labels: bool,
}

impl Builder {
    /// A type whose name the file spells.
    fn named(&mut self, ty: &str) {
        self.reserved.spelled.insert(ty.to_owned());
        self.paths(ty);
    }
    fn paths(&mut self, ty: &str) -> &mut BTreeSet<String> {
        self.reserved.types.entry(ty.to_owned()).or_default()
    }
    fn call(&mut self, ty: &str, method: &str, args: &[&str]) {
        let labels = self.labels;
        let paths = self.paths(ty);
        paths.insert(method.to_owned());
        if labels {
            paths.extend(args.iter().map(|a| format!("{method}.{a}")));
        }
    }
    fn fields(&mut self, ty: &str, fields: &[&str]) {
        self.paths(ty)
            .extend(fields.iter().map(|f| (*f).to_owned()));
    }
    fn variant(&mut self, ty: &str, variant: &str, fields: &[&str]) {
        let paths = self.paths(ty);
        paths.insert(variant.to_owned());
        paths.extend(fields.iter().map(|f| format!("{variant}.{f}")));
    }
    fn declares<const N: usize>(&mut self, names: [String; N]) {
        self.reserved.declared.extend(names);
    }
}

/// The Whit types, members, Swift argument labels and enum fields that the
/// generated files use, and the type names they declare.
pub(crate) fn reserved(
    language: Language,
    omit_labels: bool,
    models: &[Model<'_>],
    actions: &[Action<'_>],
    trace: bool,
) -> Reserved {
    let swift = language == Language::Swift;
    let mut b = Builder {
        reserved: Reserved::default(),
        labels: swift && !omit_labels,
    };
    for m in models {
        let n = m.name;
        let store = format!("{n}Store");
        let wake = format!("{n}Wake");
        let snapshot = format!("{n}Snapshot");
        for ty in [n, &store, &wake, &snapshot] {
            b.named(ty);
        }
        b.call(&wake, "wake", &[]);
        for method in [
            "default_debounce_ms",
            "default_keep_previous",
            "default_loading_delay_ms",
            "run_one",
            "wake_after_ms",
            "take_changed",
            "discard",
            "refresh",
        ] {
            b.call(&store, method, &[]);
        }
        b.call(&store, "set_waker", &["callback"]);
        b.call(&store, "set_paused", &["paused"]);
        if !swift {
            b.call(&store, "clear_waker", &[]);
        }
        b.call(n, "token", &[]);
        b.call(n, "snapshot", &["applied"]);
        b.call(n, "unsubscribe", &[]);
        b.fields(
            &snapshot,
            &["revision", "error", "previous", "reader_panicked"],
        );
        b.declares([format!("{n}Queries"), format!("{n}DriverWake")]);
        if m.position {
            b.declares([format!("{n}Position"), format!("{n}PositionSaver")]);
        }
        if swift {
            b.declares([
                format!("{n}Model"),
                format!("Whit{n}Store"),
                format!("Whit{n}Snapshot"),
            ]);
        }
        if m.paged {
            let rows = format!("{n}Rows");
            b.named(&rows);
            b.call(&store, "observe_at", &["filter", "anchor"]);
            b.call(
                n,
                "switch_filter",
                &["filter", "keep_previous", "debounce_ms"],
            );
            b.call(n, "visible", &["revision", "start", "end"]);
            if m.position {
                b.call(&store, "position_anchor", &["filter", "token"]);
                b.call(n, "position_at", &["revision", "index"]);
            }
            b.fields(&snapshot, &["updated", "loading"]);
            b.fields(
                &rows,
                &[
                    "items",
                    "has_before",
                    "has_after",
                    "anchor_index",
                    "anchor_exact",
                ],
            );
            if swift {
                b.declares([format!("Whit{n}Rows")]);
            }
        } else {
            let payload = format!("{n}Payload");
            let phase = format!("{n}Phase");
            b.named(&payload);
            if !swift {
                b.named(&phase);
            }
            b.call(&store, "prefetch", &["key"]);
            b.call(&store, "invalidate", &["key"]);
            b.call(&store, "observe", &["key", "debounce_ms", "keep_previous"]);
            b.call(n, "set_key", &["key"]);
            b.fields(&snapshot, &["payload", "phase"]);
            b.variant(&payload, "Missing", &[]);
            b.variant(&payload, "Unchanged", &[]);
            // Swift matches `updated(value:)`, Kotlin reads `Updated::value`.
            b.variant(&payload, "Updated", &["value"]);
            b.variant(&phase, "Queued", &[]);
            b.variant(&phase, "Fetching", &[]);
            if swift {
                b.declares([format!("Whit{n}Payload")]);
            }
        }
    }
    for a in actions {
        let n = a.name;
        let command = format!("{n}Command");
        let outcome = format!("{n}Outcome");
        b.named(&command);
        b.named(&outcome);
        b.call(&command, "rejects_overlap", &[]);
        b.call(&command, "run_command", &["input"]);
        if a.traced {
            b.call(&command, "run_command_traced", &["input", "parent"]);
        }
        b.variant(&outcome, "Busy", &[]);
        b.variant(&outcome, "Failed", &["reason"]);
        b.declares([format!("{n}Action")]);
        if swift {
            let value: &[&str] = if a.output { &["value"] } else { &[] };
            b.variant(&outcome, "Success", value);
            b.declares([
                format!("Whit{n}Command"),
                format!("Whit{n}Outcome"),
                format!("{n}ActionError"),
            ]);
        }
    }
    if trace || actions.iter().any(|a| a.traced) {
        b.named("WhitTrace");
        b.call("WhitTrace", "new", &["operation", "parent"]);
        b.call("WhitTrace", "event", &["name"]);
        if swift {
            b.named("WhitLogSink");
            b.call("WhitLogSink", "write_line", &["line"]);
            b.declares(["WhitTracing".to_owned(), "WhitSystemLog".to_owned()]);
        } else {
            b.declares(["WhitTraceElement".to_owned()]);
        }
    }
    b.reserved
}
