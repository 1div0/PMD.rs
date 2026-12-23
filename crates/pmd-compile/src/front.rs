//! Reads the block at the top of a Markdown file as meta entries.

use crate::read::Note;

/// The keys that a file has at most one entry for.
const ONCE: [&str; 4] = ["title", "date", "lang", "subject"];

/// The front matter of a Markdown file: the line of the `---` that opens it,
/// the text between its two lines, and where the Markdown after it starts.
///
/// Only blank lines may stand before it. It starts with an entry, as in
/// `title: Notes`, and ends with `---` or `...`. Any other line of hyphens is
/// what CommonMark says: a rule, or the line under a heading.
pub(crate) fn split(source: &str) -> Option<(usize, &str, usize)> {
    let is = |line: &str, marks: &str| {
        let after = line.strip_prefix(marks);
        after.is_some_and(|after| after.trim_matches([' ', '\t', '\n']).is_empty())
    };
    let mut at = 0;
    let mut lines = source
        .split_inclusive('\n')
        .enumerate()
        .map(|(index, line)| {
            at += line.len();
            (index + 1, line, at)
        });
    let (opens, line, start) = lines.find(|(_, line, _)| !line.trim().is_empty())?;
    if !is(line, "---") {
        return None;
    }
    let mut first = None;
    let mut before = start;
    for (_, line, end) in lines {
        if is(line, "---") || is(line, "...") {
            let text = &source[start..before];
            return first.unwrap_or(false).then_some((opens, text, end));
        }
        // A blank line straight after the first is of no front matter.
        if before == start && line.trim().is_empty() {
            return None;
        }
        if first.is_none() && !line.trim().is_empty() && !line.trim_start().starts_with('#') {
            first = Some(is_entry(line));
        }
        before = end;
    }
    None
}

/// Whether a line gives a key, with its value after a colon and a space or
/// on the lines under it, and is not markup that holds a colon.
fn is_entry(line: &str) -> bool {
    let line = line.trim_end();
    let key = match line.split_once(": ") {
        Some((key, _)) => key,
        None => line.strip_suffix(':').unwrap_or_default(),
    };
    let starts = |ch: char| ch.is_alphanumeric() || matches!(ch, '_' | '"' | '\'');
    key.starts_with(starts)
}

/// The meta entries that the front matter gives. `line` is the line of the
/// `---` that opens it.
///
/// The front matter is read as lines of `key: value`, where the value may
/// be in quotes, a list in square brackets, a list of `- item` lines under
/// the key, or text on the lines under the key after `>` or `|`. A list
/// gives one entry for each item, and an entry that is there already is not
/// given again. Text over several lines is one line in its entry, with a
/// note where that takes a line end away. Anything else that YAML allows is
/// left out, with a note, and so is an entry that PMD would refuse, such as
/// a date that is not written `YYYY-MM-DD`.
pub(crate) fn meta(text: &str, line: usize, notes: &mut Vec<Note>) -> Vec<(String, String)> {
    let mut entries: Vec<(String, String)> = Vec::new();
    // The key whose value is the list on the lines under it.
    let mut list: Option<&str> = None;
    // The key whose value is the text on the lines under it.
    let mut under: Option<Under<'_>> = None;
    for (index, raw) in text.lines().enumerate() {
        let line = line + 1 + index;
        let entry = raw.trim();
        if let Some(text) = &mut under {
            if entry.is_empty() {
                text.gap = !text.lines.is_empty();
                continue;
            }
            if raw.starts_with([' ', '\t']) {
                text.lost |= text.gap || text.kept && !text.lines.is_empty();
                text.gap = false;
                text.lines.push(entry);
                continue;
            }
            close(&mut entries, under.take(), notes);
        }
        if entry.is_empty() || entry.starts_with('#') {
            continue;
        }
        let item = entry.strip_prefix("- ").map(str::trim);
        let pair = entry
            .split_once(':')
            .filter(|_| !raw.starts_with([' ', '\t', '-']));
        match (pair, item, list) {
            (Some((key, value)), _, _) => {
                let (key, value) = (key.trim(), value.trim());
                list = None;
                let items = value
                    .strip_prefix('[')
                    .and_then(|rest| rest.strip_suffix(']'));
                if value.is_empty() {
                    list = Some(key);
                } else if let Some(kept) = text_mark(value) {
                    under = Some(Under {
                        key,
                        line,
                        kept,
                        lines: Vec::new(),
                        gap: false,
                        lost: false,
                    });
                } else if let Some(items) = items {
                    let items = items.split(',').map(str::trim);
                    items
                        .filter(|item| !item.is_empty())
                        .for_each(|item| add(&mut entries, key, unquoted(item), line, notes));
                } else {
                    add(&mut entries, key, unquoted(value), line, notes);
                }
            }
            (None, Some(item), Some(key)) => add(&mut entries, key, unquoted(item), line, notes),
            _ => {
                list = None;
                let text = "this line of the front matter is not `key: value`: it is left out";
                notes.push(Note {
                    line,
                    text: text.to_string(),
                });
            }
        }
    }
    close(&mut entries, under, notes);
    entries
}

