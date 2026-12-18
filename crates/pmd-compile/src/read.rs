//! Reads Markdown as the blocks of a body.

use std::ops::Range;

use pmd_parser::{Align, Attrs, Block, BlockKind, Cell, Inline, TableRow};
use pulldown_cmark::{
    Alignment, BlockQuoteKind, CodeBlockKind, Event, LinkType, Options, Parser, Tag,
};

/// Something the compiler did that the author may want to know of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    /// The line of the Markdown file.
    pub line: usize,
    pub text: String,
}

/// What a Markdown file holds.
pub(crate) struct Markdown {
    /// The block between two `---` lines at the top of the file, with its line.
    pub front: Option<(usize, String)>,
    /// The `line` of each block is its line in the Markdown file.
    pub blocks: Vec<Block>,
    pub notes: Vec<Note>,
}

/// Reads CommonMark with pipe tables, a metadata block and the quotes that
/// GitHub shows as notes. An attribute block that ends a heading is read as
/// PMD reads it.
///
/// A footnote is a `footnote` directive where the Markdown has its text,
/// and a link to it where the Markdown refers to it.
///
/// What PMD has no syntax for is read as PMD reads it, as plain text:
/// strikethrough, task lists and math. So is raw HTML, apart from a
/// comment, which is left out, and `<br>`, which is a hard break.
pub(crate) fn read(source: &str) -> Markdown {
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_YAML_STYLE_METADATA_BLOCKS
        | Options::ENABLE_GFM;
    let mut starts = vec![0];
    starts.extend(source.match_indices('\n').map(|(at, _)| at + 1));
    let mut reader = Reader {
        source,
        events: Parser::new_ext(source, options)
            .into_offset_iter()
            .collect(),
        at: 0,
        starts,
        front: None,
        notes: Vec::new(),
    };
    let blocks = reader.blocks();
    Markdown {
        front: reader.front,
        blocks,
        notes: reader.notes,
    }
}

struct Reader<'a> {
    source: &'a str,
    events: Vec<(Event<'a>, Range<usize>)>,
    /// The index of the next event.
    at: usize,
    /// Where each line of the source starts.
    starts: Vec<usize>,
    front: Option<(usize, String)>,
    notes: Vec<Note>,
}

