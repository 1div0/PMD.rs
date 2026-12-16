use crate::ast::{Align, Attrs, Block, BlockKind, Cell, Inline, Join, TableRow};
use crate::attrs::{parse_attrs, split_trailing_attrs};
use crate::entities::unescaped;
use crate::error::Error;
use crate::inline::parse_inlines;

/// Quotes, list items and directives nested deeper than this are an error.
const MAX_DEPTH: usize = 32;

#[derive(Clone, Copy)]
struct Line<'a> {
    no: usize,
    text: &'a str,
}

/// What a non-blank line starts.
enum Start<'a> {
    /// The character of a code block's fence, how many open it, and its info string.
    Fence(u8, usize, &'a str),
    Container(usize),
    Leaf(String, Attrs),
    Heading(u8, &'a str),
    Rule,
    Quote,
    List,
    Table,
    Paragraph,
}

pub(crate) fn parse_body(content: &str, first_line: usize) -> Result<Vec<Block>, Error> {
    if content.is_empty() {
        return Ok(Vec::new());
    }
    let lines: Vec<Line<'_>> = content
        .split('\n')
        .enumerate()
        .map(|(i, text)| Line {
            no: first_line + i,
            text,
        })
        .collect();
    parse_blocks(&lines, 0)
}

/// A stretch of lines in which no table starts, so that looking ahead for a
/// delimiter row from each of them in turn is not done twice.
type NoTable = std::cell::Cell<(usize, usize)>;

/// Whether line `i` is the first header row of a table: it starts with a
/// pipe, and so does every line after it down to a delimiter row.
fn starts_table(lines: &[Line<'_>], i: usize, none: &NoTable) -> bool {
    let (from, to) = none.get();
    if !lines[i].text.starts_with('|') || (from..to).contains(&i) {
        return false;
    }
    let mut j = i + 1;
    while j < lines.len() && lines[j].text.starts_with('|') {
        if delimiter_row(lines[j].text).is_some() {
            return true;
        }
        j += 1;
    }
    none.set((i, j));
    false
}

fn parse_blocks(lines: &[Line<'_>], depth: usize) -> Result<Vec<Block>, Error> {
    if depth > MAX_DEPTH {
        let line = lines.first().map_or(1, |l| l.no);
        return Err(Error::new(
            line,
            "too-deep",
            format!("blocks are nested more than {MAX_DEPTH} levels deep"),
        ));
    }
    let none = NoTable::default();
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let Line { no, text } = lines[i];
        if is_blank(text) {
            i += 1;
            continue;
        }
        let kind = match classify(lines, i, false, &none)? {
            Start::Fence(ch, n, info) => {
                let close = (i + 1..lines.len())
                    .find(|&j| is_closer(lines[j].text, ch, n))
                    .ok_or_else(|| {
                        Error::new(no, "unclosed-fence", "code block is never closed")
                    })?;
                let code = lines[i + 1..close]
                    .iter()
                    .map(|l| code_line(l.text))
                    .collect::<Vec<_>>()
                    .join("\n");
                i = close + 1;
                BlockKind::Code {
                    info: unescaped(info),
                    text: code,
                }
            }
            Start::Container(n) => {
                if text[n..].trim().is_empty() {
                    return Err(Error::new(
                        no,
                        "bad-directive",
                        "this line closes a directive, but none is open",
                    ));
                }
                let (name, attrs) = directive_head(&text[n..]).ok_or_else(|| {
                    Error::new(no, "bad-directive", "expected `::: name {attributes}`")
                })?;
                let close = find_directive_close(lines, i + 1).ok_or_else(|| {
                    Error::new(
                        no,
                        "unclosed-directive",
                        format!("`{name}` directive is never closed"),
                    )
                })?;
                let mut children = parse_blocks(&lines[i + 1..close], depth + 1)?;
                if name == "table" {
                    children.iter_mut().for_each(join_cells);
                }
                i = close + 1;
                BlockKind::Directive {
                    name,
                    attrs,
                    children,
                }
            }
            Start::Leaf(name, attrs) => {
                i += 1;
                BlockKind::Directive {
                    name,
                    attrs,
                    children: Vec::new(),
                }
            }
            Start::Heading(level, rest) => {
                let (content, attrs) = split_trailing_attrs(rest);
                let content = without_closing(content);
                i += 1;
                BlockKind::Heading {
                    level,
                    attrs,
                    content: parse_inlines(content),
                }
            }
            Start::Rule => {
                i += 1;
                BlockKind::Rule
            }
            Start::Quote => {
                let end = (i..lines.len())
                    .find(|&j| !lines[j].text.starts_with('>'))
                    .unwrap_or(lines.len());
                let inner: Vec<Line<'_>> = lines[i..end]
                    .iter()
                    .map(|l| {
                        let rest = &l.text[1..];
                        Line {
                            no: l.no,
                            text: rest.strip_prefix(' ').unwrap_or(rest),
                        }
                    })
                    .collect();
                i = end;
                BlockKind::Quote(parse_blocks(&inner, depth + 1)?)
            }
            Start::List => {
                let (kind, next) = parse_list(lines, i, depth)?;
                i = next;
                kind
            }
            Start::Table => {
                let (kind, next) = parse_table(lines, i)?;
                i = next;
                kind
            }
            Start::Paragraph => {
                // A line of `=` or of `-` under the text makes it a heading.
                let mut end = i + 1;
                let mut level = None;
                while end < lines.len() && !is_blank(lines[end].text) && level.is_none() {
                    level = underline(lines[end].text);
                    if level.is_none()
                        && !matches!(classify(lines, end, true, &none)?, Start::Paragraph)
                    {
                        break;
                    }
                    end += usize::from(level.is_none());
                }
                // The spaces that end a line stay, but for the last line:
                // two or more of them before a line end are a hard break.
                let para = lines[i..end]
                    .iter()
                    .map(|l| l.text)
                    .collect::<Vec<_>>()
                    .join("\n");
                match level {
                    Some(level) => {
                        i = end + 1;
                        let (content, attrs) = split_trailing_attrs(para.trim_end());
                        BlockKind::Heading {
                            level,
                            attrs,
                            content: parse_inlines(content),
                        }
                    }
                    None => {
                        i = end;
                        BlockKind::Paragraph(parse_inlines(para.trim_end()))
                    }
                }
            }
        };
        out.push(Block { line: no, kind });
    }
    Ok(out)
}

/// Decides what the non-blank line `i` starts. Inside a paragraph, an ordered
/// list interrupts only when it starts at 1, so "1986. A year" stays text, and
/// an item with nothing after its marker does not interrupt at all.
fn classify<'a>(
    lines: &[Line<'a>],
    i: usize,
    in_paragraph: bool,
    none: &NoTable,
) -> Result<Start<'a>, Error> {
    let Line { no, text: t } = lines[i];
    if t.starts_with([' ', '\t']) {
        return Err(Error::new(
            no,
            "bad-indent",
            "unexpected indentation: only content nested in a list item is indented, by exactly the width of its marker",
        ));
    }
    if let Some((ch, n, info)) = fence_open(t) {
        return Ok(Start::Fence(ch, n, info));
    }
    let colons = run(t, b':');
    if colons >= 3 {
        return Ok(Start::Container(colons));
    }
    if colons == 2
        && t[2..].starts_with(' ')
        && let Some((name, attrs)) = directive_head(&t[2..])
    {
        return Ok(Start::Leaf(name, attrs));
    }
    if let Some((level, rest)) = heading(t) {
        return Ok(Start::Heading(level, rest));
    }
    if is_rule(t) {
        return Ok(Start::Rule);
    }
    if t.starts_with('>') {
        return Ok(Start::Quote);
    }
    if let Some((_, number, width)) = list_marker(t) {
        let empty = t.len() <= width;
        if !in_paragraph || !empty && number.is_none_or(|n| n == 1) {
            return Ok(Start::List);
        }
    }
    if starts_table(lines, i, none) {
        return Ok(Start::Table);
    }
    Ok(Start::Paragraph)
}

/// The level of the heading that a line under a paragraph makes of it: 1 for
/// a line of `=` and 2 for a line of `-`, of any length.
fn underline(t: &str) -> Option<u8> {
    let t = t.trim_end_matches([' ', '\t']);
    let of = |ch: u8| !t.is_empty() && t.bytes().all(|b| b == ch);
    if of(b'=') {
        Some(1)
    } else {
        of(b'-').then_some(2)
    }
}

/// A rule: three or more hyphens, asterisks or underscores, all the same,
/// and nothing else on the line but spaces and tabs.
fn is_rule(t: &str) -> bool {
    let mut marks = t.bytes().filter(|b| !matches!(b, b' ' | b'\t'));
    match marks.next() {
        Some(first @ (b'-' | b'*' | b'_')) => {
            let mut count = 1;
            marks.all(|mark| {
                count += 1;
                mark == first
            }) && count >= 3
        }
        _ => false,
    }
}

fn is_blank(t: &str) -> bool {
    t.bytes().all(|b| b == b' ' || b == b'\t')
}

fn run(t: &str, ch: u8) -> usize {
    t.bytes().take_while(|&b| b == ch).count()
}

/// A line of a code block as the block holds it. A line that begins with
/// backslashes and then `%PMD:` holds one backslash fewer, which is how a
/// code block shows a section marker.
fn code_line(t: &str) -> &str {
    let slashes = run(t, b'\\');
    if slashes > 0 && t[slashes..].starts_with("%PMD:") {
        &t[1..]
    } else {
        t
    }
}

/// The line that opens a code block: three or more backticks or tildes, then
/// an info string, which holds no backtick after backticks. It gives the
/// character, how many there are, and the info string.
fn fence_open(t: &str) -> Option<(u8, usize, &str)> {
    let ch = *t.as_bytes().first().filter(|b| matches!(b, b'`' | b'~'))?;
    let n = run(t, ch);
    let info = t[n..].trim();
    (n >= 3 && !(ch == b'`' && info.contains('`'))).then_some((ch, n, info))
}

/// A line that closes a code block opened by `n` of `ch`: at least as many
/// of them, and nothing else.
fn is_closer(t: &str, ch: u8, n: usize) -> bool {
    let t = t.trim_end();
    t.len() >= n && run(t, ch) == t.len()
}

/// The level of a heading and what follows its hashes: a space or a tab
/// and the rest of the line, or nothing.
fn heading(t: &str) -> Option<(u8, &str)> {
    let n = run(t, b'#');
    let rest = &t[n..];
    let starts = rest.is_empty() || rest.starts_with([' ', '\t']);
    ((1..=6).contains(&n) && starts).then(|| (n as u8, rest.trim_matches([' ', '\t'])))
}

/// The text of a heading without the hashes that close it: a run of them at
/// its end, with a space or a tab before it or with nothing.
fn without_closing(text: &str) -> &str {
    let before = text.trim_end_matches('#');
    if before.is_empty() || before.len() < text.len() && before.ends_with([' ', '\t']) {
        before.trim_end_matches([' ', '\t'])
    } else {
        text
    }
}

/// Parses the `name {attributes}` that follows a directive's colons.
fn directive_head(rest: &str) -> Option<(String, Attrs)> {
    let rest = rest.trim();
    let (name, tail) = rest.split_at(rest.find([' ', '{']).unwrap_or(rest.len()));
    let b = name.as_bytes();
    let valid = b.first().is_some_and(u8::is_ascii_lowercase)
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-');
    if !valid {
        return None;
    }
    let tail = tail.trim();
    let attrs = if tail.is_empty() {
        Attrs::default()
    } else {
        parse_attrs(tail)?
    };
    Some((name.to_string(), attrs))
}

/// Finds the line of colons that closes a directive whose content starts at
/// `from`, stepping over nested directives and code blocks.
fn find_directive_close(lines: &[Line<'_>], from: usize) -> Option<usize> {
    let mut fence: Option<(u8, usize)> = None;
    let mut open = 0usize;
    for (j, line) in lines.iter().enumerate().skip(from) {
        let t = line.text;
        if let Some((ch, n)) = fence {
            if is_closer(t, ch, n) {
                fence = None;
            }
        } else if let Some((ch, n, _)) = fence_open(t) {
            fence = Some((ch, n));
        } else if run(t, b':') >= 3 {
            if !t.trim_start_matches(':').trim().is_empty() {
                open += 1;
            } else if open == 0 {
                return Some(j);
            } else {
                open -= 1;
            }
        }
    }
    None
}

/// A list marker at the start of `t`: its character, which is the one after
/// the digits if it has a number, the number, and its width. Items are of
/// one list as long as their markers have the same character.
fn list_marker(t: &str) -> Option<(u8, Option<u64>, usize)> {
    let b = t.as_bytes();
    if let [mark @ (b'-' | b'*' | b'+')] | [mark @ (b'-' | b'*' | b'+'), b' ', ..] = b {
        return Some((*mark, None, 2));
    }
    let digits = t.bytes().take_while(u8::is_ascii_digit).count();
    let rest = &t[digits..];
    if let [mark @ (b'.' | b')')] | [mark @ (b'.' | b')'), b' ', ..] = rest.as_bytes()
        && (1..=9).contains(&digits)
    {
        return Some((*mark, t[..digits].parse().ok(), digits + 2));
    }
    None
}

fn parse_list(lines: &[Line<'_>], start: usize, depth: usize) -> Result<(BlockKind, usize), Error> {
    let (mark, first) = list_marker(lines[start].text).map_or((b'-', None), |(m, n, _)| (m, n));
    let indented = |t: &str, w: usize| t.len() > w && t.as_bytes()[..w].iter().all(|&b| b == b' ');
    let next_content = |from: usize| (from..lines.len()).find(|&k| !is_blank(lines[k].text));

    let mut items = Vec::new();
    let mut j = start;
    loop {
        let Line { no, text } = lines[j];
        let width = list_marker(text).map_or(2, |(_, _, w)| w);
        let mut item = vec![Line {
            no,
            text: &text[width.min(text.len())..],
        }];
        j += 1;
        while j < lines.len() {
            let t = lines[j].text;
            if is_blank(t) {
                // Blank lines belong to the item only if indented content follows them.
                match next_content(j) {
                    Some(k) if indented(lines[k].text, width) => {
                        // A code block of the item keeps the spaces of such a
                        // line that are beyond the item's indentation.
                        item.extend(lines[j..k].iter().map(|l| Line {
                            no: l.no,
                            text: if indented(l.text, width) {
                                &l.text[width..]
                            } else {
                                ""
                            },
                        }));
                        j = k;
                    }
                    _ => break,
                }
            } else if indented(t, width) {
                item.push(Line {
                    no: lines[j].no,
                    text: &t[width..],
                });
                j += 1;
            } else {
                break;
            }
        }
        items.push(parse_blocks(&item, depth + 1)?);
        match next_content(j) {
            // A rule comes before a list item: `- - -` ends the list.
            Some(k) if is_rule(lines[k].text) => break,
            Some(k) if list_marker(lines[k].text).is_some_and(|(m, ..)| m == mark) => j = k,
            _ => break,
        }
    }
    Ok((
        BlockKind::List {
            start: first,
            items,
        },
        j,
    ))
}

/// Splits `| a | b |` into trimmed cells. `\|` does not split. An attribute
/// block may follow the last pipe.
///
/// A block is tried only after a pipe, and a failed try stops at the first
/// thing that is not attribute syntax, which is no later than the next pipe
/// outside a quoted value. So the tries on one line add up to its length.
fn split_row(t: &str) -> Option<(Vec<&str>, Attrs)> {
    let t = t.trim_end();
    let b = t.as_bytes();
    if b.len() < 2 || b[0] != b'|' {
        return None;
    }
    let mut cells = Vec::new();
    let mut start = 1;
    let mut i = 1;
    while i < b.len() {
        match b[i] {
            b'\\' => i += 2,
            b'|' => {
                cells.push(t[start..i].trim());
                start = i + 1;
                i += 1;
                let rest = t[start..].trim_start();
                if rest.starts_with('{')
                    && let Some(attrs) = parse_attrs(rest)
                {
                    return Some((cells, attrs));
                }
            }
            _ => i += 1,
        }
    }
    (start == b.len()).then_some((cells, Attrs::default()))
}

/// Parses `|:---|---:|` into column alignments.
fn delimiter_row(t: &str) -> Option<Vec<Align>> {
    let (cells, attrs) = split_row(t)?;
    if attrs != Attrs::default() {
        return None;
    }
    cells
        .iter()
        .map(|cell| {
            let left = cell.starts_with(':');
            let right = cell.len() > 1 && cell.ends_with(':');
            let dashes = &cell[usize::from(left)..cell.len() - usize::from(right)];
            if dashes.is_empty() || !dashes.bytes().all(|b| b == b'-') {
                return None;
            }
            Some(match (left, right) {
                (true, true) => Align::Center,
                (true, false) => Align::Left,
                (false, true) => Align::Right,
                (false, false) => Align::None,
            })
        })
        .collect()
}

fn cell(text: &str) -> Cell {
    let mut content = parse_inlines(text);
    pipes_in_code(&mut content);
    let plain = match content.as_slice() {
        [] => true,
        [Inline::Text(read)] => read == text,
        _ => false,
    };
    Cell {
        content,
        plain,
        join: None,
    }
}

/// In a cell, `\|` is a pipe in a code span too. The row was split at the
/// pipes with no backslash before them, so a code span has no other way to
/// hold one.
fn pipes_in_code(content: &mut [Inline]) {
    for inline in content {
        match inline {
            Inline::Code(code) => *code = code.replace("\\|", "|"),
            Inline::Emph(content)
            | Inline::Strong(content)
            | Inline::Link { content, .. }
            | Inline::Directive { content, .. } => pipes_in_code(content),
            _ => {}
        }
    }
}

/// In a `table` directive, a cell that holds only `<` or `^` joins the cell
/// before it or above it: section 3.5 of `SPEC.md`.
fn join_cells(block: &mut Block) {
    let BlockKind::Table { head, rows, .. } = &mut block.kind else {
        return;
    };
    for cell in head.iter_mut().chain(rows).flat_map(|row| &mut row.cells) {
        cell.join = match cell.text() {
            Some("<") => Some(Join::Before),
            Some("^") => Some(Join::Above),
            _ => continue,
        };
        cell.content.clear();
    }
}

fn parse_table(lines: &[Line<'_>], start: usize) -> Result<(BlockKind, usize), Error> {
    fn bad(line: usize, message: String) -> Error {
        Error::new(line, "bad-table", message)
    }
    let row = |l: Line<'_>, columns: Option<usize>| -> Result<TableRow, Error> {
        let (cells, attrs) = split_row(l.text).ok_or_else(|| {
            let message = "a table row starts with `|`, and ends with `|` or with an attribute block after it";
            bad(l.no, message.to_string())
        })?;
        if let Some(columns) = columns
            && cells.len() != columns
        {
            let message = format!(
                "row has {} cells but the table has {columns} columns",
                cells.len()
            );
            return Err(bad(l.no, message));
        }
        Ok(TableRow {
            line: l.no,
            attrs,
            cells: cells.into_iter().map(cell).collect(),
        })
    };

    // The first delimiter row after the first row ends the header rows.
    let mut head = Vec::new();
    let mut j = start;
    let align = loop {
        match delimiter_row(lines[j].text) {
            Some(align) if j > start => break align,
            _ => head.push((lines[j], row(lines[j], None)?)),
        }
        j += 1;
    };
    for (line, row) in &head {
        if row.cells.len() != align.len() {
            let message = format!(
                "row has {} cells but the delimiter row has {}",
                row.cells.len(),
                align.len()
            );
            return Err(bad(line.no, message));
        }
    }
    let head = head.into_iter().map(|(_, row)| row).collect();
    let mut rows = Vec::new();
    j += 1;
    while j < lines.len() && lines[j].text.starts_with('|') {
        rows.push(row(lines[j], Some(align.len()))?);
        j += 1;
    }
    Ok((BlockKind::Table { align, head, rows }, j))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(src: &str) -> Vec<BlockKind> {
        parse_body(src, 1)
            .unwrap()
            .into_iter()
            .map(|b| b.kind)
            .collect()
    }

    fn code_of(src: &str) -> (&'static str, usize) {
        let e = parse_body(src, 1).unwrap_err();
        (e.code, e.line)
    }

    fn t(s: &str) -> Inline {
        Inline::Text(s.to_string())
    }

    fn para(s: &str) -> BlockKind {
        BlockKind::Paragraph(vec![t(s)])
    }

    fn block(line: usize, kind: BlockKind) -> Block {
        Block { line, kind }
    }

    #[test]
    fn headings_with_attributes() {
        let blocks = kinds("# Title {#top .cover}\n###### Deep\n#hashtag");
        let BlockKind::Heading {
            level: 1,
            attrs,
            content,
        } = &blocks[0]
        else {
            panic!("{blocks:?}")
        };
        assert_eq!(
            (attrs.id.as_deref(), attrs.classes.as_slice()),
            (Some("top"), ["cover".to_string()].as_slice())
        );
        assert_eq!(content, &[t("Title")]);
        assert!(matches!(&blocks[1], BlockKind::Heading { level: 6, .. }));
        assert_eq!(blocks[2], para("#hashtag"));
    }

    #[test]
    fn a_line_under_a_paragraph_makes_it_a_heading() {
        let heading = |level: u8, content: Vec<Inline>, id: Option<&str>| BlockKind::Heading {
            level,
            attrs: Attrs {
                id: id.map(str::to_string),
                ..Attrs::default()
            },
            content,
        };
        assert_eq!(
            kinds("Title {#top}\n=====\n\nPart\nin two lines\n-\ntext\n---\n\n---\n==="),
            [
                heading(1, vec![t("Title")], Some("top")),
                heading(
                    2,
                    vec![t("Part"), Inline::SoftBreak, t("in two lines")],
                    None
                ),
                heading(2, vec![t("text")], None),
                BlockKind::Rule,
                para("==="),
            ]
        );
        // Not under a list item, a quote or a heading, and not after a blank line.
        let item = BlockKind::List {
            start: None,
            items: vec![vec![block(1, para("a"))]],
        };
        assert_eq!(kinds("- a\n---"), [item, BlockKind::Rule]);
        assert_eq!(
            kinds("# a\n==="),
            [heading(1, vec![t("a")], None), para("===")]
        );
        assert_eq!(kinds("a\n\n==="), [para("a"), para("===")]);
        assert_eq!(
            kinds("a\n= ="),
            [BlockKind::Paragraph(vec![
                t("a"),
                Inline::SoftBreak,
                t("= =")
            ])]
        );
    }

    #[test]
    fn hashes_close_a_heading_and_a_heading_can_be_empty() {
        let heading = |level: u8, text: &str, id: Option<&str>| BlockKind::Heading {
            level,
            attrs: Attrs {
                id: id.map(str::to_string),
                ..Attrs::default()
            },
            content: if text.is_empty() {
                vec![]
            } else {
                vec![t(text)]
            },
        };
        for (line, level, text, id) in [
            ("# foo #", 1, "foo", None),
            ("## foo ####   ", 2, "foo", None),
            ("# foo#", 1, "foo#", None),
            ("# C#", 1, "C#", None),
            ("### foo ### b", 3, "foo ### b", None),
            (r"# foo \#", 1, "foo #", None),
            (r"## foo #\##", 2, "foo ###", None),
            ("#\tfoo", 1, "foo", None),
            ("#", 1, "", None),
            ("## ", 2, "", None),
            ("### ###", 3, "", None),
            ("# foo ## {#a}", 1, "foo", Some("a")),
            ("# foo {#a}", 1, "foo", Some("a")),
        ] {
            assert_eq!(kinds(line), [heading(level, text, id)], "{line:?}");
        }
        // After a run that closes the heading, braces are text.
        assert_eq!(kinds("# foo {#a} #"), [heading(1, "foo {#a}", None)]);
        assert_eq!(kinds("####### foo"), [para("####### foo")]);
    }

    #[test]
    fn paragraphs_and_interruptions() {
        assert_eq!(
            kinds("Items:\n- a\n- b\n\n1986. A great year\nfor music\n2. still text"),
            [
                para("Items:"),
                BlockKind::List {
                    start: None,
                    items: vec![vec![block(2, para("a"))], vec![block(3, para("b"))]]
                },
                BlockKind::List {
                    start: Some(1986),
                    items: vec![vec![block(5, para("A great year"))]]
                },
                BlockKind::Paragraph(vec![t("for music"), Inline::SoftBreak, t("2. still text")]),
            ]
        );
        // An item with nothing in it does not interrupt a paragraph.
        let lines = vec![
            t("text"),
            Inline::SoftBreak,
            t("+"),
            Inline::SoftBreak,
            t("1."),
        ];
        assert_eq!(kinds("text\n+\n1."), [BlockKind::Paragraph(lines)]);
        assert_eq!(
            kinds("-\n1."),
            [
                BlockKind::List {
                    start: None,
                    items: vec![vec![]]
                },
                BlockKind::List {
                    start: Some(1),
                    items: vec![vec![]]
                },
            ]
        );
    }

    #[test]
    fn a_bullet_is_a_hyphen_an_asterisk_or_a_plus_sign() {
        let list = |lines: &[(usize, &str)]| BlockKind::List {
            start: None,
            items: lines
                .iter()
                .map(|(line, text)| vec![block(*line, para(text))])
                .collect(),
        };
        // Another bullet starts another list, with a blank line or with none.
        assert_eq!(
            kinds("* a\n* b\n+ c\n\n+ d\n\n- e"),
            [
                list(&[(1, "a"), (2, "b")]),
                list(&[(3, "c"), (5, "d")]),
                list(&[(7, "e")])
            ]
        );
        assert_eq!(kinds("text\n* a"), [para("text"), list(&[(2, "a")])]);
        // So does the other mark after a number.
        let numbered = |start: u64, line: usize, text: &str| BlockKind::List {
            start: Some(start),
            items: vec![vec![block(line, para(text))]],
        };
        assert_eq!(
            kinds("1. a\n2) b\n\n3. c"),
            [
                numbered(1, 1, "a"),
                numbered(2, 2, "b"),
                numbered(3, 4, "c")
            ]
        );
        // With no space after it, an asterisk or a plus sign is text.
        assert_eq!(
            kinds("*a* and\n+1"),
            [BlockKind::Paragraph(vec![
                Inline::Emph(vec![t("a")]),
                t(" and"),
                Inline::SoftBreak,
                t("+1")
            ])]
        );
    }

    #[test]
    fn a_code_block_is_between_backticks_or_tildes() {
        let code = |info: &str, text: &str| BlockKind::Code {
            info: info.to_string(),
            text: text.to_string(),
        };
        // A longer line of the same character closes it, and the other does not.
        assert_eq!(kinds("```\na\n~~~\n`````"), [code("", "a\n~~~")]);
        assert_eq!(
            kinds("~~~~ a `b`\n```\n~~~\n~~~~~~"),
            [code("a `b`", "```\n~~~")]
        );
        // Backticks with a backtick in what follows them open no code block.
        assert_eq!(kinds("``` a`b"), [para("``` a`b")]);
        assert_eq!(code_of("~~~\ncode\n```"), ("unclosed-fence", 1));
        // A directive is not closed by colons in a code block of either kind.
        let note = kinds("::: note\n~~~\n:::\n~~~\n:::");
        assert!(
            matches!(&note[..], [BlockKind::Directive { children, .. }] if children.len() == 1)
        );
    }

    #[test]
    fn a_rule_is_three_or_more_of_one_mark() {
        for rule in [
            "---",
            "***",
            "___",
            "- - -",
            "*  *  *",
            "_\t_\t_",
            "----------",
            "--- ",
        ] {
            assert_eq!(kinds(rule), [BlockKind::Rule], "{rule:?}");
        }
        for text in ["--", "-*-", "--- a", "+++", "==="] {
            assert_eq!(kinds(text), [para(text)], "{text:?}");
        }
        // A rule ends a paragraph and a list, and is no item of the list.
        let item = |line: usize, text: &str| BlockKind::List {
            start: None,
            items: vec![vec![block(line, para(text))]],
        };
        assert_eq!(
            kinds("text\n***\n- a\n- - -\n- b"),
            [
                para("text"),
                BlockKind::Rule,
                item(3, "a"),
                BlockKind::Rule,
                item(5, "b")
            ]
        );
    }

    #[test]
    fn nested_and_loose_lists() {
        let src = "1. one\n\n   more\n   - inner\n     ```\n     code\n     ```\n2. two\n\nafter";
        assert_eq!(
            kinds(src),
            [
                BlockKind::List {
                    start: Some(1),
                    items: vec![
                        vec![
                            block(1, para("one")),
                            block(3, para("more")),
                            block(
                                4,
                                BlockKind::List {
                                    start: None,
                                    items: vec![vec![
                                        block(4, para("inner")),
                                        block(
                                            5,
                                            BlockKind::Code {
                                                info: String::new(),
                                                text: "code".to_string()
                                            }
                                        )
                                    ]]
                                }
                            ),
                        ],
                        vec![block(8, para("two"))],
                    ]
                },
                para("after"),
            ]
        );
    }

    #[test]
    fn code_blocks_keep_their_text() {
        assert_eq!(
            kinds("````rust\n```\n  # not a heading\n%literal\n````\n---"),
            [
                BlockKind::Code {
                    info: "rust".to_string(),
                    text: "```\n  # not a heading\n%literal".to_string()
                },
                BlockKind::Rule
            ]
        );
    }

    #[test]
    fn a_code_block_shows_a_section_marker() {
        let code = |src: &str| match kinds(src).remove(0) {
            BlockKind::Code { text, .. } => text,
            other => panic!("{other:?}"),
        };
        assert_eq!(code("```\n\\%PMD:end\n```"), "%PMD:end");
        assert_eq!(code("```\n\\\\%PMD:end\n```"), "\\%PMD:end");
        // Only at the start of a line, and only before a marker.
        assert_eq!(
            code("```\n \\%PMD:end\n\\%PM\n\\x\n```"),
            " \\%PMD:end\n\\%PM\n\\x"
        );
        // In a list item too, where the line could stand as it is.
        assert_eq!(
            kinds("- ```\n  \\%PMD:body\n  %PMD:end\n  ```"),
            [BlockKind::List {
                start: None,
                items: vec![vec![block(
                    1,
                    BlockKind::Code {
                        info: String::new(),
                        text: "%PMD:body\n%PMD:end".to_string()
                    }
                )]]
            }]
        );
    }

    #[test]
    fn a_blank_code_line_in_a_list_item_keeps_its_spaces() {
        let item = |src: &str| match kinds(src).remove(0) {
            BlockKind::List { mut items, .. } => items.remove(0).remove(0).kind,
            other => panic!("{other:?}"),
        };
        let code = |text: &str| BlockKind::Code {
            info: String::new(),
            text: text.to_string(),
        };
        assert_eq!(item("- ```\n  a\n     \n  b\n  ```"), code("a\n   \nb"));
        assert_eq!(
            item("1. ```\n   a\n    \n\n \n   b\n   ```"),
            code("a\n \n\n\nb")
        );
        // Between blocks the spaces say nothing.
        assert_eq!(kinds("- a\n    \n  b"), kinds("- a\n\n  b"));
    }

    #[test]
    fn quotes() {
        assert_eq!(
            kinds("> # Q\n>\n> text\nafter"),
            [
                BlockKind::Quote(vec![
                    block(
                        1,
                        BlockKind::Heading {
                            level: 1,
                            attrs: Attrs::default(),
                            content: vec![t("Q")]
                        }
                    ),
                    block(3, para("text")),
                ]),
                para("after"),
            ]
        );
    }

    #[test]
    fn tables() {
        let blocks = kinds("| a | b | c | d |\n|---|:--|--:|:-:|\n| 1 | x \\| y | `z` |  |\ntext");
        let BlockKind::Table { align, head, rows } = &blocks[0] else {
            panic!("{blocks:?}")
        };
        assert_eq!(
            align,
            &[Align::None, Align::Left, Align::Right, Align::Center]
        );
        assert_eq!(head.len(), 1);
        assert_eq!((head[0].line, head[0].cells.len()), (1, 4));
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].line, 3);
        let cells: Vec<_> = rows[0].cells.iter().map(|cell| &cell.content).collect();
        assert_eq!(
            cells,
            [
                &vec![t("1")],
                &vec![t("x | y")],
                &vec![Inline::Code("z".to_string())],
                &vec![]
            ]
        );
        // Only the first and the last are written as the text they hold.
        let texts: Vec<_> = rows[0].cells.iter().map(Cell::text).collect();
        assert_eq!(texts, [Some("1"), None, None, Some("")]);
        assert_eq!(blocks[1], para("text"));
        assert_eq!(kinds("| just text"), [para("| just text")]);
    }

    #[test]
    fn a_code_span_in_a_cell_holds_a_pipe() {
        let cells = |src: &str| match kinds(src).remove(0) {
            BlockKind::Table { rows, .. } => rows[0]
                .cells
                .iter()
                .map(|cell| cell.content.clone())
                .collect::<Vec<_>>(),
            other => panic!("{other:?}"),
        };
        let code = |s: &str| Inline::Code(s.to_string());
        assert_eq!(
            cells("| a | b |\n|--|--|\n| `x \\| y` | *`\\|\\|`* \\| |"),
            [
                vec![code("x | y")],
                vec![Inline::Emph(vec![code("||")]), t(" |")]
            ]
        );
        // One backslash goes with each pipe, and the others stay.
        assert_eq!(
            cells("| a |\n|--|\n| `\\\\\\|` `\\n` |"),
            [vec![code("\\\\|"), t(" "), code("\\n")]]
        );
        // Outside a table a backslash in a code span is part of the code.
        assert_eq!(
            kinds("`a\\|b`"),
            [BlockKind::Paragraph(vec![code("a\\|b")])]
        );
    }

    #[test]
    fn a_table_row_may_end_with_an_attribute_block() {
        let src =
            "| a | b | {.head}\n|---|---|\n| 1 | {x} |\n| 2 | 3 | {#sum .total note=\"a | b\"}\n";
        let blocks = kinds(src);
        let BlockKind::Table { head, rows, .. } = &blocks[0] else {
            panic!("{blocks:?}")
        };
        assert_eq!(head[0].attrs.classes, ["head"]);
        // A block that is not the last thing on the line is a cell's text.
        assert_eq!(rows[0].attrs, Attrs::default());
        assert_eq!(rows[0].cells[1].content, [t("{x}")]);
        let attrs = &rows[1].attrs;
        assert_eq!(
            (attrs.id.as_deref(), attrs.classes.as_slice()),
            (Some("sum"), ["total".to_string()].as_slice())
        );
        assert_eq!(attrs.pairs, [("note".to_string(), "a | b".to_string())]);
        assert_eq!(rows[1].cells.len(), 2);

        // The delimiter row has none, and a block needs a pipe before it.
        let blocks = kinds("| a |\n|---| {.x}\n");
        assert!(matches!(blocks[0], BlockKind::Paragraph(_)));
        assert_eq!(code_of("| a |\n|---|\n| 1 | {.x} y"), ("bad-table", 3));
        assert_eq!(code_of("| a |\n|---|\n| 1 | {.x"), ("bad-table", 3));
    }

    #[test]
    fn the_rows_above_the_delimiter_row_are_header_rows() {
        let blocks = kinds("text\n| a | b |\n| c | d |\n|---|---|\n| 1 | 2 |\n|---|---|\n");
        assert_eq!(blocks[0], para("text"));
        let BlockKind::Table { head, rows, .. } = &blocks[1] else {
            panic!("{blocks:?}")
        };
        assert_eq!(head.len(), 2);
        assert_eq!(head[1].cells[1].content, [t("d")]);
        // Only the first delimiter row is one. A later one is a row of dashes.
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1].cells[0].content, [t("---")]);

        // A first row may look like a delimiter row, and is a header row.
        let blocks = kinds("|---|\n|---|\n");
        assert!(matches!(&blocks[0], BlockKind::Table { head, rows, .. }
            if head.len() == 1 && rows.is_empty()));

        assert_eq!(code_of("| a | b |\n| c |\n|---|---|\n"), ("bad-table", 2));
        assert_eq!(code_of("| a |\n| c\n|---|\n"), ("bad-table", 2));
        // Without a delimiter row, lines of pipes are text.
        assert!(matches!(
            kinds("| a |\n| b |\n")[0],
            BlockKind::Paragraph(_)
        ));
    }

    #[test]
    fn many_lines_of_pipes_with_no_delimiter_row_are_read_once() {
        let started = std::time::Instant::now();
        let src = "| a |\n".repeat(200_000);
        assert_eq!(kinds(&src).len(), 1);
        assert!(started.elapsed().as_secs() < 5);
    }

    #[test]
    fn many_attribute_blocks_that_fail_do_not_slow_a_row_down() {
        let started = std::time::Instant::now();
        for piece in ["| {a=\"", "| {.a ", "| {a=\"x\" ", "| {"] {
            let row = piece.repeat(20_000);
            let src = format!("| a |\n|---|\n{row}\n");
            assert_eq!(parse_body(&src, 1).unwrap_err().code, "bad-table");
        }
        assert!(started.elapsed().as_secs() < 5);
    }

    #[test]
    fn directives_nest_and_skip_code() {
        let src = "::: note {.warn}\n::: figure\ntext\n:::\n```\n:::\n```\n:::\n:: page-break {after=2}\n::not a directive";
        let blocks = kinds(src);
        let BlockKind::Directive {
            name,
            attrs,
            children,
        } = &blocks[0]
        else {
            panic!("{blocks:?}")
        };
        assert_eq!(
            (name.as_str(), attrs.classes.as_slice()),
            ("note", ["warn".to_string()].as_slice())
        );
        assert!(
            matches!(&children[0].kind, BlockKind::Directive { name, children, .. } if name == "figure" && children.len() == 1)
        );
        assert!(matches!(&children[1].kind, BlockKind::Code { text, .. } if text == ":::"));
        assert!(
            matches!(&blocks[1], BlockKind::Directive { name, attrs, children } if name == "page-break" && attrs.pairs.len() == 1 && children.is_empty())
        );
        assert_eq!(blocks[2], para("::not a directive"));
    }

    #[test]
    fn errors_carry_code_and_line() {
        assert_eq!(code_of("text\n\n```\ncode"), ("unclosed-fence", 3));
        assert_eq!(code_of("::: note\ntext"), ("unclosed-directive", 1));
        assert_eq!(code_of("text\n\n:::"), ("bad-directive", 3));
        assert_eq!(code_of("::: Not Valid"), ("bad-directive", 1));
        assert_eq!(code_of("- a\n    - b"), ("bad-indent", 2));
        assert_eq!(code_of("    indented code"), ("bad-indent", 1));
        assert_eq!(code_of("| a | b |\n|---|\n"), ("bad-table", 1));
        assert_eq!(code_of("| a |\n|---|\n| 1 | 2 |"), ("bad-table", 3));
        assert_eq!(code_of("| a |\n|---|\n| 1"), ("bad-table", 3));
        assert_eq!(code_of(&"> ".repeat(40)).0, "too-deep");
    }
}
