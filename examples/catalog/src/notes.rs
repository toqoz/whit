//! A note editor shared by the screens showing the same note.
use crate::edits;
use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use whit_query::{
    command::{CommandError, Invocation},
    live::Listeners,
};

#[derive(Clone, Debug, PartialEq, uniffi::Error)]
pub enum NoteFailure {
    Missing,
    EmptyTitle,
}

impl std::fmt::Display for NoteFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

#[derive(Clone, Default)]
struct Note {
    title: String,
    pinned: bool,
}

/// One account's notes. Memory stands in for the database here.
#[derive(Default, uniffi::Object)]
pub struct Notes {
    saved: Mutex<HashMap<u32, Note>>,
    editors: Mutex<HashMap<u32, Weak<NoteEditor>>>,
    /// Lets the host checks look at a write while it runs.
    held: Mutex<bool>,
    released: Condvar,
    merge: Mutex<bool>,
}

#[uniffi::export]
impl Notes {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        let notes = Self::default();
        let first = Note {
            title: "First".into(),
            pinned: false,
        };
        notes.saved.lock().unwrap().insert(1, first);
        Arc::new(notes)
    }

    /// The note's editor, the same one while anything still uses it.
    pub fn editor(self: Arc<Self>, id: u32) -> Result<Arc<NoteEditor>, NoteFailure> {
        let mut editors = self.editors.lock().unwrap();
        if let Some(editor) = editors.get(&id).and_then(Weak::upgrade)
            && !editor.is_closed()
        {
            return Ok(editor);
        }
        let note = self.saved.lock().unwrap().get(&id).cloned();
        let note = note.ok_or(NoteFailure::Missing)?;
        let editor = Arc::new_cyclic(|me| NoteEditor {
            id,
            notes: self.clone(),
            me: me.clone(),
            fields: Mutex::new(Fields {
                note,
                ..Fields::default()
            }),
            listeners: Listeners::default(),
        });
        editors.insert(id, Arc::downgrade(&editor));
        Ok(editor)
    }

    pub fn saved_title(&self, id: u32) -> Option<String> {
        self.saved.lock().unwrap().get(&id).map(|n| n.title.clone())
    }

    pub fn open_editors(&self) -> u32 {
        let editors = self.editors.lock().unwrap();
        editors.values().filter(|e| e.strong_count() > 0).count() as u32
    }

    pub fn hold_writes(&self, held: bool) {
        *self.held.lock().unwrap() = held;
        self.released.notify_all();
    }

    /// Merge titles typed at once instead of keeping the first.
    pub fn merge_titles(&self, merge: bool) {
        *self.merge.lock().unwrap() = merge;
    }
}

impl Notes {
    fn policy(&self) -> edits::Policy {
        if *self.merge.lock().unwrap() {
            edits::merge
        } else {
            edits::keep_outside
        }
    }

    fn wait(&self) {
        let held = self.held.lock().unwrap();
        drop(self.released.wait_while(held, |held| *held).unwrap());
    }
}

#[derive(Default)]
struct Fields {
    note: Note,
    busy: bool,
    closed: bool,
    sequence: u64,
}