impl<'a> Reader<'a> {
    fn peek(&self) -> Option<&Event<'a>> {
        self.events.get(self.at).map(|(event, _)| event)
    }

    /// The line of the next event.
    fn line(&self) -> usize {
        let offset = self.events.get(self.at).map_or(0, |(_, range)| range.start);
        self.starts.partition_point(|&start| start <= offset)
    }

    fn note(&mut self, line: usize, text: impl Into<String>) {
        self.notes.push(Note {
            line,
            text: text.into(),
        });
    }

    /// Steps over the event that ends what was being read.
    fn end(&mut self) {
        debug_assert!(matches!(self.peek(), Some(Event::End(_)) | None));
        self.at += 1;
    }

    /// The text of the events up to the end of what was being read.
    fn raw(&mut self) -> String {
        let mut text = String::new();
        while let Some(event) = self.peek() {
            match event {
                Event::End(_) => break,
                Event::Text(part) | Event::Html(part) | Event::InlineHtml(part) => {
                    text.push_str(part);
                }
                _ => {}
            }
            self.at += 1;
        }
        self.end();
        text
    }

    /// The last line of the code block that is being read, between lines of
    /// backticks or tildes, if it has no closing line: it ends where what
    /// holds it ends. `range` is where the block is in the source. A closing
    /// line is what the block has after its text, or after its first line
    /// where it has no text.
    fn left_open(&self, range: &Range<usize>) -> Option<usize> {
        let texts = self.events[self.at..]
            .iter()
            .take_while(|(event, _)| !matches!(event, Event::End(_)))
            .filter(|(event, _)| matches!(event, Event::Text(_)));
        let block = &self.source[range.clone()];
        let first = block.find('\n').map_or(block.len(), |at| at + 1);
        let text_end = texts
            .map(|(_, text)| text.end)
            .max()
            .unwrap_or(range.start + first)
            .clamp(range.start, range.end);
        if self.source[text_end..range.end].contains(['`', '~']) {
            return None;
        }
        let last = range.end.saturating_sub(1).max(range.start);
        Some(self.starts.partition_point(|&start| start <= last))
    }

    /// The blocks up to the end of what holds them.
    fn blocks(&mut self) -> Vec<Block> {
        let mut out = Vec::new();
        while let Some(event) = self.peek() {
            let line = self.line();
            let range = self.events[self.at].1.clone();
            let kind = match event.clone() {
                Event::End(_) => break,
                Event::Rule => {
                    self.at += 1;
                    BlockKind::Rule
                }
                Event::Start(tag) if is_block(&tag) => {
                    self.at += 1;
                    match self.block(tag, line, range) {
                        Some(kind) => kind,
                        None => continue,
                    }
                }
                // In a list with no blank lines, the text of an item is not
                // in a paragraph.
                _ => BlockKind::Paragraph(self.inlines()),
            };
            out.push(Block { line, kind });
        }
        out
    }

    /// The block that `tag` starts, if it is one that the body holds.
    fn block(&mut self, tag: Tag<'a>, line: usize, range: Range<usize>) -> Option<BlockKind> {
        Some(match tag {
            Tag::Paragraph => {
                let content = self.inlines();
                self.end();
                BlockKind::Paragraph(content)
            }
            Tag::Heading { level, .. } => {
                let mut content = self.inlines();
                self.end();
                BlockKind::Heading {
                    level: level as u8,
                    attrs: trailing_attrs(&mut content, &self.source[range]),
                    content,
                }
            }
            Tag::BlockQuote(kind) => {
                let children = self.blocks();
                self.end();
                let class = match kind {
                    None => return Some(BlockKind::Quote(children)),
                    Some(BlockQuoteKind::Note) => None,
                    Some(BlockQuoteKind::Tip) => Some("tip"),
                    Some(BlockQuoteKind::Important) => Some("important"),
                    Some(BlockQuoteKind::Warning) => Some("warning"),
                    Some(BlockQuoteKind::Caution) => Some("caution"),
                };
                BlockKind::Directive {
                    name: "note".to_string(),
                    attrs: Attrs {
                        classes: class.iter().map(|class| class.to_string()).collect(),
                        ..Attrs::default()
                    },
                    children,
                }
            }
            Tag::CodeBlock(kind) => {
                let info = match kind {
                    CodeBlockKind::Fenced(info) => {
                        if let Some(last) = self.left_open(&range) {
                            let text = format!(
                                "a code block with no closing line is closed after line {last}"
                            );
                            self.note(line, text);
                        }
                        info.to_string()
                    }
                    CodeBlockKind::Indented => String::new(),
                };
                let text = self.raw();
                let text = text.strip_suffix('\n').unwrap_or(&text).to_string();
                BlockKind::Code {
                    info,
                    text,
                    open: false,
                }
            }
            Tag::HtmlBlock => {
                let raw = self.raw();
                let html = without_comments(&raw);
                if html.len() < raw.len() {
                    self.note(line, LEFT_OUT);
                }
                let mut content = Vec::new();
                for text in html.lines().filter(|text| !text.trim().is_empty()) {
                    if !content.is_empty() {
                        content.push(Inline::SoftBreak);
                    }
                    content.push(Inline::Text(text.to_string()));
                }
                if content.is_empty() {
                    return None;
                }
                self.note(line, "HTML is kept as the text it is");
                BlockKind::Paragraph(content)
            }
            Tag::List(start) => {
                let mut items = Vec::new();
                while matches!(self.peek(), Some(Event::Start(Tag::Item))) {
                    self.at += 1;
                    items.push(self.blocks());
                    self.end();
                }
                self.end();
                BlockKind::List { start, items }
            }
            Tag::Table(alignment) => {
                let align = alignment.iter().map(|alignment| match alignment {
                    Alignment::None => Align::None,
                    Alignment::Left => Align::Left,
                    Alignment::Center => Align::Center,
                    Alignment::Right => Align::Right,
                });
                let mut head = Vec::new();
                let mut rows = Vec::new();
                loop {
                    let line = self.line();
                    let header = match self.peek() {
                        Some(Event::Start(Tag::TableHead)) => true,
                        Some(Event::Start(Tag::TableRow)) => false,
                        _ => break,
                    };
                    self.at += 1;
                    let mut cells = Vec::new();
                    while matches!(self.peek(), Some(Event::Start(Tag::TableCell))) {
                        self.at += 1;
                        cells.push(Cell {
                            content: self.inlines(),
                            plain: false,
                            join: None,
                        });
                        self.end();
                    }
                    self.end();
                    let row = TableRow {
                        line,
                        attrs: Attrs::default(),
                        cells,
                    };
                    if header {
                        head.push(row);
                    } else {
                        rows.push(row);
                    }
                }
                self.end();
                BlockKind::Table {
                    align: align.collect(),
                    head,
                    rows,
                }
            }
            Tag::FootnoteDefinition(label) => {
                let mut children = self.blocks();
                self.end();
                // The note starts with what the text calls it by.
                let mark = Inline::Text(format!("[{label}] "));
                match children.first_mut().map(|first| &mut first.kind) {
                    Some(BlockKind::Paragraph(content)) => content.insert(0, mark),
                    _ => children.insert(
                        0,
                        Block {
                            line,
                            kind: BlockKind::Paragraph(vec![mark]),
                        },
                    ),
                }
                BlockKind::Directive {
                    name: "footnote".to_string(),
                    attrs: Attrs {
                        id: Some(footnote_id(&label)),
                        ..Attrs::default()
                    },
                    children,
                }
            }
            Tag::MetadataBlock(_) => {
                let text = self.raw();
                self.front.get_or_insert((line, text));
                return None;
            }
            // Not asked for, so not given. If it is, its content is kept.
            _ => {
                let children = self.blocks();
                self.end();
                BlockKind::Quote(children)
            }
        })
    }

    /// The inlines up to the end of what holds them, or up to a block.
    fn inlines(&mut self) -> Vec<Inline> {
        let mut out = Vec::new();
        while let Some(event) = self.peek() {
            let line = self.line();
            let event = event.clone();
            if matches!(event, Event::End(_) | Event::Rule) {
                break;
            }
            if matches!(&event, Event::Start(tag) if is_block(tag)) {
                break;
            }
            self.at += 1;
            match event {
                Event::Text(text) => out.push(Inline::Text(text.to_string())),
                Event::Code(text) => out.push(Inline::Code(text.to_string())),
                Event::SoftBreak => out.push(Inline::SoftBreak),
                Event::HardBreak => out.push(Inline::HardBreak),
                Event::Html(html) | Event::InlineHtml(html) => {
                    let tag: String = html.chars().filter(|ch| !ch.is_whitespace()).collect();
                    let kept = without_comments(&html);
                    if kept.len() < html.len() {
                        self.note(line, LEFT_OUT);
                    }
                    let html = kept;
                    if matches!(tag.to_ascii_lowercase().as_str(), "<br>" | "<br/>") {
                        out.push(Inline::HardBreak);
                    } else if !html.is_empty() {
                        self.note(line, "HTML is kept as the text it is");
                        out.push(Inline::Text(html));
                    }
                }
                Event::FootnoteReference(label) => out.push(Inline::Link {
                    target: format!("#{}", footnote_id(&label)),
                    title: String::new(),
                    content: vec![Inline::Text(format!("[{label}]"))],
                }),
                Event::Start(Tag::Emphasis) => {
                    let content = self.inlines();
                    self.end();
                    out.push(Inline::Emph(content));
                }
                Event::Start(Tag::Strong) => {
                    let content = self.inlines();
                    self.end();
                    out.push(Inline::Strong(content));
                }
                Event::Start(Tag::Link {
                    link_type,
                    dest_url,
                    title,
                    ..
                }) => {
                    let content = self.inlines();
                    self.end();
                    let target = match link_type {
                        LinkType::Email if !dest_url.contains(':') => format!("mailto:{dest_url}"),
                        _ => dest_url.to_string(),
                    };
                    let title = title.to_string();
                    out.push(Inline::Link {
                        target,
                        title,
                        content,
                    });
                }
                Event::Start(Tag::Image {
                    dest_url, title, ..
                }) => {
                    let content = self.inlines();
                    self.end();
                    out.push(Inline::Image {
                        target: dest_url.to_string(),
                        title: title.to_string(),
                        alt: plain(&content),
                    });
                }
                // Not asked for, so not given. If it is, its content is kept.
                Event::Start(_) => {
                    out.extend(self.inlines());
                    self.end();
                }
                _ => {}
            }
        }
        out
    }
}

