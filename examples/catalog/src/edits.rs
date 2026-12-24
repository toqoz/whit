//! What an editor does with text typed over an old version. Whit passes the
//! text the field held before the edit. The app picks the policy.

/// Decides the new text from what the field held before, what it holds now
/// and what the editor has.
pub type Policy = fn(base: &str, typed: &str, latest: &str) -> String;

/// Keep a change from outside and drop the edit that had not seen it.
pub fn keep_outside(base: &str, typed: &str, latest: &str) -> String {
    if base == latest { typed } else { latest }.to_owned()
}

/// Apply only what was typed to the latest text. A small stand-in for a
/// diff library or a CRDT. Its table grows with the product of the lengths.
pub fn merge(base: &str, typed: &str, latest: &str) -> String {
    if base == latest {
        return typed.to_owned();
    }
    let chars = |s: &str| s.chars().collect::<Vec<_>>();
    let (base, typed, latest) = (chars(base), chars(typed), chars(latest));
    // One key press or one confirmed conversion replaces one range.
    let start = base.iter().zip(&typed).take_while(|(a, b)| a == b).count();
    let end = base[start..]
        .iter()
        .rev()
        .zip(typed[start..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let removed = start..base.len() - end;
    let kept = common(&base, &latest);
    // Insert after the nearest character before the range that still exists.
    let at = kept[..start]
        .iter()
        .rev()
        .find_map(|i| *i)
        .map_or(0, |i| i + 1);
    let mut out = latest[..at].to_vec();
    out.extend(&typed[start..typed.len() - end]);
    out.extend(
        latest[at..]
            .iter()
            .enumerate()
            .filter_map(|(i, c)| (!kept[removed.clone()].contains(&Some(at + i))).then_some(*c)),
    );
    out.into_iter().collect()
}

/// Where each character of `a` is in `b`, by a longest common subsequence.
fn common(a: &[char], b: &[char]) -> Vec<Option<usize>> {
    let mut len = vec![vec![0; b.len() + 1]; a.len() + 1];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            len[i][j] = if a[i] == b[j] {
                len[i + 1][j + 1] + 1
            } else {
                len[i + 1][j].max(len[i][j + 1])
            };
        }
    }
    let (mut i, mut j, mut out) = (0, 0, vec![None; a.len()]);
    while i < a.len() && j < b.len() {
        if a[i] == b[j] {
            out[i] = Some(j);
            (i, j) = (i + 1, j + 1);
        } else if len[i + 1][j] >= len[i][j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    use whit_machine::explore;

    /// Two fields type at once. Each keeps what was typed until it is redrawn
    /// and may be redrawn from any text its model has shown since.
    #[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
    struct State {
        latest: String,
        fields: [Field; 2],
        broken: Option<String>,
    }

    #[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
    struct Field {
        held: String,
        edits: u8,
        /// Texts the model can still show, oldest first.
        ahead: Vec<String>,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Action {
        Append(usize),
        Prepend(usize),
        DeleteFirst(usize),
        Redraw(usize, usize),
    }
    use Action::*;

    const EDITS: u8 = 2;

    fn steps(s: &State) -> Vec<Action> {
        let mut out = vec![];
        for (f, field) in s.fields.iter().enumerate() {
            if field.edits < EDITS {
                out.extend([Append(f), Prepend(f)]);
                if !field.held.is_empty() {
                    out.push(DeleteFirst(f));
                }
            }
            out.extend((0..field.ahead.len()).map(|i| Redraw(f, i)));
        }
        out
    }

    fn set(s: &str) -> BTreeSet<char> {
        s.chars().collect()
    }

    /// Compares the result with what the person saw and did.
    fn check(base: &str, typed: &str, latest: &str, next: &str, refuses: bool) -> Option<String> {
        let (b, t, l) = (set(base), set(typed), set(latest));
        let wanted: BTreeSet<_> = l
            .iter()
            .filter(|c| !b.contains(c) || t.contains(c))
            .chain(t.difference(&b))
            .copied()
            .collect();
        let right = if base == latest {
            next == typed
        } else if refuses {
            next == latest
        } else {
            // Each key press adds a new character, so none may repeat.
            set(next) == wanted && next.chars().count() == wanted.len()
        };
        (!right).then(|| format!("held {base:?}, typed {typed:?}, had {latest:?}, got {next:?}"))
    }

    fn apply(s: &State, action: Action, policy: Policy, refuses: bool) -> State {
        let mut s = s.clone();
        let (f, typed) = match action {
            Redraw(f, i) => {
                s.fields[f].held = s.fields[f].ahead[i].clone();
                s.fields[f].ahead.drain(..=i);
                return s;
            }
            Append(f) | Prepend(f) | DeleteFirst(f) => {
                let field = &s.fields[f];
                let key = (if f == 0 { b'a' } else { b'x' } + field.edits) as char;
                let held = &field.held;
                let typed = match action {
                    Append(_) => format!("{held}{key}"),
                    Prepend(_) => format!("{key}{held}"),
                    _ => held.chars().skip(1).collect(),
                };
                (f, typed)
            }
        };
        let base = std::mem::replace(&mut s.fields[f].held, typed.clone());
        let next = policy(&base, &typed, &s.latest);
        s.broken = check(&base, &typed, &s.latest, &next, refuses);
        s.latest = next;
        s.fields[f].edits += 1;
        // The reply is newer than every state still on its way to this model.
        s.fields[f].ahead = vec![s.latest.clone()];
        s.fields[1 - f].ahead.push(s.latest.clone());
        s
    }

    #[test]
    fn no_order_of_typing_and_redrawing_loses_text() {
        for (policy, refuses) in [(keep_outside as Policy, true), (merge, false)] {
            let field = Field {
                held: "m".into(),
                ..Field::default()
            };
            let start = State {
                latest: "m".into(),
                fields: [field.clone(), field],
                broken: None,
            };
            let graph = explore(start, 500_000, State::clone, |s| {
                steps(s)
                    .into_iter()
                    .map(|a| (a, apply(s, a, policy, refuses)))
                    .collect()
            });
            graph.assert_always("each edit does what the person saw", |s| s.broken.is_none());
            graph.assert_always("a redrawn field shows the text", |s| {
                s.fields
                    .iter()
                    .all(|f| f.ahead.last().unwrap_or(&f.held) == &s.latest)
            });
        }
    }

    #[test]
    fn a_whole_document_edit_erases_a_change_it_never_saw() {
        let whole: Policy = |_, typed, _| typed.to_owned();
        assert_eq!(whole("m", "ma", "mx"), "ma");
        assert_eq!(keep_outside("m", "ma", "mx"), "mx");
        assert_eq!(merge("m", "ma", "mx"), "max");
        // The key press after a merge starts from text the editor never had.
        assert_eq!(merge("ma", "mab", "max"), "mabx");
        assert_eq!(merge("東京", "東京都", "新東京"), "新東京都");
    }
}