impl Fields {
    /// Number the state under the lock, so that a late notification loses.
    fn state(&mut self) -> NoteState {
        self.sequence += 1;
        NoteState {
            sequence: self.sequence,
            title: self.note.title.clone(),
            pinned: self.note.pinned,
            busy: self.busy,
            closed: self.closed,
        }
    }
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct NoteState {
    pub sequence: u64,
    pub title: String,
    pub pinned: bool,
    /// An operation is running, so input is refused.
    pub busy: bool,
    pub closed: bool,
}

#[derive(uniffi::Object)]
pub struct NoteEditor {
    id: u32,
    notes: Arc<Notes>,
    me: Weak<NoteEditor>,
    fields: Mutex<Fields>,
    listeners: Listeners<NoteState>,
}

#[derive(Clone, Debug, PartialEq, uniffi::Enum)]
pub enum NoteOp {
    /// Save under a tidied title.
    Tidy,
    Delete,
}

#[whit_query_uniffi::command(Note, notify = external)]
fn run_note(editor: &NoteEditor, op: NoteOp) -> Option<Invocation<(), NoteFailure>> {
    let worker = editor.me.upgrade()?;
    let owner = worker.clone();
    {
        let mut fields = editor.lock();
        if fields.busy || fields.closed {
            return None;
        }
        fields.busy = true;
    }
    editor.notify();
    Some(
        Invocation::new(move || worker.run(op).map_err(CommandError::Failed)).on_release(
            move || {
                owner.lock().busy = false;
                owner.notify();
            },
        ),
    )
}

/// `NoteModel` in Swift and Kotlin.
#[whit_query_uniffi::live_model(Note)]
impl NoteEditor {
    pub fn state(&self) -> NoteState {
        self.lock().state()
    }

    /// `base_title` is what the field held before this edit.
    pub fn edit(&self, base_title: String, title: String, pinned: bool) -> NoteState {
        let mut fields = self.lock();
        if !fields.busy && !fields.closed {
            // Setting only the pin sends an equal pair, which leaves the title.
            let decide = self.notes.policy();
            fields.note.title = decide(&base_title, &title, &fields.note.title);
            fields.note.pinned = pinned;
        }
        let state = fields.state();
        drop(fields);
        self.listeners.notify(&state);
        state
    }

    pub fn flush(&self) -> Result<NoteState, NoteFailure> {
        self.save()?;
        Ok(self.state())
    }

    pub fn is_closed(&self) -> bool {
        self.lock().closed
    }

    pub fn command(self: Arc<Self>) -> Arc<NoteCommand> {
        NoteCommand::new(self)
    }
}

impl NoteEditor {
    fn lock(&self) -> MutexGuard<'_, Fields> {
        self.fields.lock().unwrap()
    }

    fn notify(&self) {
        let state = self.state();
        self.listeners.notify(&state);
    }

    fn save(&self) -> Result<(), NoteFailure> {
        let note = self.lock().note.clone();
        self.notes.wait();
        if note.title.trim().is_empty() {
            return Err(NoteFailure::EmptyTitle);
        }
        let mut saved = self.notes.saved.lock().unwrap();
        *saved.get_mut(&self.id).ok_or(NoteFailure::Missing)? = note;
        Ok(())
    }

    fn run(&self, op: NoteOp) -> Result<(), NoteFailure> {
        match op {
            NoteOp::Tidy => {
                let mut fields = self.lock();
                fields.note.title = fields.note.title.trim().to_owned();
                drop(fields);
                self.save()
            }
            NoteOp::Delete => {
                self.notes.wait();
                let removed = self.notes.saved.lock().unwrap().remove(&self.id);
                removed.ok_or(NoteFailure::Missing)?;
                self.lock().closed = true;
                Ok(())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screens_on_one_note_hear_about_each_change_in_order() {
        let notes = Notes::new();
        let editor = notes.clone().editor(1).unwrap();
        assert!(Arc::ptr_eq(&editor, &notes.clone().editor(1).unwrap()));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        let id = editor.listeners.add(move |state: NoteState| {
            log.lock().unwrap().push(state);
            true
        });
        let reply = editor.edit("First".into(), " Tea ".into(), true);
        let command = editor.clone().command();
        assert!(matches!(
            command.run_command(NoteOp::Tidy),
            NoteOutcome::Success
        ));
        editor.remove_model_listener(id);
        editor.edit("Tea".into(), "Later".into(), true);
        let seen = seen.lock().unwrap();
        assert!(seen.is_sorted_by(|a, b| a.sequence < b.sequence));
        assert_eq!(seen[0], reply);
        assert!(seen[1].busy && !seen[2].busy && seen[2].title == "Tea");
        assert_eq!(notes.saved_title(1).unwrap(), "Tea");
    }
}