/// Takes the attribute block that ends a heading out of its content, by
/// the rule of PMD: after a space, in the syntax of section 3.2 of
/// `SPEC.md`. `source` is the heading as the Markdown has it, where a brace
/// after a backslash starts no block.
fn trailing_attrs(content: &mut [Inline], source: &str) -> Attrs {
    let none = Attrs::default();
    let Some(Inline::Text(text)) = content.last_mut() else {
        return none;
    };
    if !text.ends_with('}') {
        return none;
    }
    // The block starts at the first brace from which the parser reads one.
    let read = |block: &str| {
        let written = source.lines().any(|line| {
            let before = line.trim_end().strip_suffix(block);
            before.is_some_and(|before| before.ends_with(' '))
        });
        let file = format!("%PMD-0.1\n%PMD:meta\n%PMD:body\n# - {block}\n%PMD:end\n");
        let heading = pmd_parser::parse(&file).ok()?.body.into_iter().next()?;
        match heading.kind {
            BlockKind::Heading { attrs, content, .. } => {
                let whole = content == [Inline::Text("-".to_string())];
                (written && whole && attrs != none).then_some(attrs)
            }
            _ => None,
        }
    };
    let mut braces = text.match_indices('{').map(|(at, _)| at);
    let found = braces.find_map(|open| Some((open, read(&text[open..])?)));
    match found {
        Some((open, attrs)) => {
            text.truncate(open);
            attrs
        }
        None => none,
    }
}

