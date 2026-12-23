//! What the generated files use of the types Whit's macros generate, per
//! language. Keep this in step with the templates: a test checks every
//! entry against metadata from the macros.
use crate::config::Reserved;
use crate::{Action, Language, Live, Model};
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
}

/// The Whit types, members, Swift argument labels and enum fields that the
/// generated files use.
pub(crate) fn reserved(
    language: Language,
    omit_labels: bool,
    models: &[Model<'_>],
    actions: &[Action<'_>],
    lives: &[Live<'_>],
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
        for ty in [&store, &wake, &snapshot] {
            b.named(ty);
        }
        // Swift reaches the handle through the store's associated type.
        if swift {
            b.paths(n);
        } else {
            b.named(n);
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
        }
    }
    for a in actions {
        let n = a.name;
        let command = format!("{n}Command");
        let outcome = format!("{n}Outcome");
        let invocation = format!("{n}Invocation");
        b.named(&command);
        b.named(&invocation);
        b.named(&outcome);
        b.call(&command, "rejects_overlap", &[]);
        b.call(&command, "begin", &["input"]);
        b.call(&invocation, "execute", &[]);
        if a.traced {
            b.call(&invocation, "execute_traced", &["parent"]);
        }
        b.variant(&outcome, "Busy", &[]);
        b.variant(&outcome, "Failed", &["reason"]);
        if swift {
            let value: &[&str] = if a.output { &["value"] } else { &[] };
            b.variant(&outcome, "Success", value);
            b.variant(&outcome, "Indeterminate", &[]);
        }
    }
    for live in lives {
        let source = live.source;
        let listener = format!("{}ModelListener", live.name);
        b.named(source);
        b.named(&listener);
        b.call(&listener, "changed", &["state"]);
        b.call(source, "state", &[]);
        b.call(source, "add_model_listener", &["listener"]);
        b.call(source, "remove_model_listener", &["id"]);
        b.fields(live.state, &["sequence"]);
        b.fields(live.state, &live.input_names());
        if !live.inputs.is_empty() {
            b.call(source, "edit", &live.input_names());
        }
        for (used, method) in [
            (live.flush, "flush"),
            (live.closed, "is_closed"),
            (live.command.is_some(), "command"),
        ] {
            if used {
                b.call(source, method, &[]);
            }
        }
    }
    if trace || actions.iter().any(|a| a.traced) {
        b.named("WhitTrace");
        b.call("WhitTrace", "new", &["operation", "parent"]);
        b.call("WhitTrace", "event", &["name"]);
        if swift {
            b.named("WhitLogSink");
            b.call("WhitLogSink", "write_line", &["line"]);
        }
    }
    b.reserved
}