/// Text on the lines under its key.
struct Under<'a> {
    key: &'a str,
    /// The line of the key.
    line: usize,
    /// Whether YAML keeps its line ends, as after `|`, or makes spaces of
    /// them, as after `>`.
    kept: bool,
    lines: Vec<&'a str>,
    /// Whether a blank line came after the last of the lines.
    gap: bool,
    /// Whether one line holds less than the text: a line end that YAML
    /// keeps is a space in it.
    lost: bool,
}

/// Adds an entry, or a note that says why it is left out.
fn add(
    entries: &mut Vec<(String, String)>,
    key: &str,
    value: &str,
    line: usize,
    notes: &mut Vec<Note>,
) {
    let key = match key.to_ascii_lowercase().replace('_', "-").as_str() {
        "authors" => "author".to_string(),
        "keywords" => "keyword".to_string(),
        key => key.to_string(),
    };
    // An entry that is there already says nothing more, as an author
    // under `author` and again under `authors`.
    if entries.iter().any(|(k, v)| *k == key && v == value) {
        return;
    }
    let held = ONCE.contains(&key.as_str()) && entries.iter().any(|(k, _)| *k == key);
    let text = if held {
        format!("a file has one `{key}`: this one is left out")
    } else if !holds(&key, value) {
        format!("`{key}: {value}` is not a meta entry that PMD holds: it is left out")
    } else {
        entries.push((key, value.to_string()));
        return;
    };
    notes.push(Note { line, text });
}

/// Adds the entry of text that was on the lines under its key: the lines,
/// with a space between two of them.
fn close(entries: &mut Vec<(String, String)>, under: Option<Under<'_>>, notes: &mut Vec<Note>) {
    let Some(text) = under else { return };
    let before = entries.len();
    add(entries, text.key, &text.lines.join(" "), text.line, notes);
    if text.lost && entries.len() > before {
        let key = text.key;
        notes.push(Note {
            line: text.line,
            text: format!(
                "the lines of `{key}` are one line in its entry, with a space between them"
            ),
        });
    }
}

/// Whether a value says that the text is on the lines under the key: `>`,
/// after which YAML makes one line of them, or `|`, after which it keeps
/// them, with a sign or a digit after either and then nothing but a comment.
/// It gives whether the lines are kept.
fn text_mark(value: &str) -> Option<bool> {
    let kept = match value.chars().next()? {
        '>' => false,
        '|' => true,
        _ => return None,
    };
    let after = &value[1..];
    let marks = after.split([' ', '\t']).next().unwrap_or(after);
    let count = |is: fn(char) -> bool| marks.chars().filter(|&ch| is(ch)).count();
    let signs = count(|ch| matches!(ch, '+' | '-'));
    let digits = count(|ch| matches!(ch, '1'..='9'));
    let rest = after[marks.len()..].trim_start();
    let whole = signs + digits == marks.chars().count() && signs <= 1 && digits <= 1;
    (whole && (rest.is_empty() || rest.starts_with('#'))).then_some(kept)
}

/// A value without the quotes around it.
fn unquoted(value: &str) -> &str {
    let inside = |quote: char| {
        let rest = value.strip_prefix(quote)?.strip_suffix(quote)?;
        (!rest.contains(quote)).then_some(rest.trim())
    };
    inside('"').or_else(|| inside('\'')).unwrap_or(value)
}

/// Whether a file may have the entry: section 2.1 of `SPEC.md`.
fn holds(key: &str, value: &str) -> bool {
    let name = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-';
    let named = key.starts_with(|ch: char| ch.is_ascii_lowercase()) && key.bytes().all(name);
    let lone = !value.is_empty() && !value.contains(['\n', '\r']);
    let file = format!("%PMD-0.1\n%PMD:meta\n{key}: {value}\n%PMD:body\n%PMD:end\n");
    named && lone && pmd_parser::parse(&file).is_ok_and(|doc| pmd_parser::check(&doc).is_empty())
}