/// The id of the footnote that the Markdown calls `label`.
fn footnote_id(label: &str) -> String {
    let part = |ch: char| match ch {
        ch if ch.is_ascii_alphanumeric() || ch == '_' => ch,
        _ => '-',
    };
    format!("fn-{}", label.chars().map(part).collect::<String>())
}

/// Whether the tag starts a block.
fn is_block(tag: &Tag<'_>) -> bool {
    !matches!(
        tag,
        Tag::Emphasis
            | Tag::Strong
            | Tag::Strikethrough
            | Tag::Superscript
            | Tag::Subscript
            | Tag::Link { .. }
            | Tag::Image { .. }
    )
}

/// An id or a class, as an attribute block writes it.
pub(crate) fn is_name(name: &str) -> bool {
    let part = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b':');
    !name.is_empty() && name.bytes().all(part)
}

/// The note on a comment: it is no text of the document, and PMD has no
/// place for it.
const LEFT_OUT: &str = "a comment in HTML is left out";

/// HTML without its comments.
fn without_comments(html: &str) -> String {
    let mut out = String::new();
    let mut rest = html;
    while let Some(open) = rest.find("<!--") {
        out.push_str(&rest[..open]);
        rest = match rest[open..].find("-->") {
            Some(close) => &rest[open + close + 3..],
            None => "",
        };
    }
    out.push_str(rest);
    out
}

/// The text of inlines, without their markup: what an image has for its
/// alternative text.
pub(crate) fn plain(inlines: &[Inline]) -> String {
    let mut out = String::new();
    for inline in inlines {
        match inline {
            Inline::Text(text) | Inline::Code(text) | Inline::Html(text) => out.push_str(text),
            Inline::Emph(content)
            | Inline::Strong(content)
            | Inline::Link { content, .. }
            | Inline::Directive { content, .. } => out.push_str(&plain(content)),
            Inline::Image { alt, .. } => out.push_str(alt),
            Inline::SoftBreak | Inline::HardBreak => out.push(' '),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::read;

    /// Numbers to pick from, one after another, the same on every run.
    struct Dice(u64);

    impl Dice {
        fn roll(&mut self, sides: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 % sides as u64) as usize
        }
    }

    /// What a line starts with: the marks of quotes and of list items, and
    /// spaces.
    const HOLDS: [&str; 12] = [
        "", "", "", "", "> ", ">", "- ", "1. ", "  ", "   ", "    ", "> > ",
    ];

    /// What follows the start of a line: lines that open a code block, or
    /// close one, or do neither.
    const FENCES: [&str; 14] = [
        "```",
        "```",
        "````",
        "~~~",
        "~~~~~",
        "``` rust",
        "~~~ a `b`",
        "~~~ ~~",
        "``` ",
        "text",
        "code",
        "",
        "",
        "# heading",
    ];

    /// The note on a code block with no closing line is on the blocks that a
    /// reader of PMD finds open in the same text, and on no other: the lines
    /// of the notes on made-up Markdown are the lines of its errors.
    #[test]
    fn a_code_block_with_no_closing_line_has_a_note() {
        let mut dice = Dice(0x9E37_79B9_7F4A_7C15);
        let (mut read_both, mut open) = (0, 0);
        for _ in 0..20_000 {
            let mut body = String::new();
            for _ in 0..1 + dice.roll(8) {
                for _ in 0..dice.roll(3) {
                    body.push_str(HOLDS[dice.roll(HOLDS.len())]);
                }
                body.push_str(FENCES[dice.roll(FENCES.len())]);
                body.push('\n');
            }
            let file = format!("%PMD-0.1\n%PMD:meta\ntitle: -\n%PMD:body\n{body}\n%PMD:end\n");
            let Ok(document) = pmd_parser::parse(&file) else {
                continue;
            };
            read_both += 1;
            // The body starts on the fifth line of the file.
            let errors: Vec<usize> = pmd_parser::check(&document)
                .iter()
                .filter(|error| error.code == "unclosed-fence")
                .map(|error| error.line - 4)
                .collect();
            let notes: Vec<usize> = read(&body)
                .notes
                .iter()
                .filter(|note| note.text.contains("no closing line"))
                .map(|note| note.line)
                .collect();
            open += usize::from(!errors.is_empty());
            assert_eq!(notes, errors, "{body:?}");
        }
        // Enough of the bodies have a block left open for this to say something.
        assert!(
            read_both > 19_000 && open > 10_000,
            "{read_both} bodies read, {open} with a code block left open"
        );
    }
}
