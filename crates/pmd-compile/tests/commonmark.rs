//! The body against CommonMark, on the examples of the CommonMark
//! specification: how the parser reads each, beside a CommonMark reader, is
//! recorded.

use std::fmt::Write as _;
use std::path::PathBuf;
use std::{env, fs};

use pmd_parser::{Align, Block, BlockKind, Inline, check, parse};
use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};

fn folder() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/commonmark")
}

/// The Markdown of each example of `tests/commonmark/examples.txt`, in order.
fn examples() -> Vec<String> {
    let fence = "`".repeat(32);
    let text = fs::read_to_string(folder().join("examples.txt")).unwrap();
    let mut examples = Vec::new();
    let mut open: Option<String> = None;
    for line in text.lines() {
        match &mut open {
            None if line == format!("{fence} example") => open = Some(String::new()),
            None => {}
            Some(_) if line == fence => examples.extend(open.take()),
            Some(example) => {
                example.push_str(&line.replace('→', "\t"));
                example.push('\n');
            }
        }
    }
    assert!(open.is_none());
    examples
}

/// A file with `markdown` as its body.
fn file(markdown: &str) -> String {
    let body = markdown.strip_suffix('\n').unwrap_or(markdown);
    format!("%PMD-0.1\n%PMD:meta\ntitle: -\n%PMD:body\n{body}\n%PMD:end\n")
}

fn quoted(text: &str) -> String {
    let text = text
        .replace('\\', "\\\\")
        .replace('\n', "\\n")
        .replace('\t', "\\t")
        .replace('"', "\\\"");
    format!("\"{text}\"")
}

/// Text that has come and is not written yet.
fn flush(out: &mut String, text: &mut String) {
    if !text.is_empty() {
        write!(out, "t{} ", quoted(text)).unwrap();
        text.clear();
    }
}

/// What a CommonMark reader makes of `markdown`, written so that it can be
/// compared with [`outline`]: the blocks, the inlines and the text, without
/// what a tree of PMD does not hold, which is the title of a link.
fn commonmark(markdown: &str) -> String {
    let mut out = String::new();
    let mut text = String::new();
    // What is open: whether it is a list item, and whether a paragraph was
    // opened for it. A CommonMark reader gives the text of an item of a tight
    // list with no paragraph around it, and a tree of PMD has one.
    let mut open: Vec<(bool, bool)> = Vec::new();
    for event in Parser::new_ext(markdown, Options::empty()) {
        let inline = matches!(
            &event,
            Event::Text(_)
                | Event::Code(_)
                | Event::SoftBreak
                | Event::HardBreak
                | Event::InlineHtml(_)
                | Event::Start(Tag::Emphasis | Tag::Strong | Tag::Link { .. } | Tag::Image { .. })
        );
        let block = matches!(
            &event,
            Event::Rule
                | Event::Html(_)
                | Event::Start(
                    Tag::Paragraph
                        | Tag::Heading { .. }
                        | Tag::BlockQuote(_)
                        | Tag::CodeBlock(_)
                        | Tag::HtmlBlock
                        | Tag::List(_)
                        | Tag::Item
                )
        );
        if let Some((true, paragraph)) = open.last_mut() {
            if inline && !*paragraph {
                *paragraph = true;
                out.push_str("p[ ");
            } else if *paragraph && (block || matches!(&event, Event::End(TagEnd::Item))) {
                flush(&mut out, &mut text);
                *paragraph = false;
                out.push_str("] ");
            }
        }
        match event {
            Event::Text(part) => text.push_str(&part),
            Event::SoftBreak => text.push('\n'),
            Event::Code(part) => {
                flush(&mut out, &mut text);
                write!(out, "c{} ", quoted(&part)).unwrap();
            }
            Event::HardBreak => {
                flush(&mut out, &mut text);
                out.push_str("br ");
            }
            Event::Rule => out.push_str("hr "),
            Event::Html(part) | Event::InlineHtml(part) => {
                flush(&mut out, &mut text);
                write!(out, "html{} ", quoted(&part)).unwrap();
            }
            Event::Start(tag) => {
                flush(&mut out, &mut text);
                let item = matches!(tag, Tag::Item);
                match tag {
                    Tag::Paragraph => out.push_str("p[ "),
                    Tag::Heading { level, .. } => write!(out, "h{}[ ", level as usize).unwrap(),
                    Tag::BlockQuote(_) => out.push_str("quote[ "),
                    Tag::CodeBlock(CodeBlockKind::Fenced(info)) => {
                        write!(out, "code({})[ ", quoted(&info)).unwrap();
                    }
                    Tag::CodeBlock(CodeBlockKind::Indented) => out.push_str("code(\"\")[ "),
                    Tag::HtmlBlock => out.push_str("htmlblock[ "),
                    Tag::List(Some(start)) => write!(out, "ol{start}[ ").unwrap(),
                    Tag::List(None) => out.push_str("ul[ "),
                    Tag::Item => out.push_str("item[ "),
                    Tag::Emphasis => out.push_str("em[ "),
                    Tag::Strong => out.push_str("strong[ "),
                    Tag::Link { dest_url, .. } => {
                        write!(out, "a({})[ ", quoted(&dest_url)).unwrap();
                    }
                    Tag::Image { dest_url, .. } => {
                        write!(out, "img({})[ ", quoted(&dest_url)).unwrap();
                    }
                    other => write!(out, "other({other:?})[ ").unwrap(),
                }
                open.push((item, false));
            }
            Event::End(_) => {
                flush(&mut out, &mut text);
                open.pop();
                out.push_str("] ");
            }
            other => {
                flush(&mut out, &mut text);
                write!(out, "other({other:?}) ").unwrap();
            }
        }
    }
    flush(&mut out, &mut text);
    out
}

/// The blocks of a body, written as [`commonmark`] writes what it reads.
/// What only PMD has, a directive, is written as nothing CommonMark has.
fn outline(blocks: &[Block]) -> String {
    let mut out = String::new();
    for block in blocks {
        match &block.kind {
            BlockKind::Heading { level, content, .. } => {
                write!(out, "h{level}[ {}] ", inlines(content)).unwrap();
            }
            BlockKind::Paragraph(content) => write!(out, "p[ {}] ", inlines(content)).unwrap(),
            BlockKind::Code { info, text } => {
                write!(out, "code({})[ ", quoted(info)).unwrap();
                if !text.is_empty() {
                    write!(out, "t{} ", quoted(&format!("{text}\n"))).unwrap();
                }
                out.push_str("] ");
            }
            BlockKind::Quote(children) => write!(out, "quote[ {}] ", outline(children)).unwrap(),
            BlockKind::List { start, items } => {
                match start {
                    Some(start) => write!(out, "ol{start}[ ").unwrap(),
                    None => out.push_str("ul[ "),
                }
                for item in items {
                    write!(out, "item[ {}] ", outline(item)).unwrap();
                }
                out.push_str("] ");
            }
            BlockKind::Table { align, head, rows } => {
                let align: Vec<&str> = align
                    .iter()
                    .map(|align| match align {
                        Align::None => "none",
                        Align::Left => "left",
                        Align::Center => "center",
                        Align::Right => "right",
                    })
                    .collect();
                write!(out, "table({})[ ", align.join(",")).unwrap();
                for (name, rows) in [("head", head), ("row", rows)] {
                    for row in rows {
                        write!(out, "{name}[ ").unwrap();
                        for cell in &row.cells {
                            write!(out, "cell[ {}] ", inlines(&cell.content)).unwrap();
                        }
                        out.push_str("] ");
                    }
                }
                out.push_str("] ");
            }
            BlockKind::Rule => out.push_str("hr "),
            BlockKind::Directive { .. } => out.push_str("directive "),
        }
    }
    out
}

fn inlines(content: &[Inline]) -> String {
    let mut out = String::new();
    let mut text = String::new();
    for inline in content {
        match inline {
            Inline::Text(part) => text.push_str(part),
            Inline::SoftBreak => text.push('\n'),
            other => {
                flush(&mut out, &mut text);
                match other {
                    Inline::Code(code) => write!(out, "c{} ", quoted(code)).unwrap(),
                    Inline::HardBreak => out.push_str("br "),
                    Inline::Emph(content) => write!(out, "em[ {}] ", inlines(content)).unwrap(),
                    Inline::Strong(content) => {
                        write!(out, "strong[ {}] ", inlines(content)).unwrap();
                    }
                    Inline::Link { target, content } => {
                        write!(out, "a({})[ {}] ", quoted(target), inlines(content)).unwrap();
                    }
                    Inline::Image { target, alt } => {
                        write!(out, "img({})[ ", quoted(target)).unwrap();
                        if !alt.is_empty() {
                            write!(out, "t{} ", quoted(alt)).unwrap();
                        }
                        out.push_str("] ");
                    }
                    _ => out.push_str("directive "),
                }
            }
        }
    }
    flush(&mut out, &mut text);
    out
}

/// How the parser reads one example: `refused` with the code of the error,
/// or `same` or `other` as its tree is what the CommonMark reader gives or is
/// not, with the code of the first rule of validity that the file breaks.
fn reading(markdown: &str) -> String {
    let file = file(markdown);
    match parse(&file) {
        Err(error) => format!("refused {}", error.code),
        Ok(document) => {
            let same = outline(&document.body) == commonmark(markdown);
            let reading = if same { "same" } else { "other" };
            match check(&document).first() {
                Some(problem) => format!("{reading} {}", problem.code),
                None => reading.to_string(),
            }
        }
    }
}

/// `tests/commonmark/readings.txt` holds one line for each example. The
/// examples that are read the same are what the body has of CommonMark, so a
/// line that stops saying `same` is a step back. After a deliberate change to
/// the parser, run the tests with `PMD_BLESS=1` to record the readings again.
#[test]
fn every_example_is_read_as_recorded() {
    let readings: Vec<String> = examples().iter().map(|example| reading(example)).collect();
    let count = |start: &str| readings.iter().filter(|r| r.starts_with(start)).count();
    let valid = |word: &str| readings.iter().filter(|r| *r == word).count();
    let mut record = format!(
        "# How the parser reads each example of `examples.txt`, beside a CommonMark reader.\n\
         # Written by the test `commonmark`. Of {}: read the same {}, read as something else {},\n\
         # refused for their syntax {}. Of those that are read, {} are not valid, for the\n\
         # rule that follows the word.\n",
        readings.len(),
        count("same"),
        count("other"),
        count("refused"),
        count("same") + count("other") - valid("same") - valid("other"),
    );
    for (index, reading) in readings.iter().enumerate() {
        writeln!(record, "{} {reading}", index + 1).unwrap();
    }
    let path = folder().join("readings.txt");
    if env::var_os("PMD_BLESS").is_some() {
        fs::write(&path, &record).unwrap();
    }
    let recorded = fs::read_to_string(&path).unwrap();
    for (got, want) in record.lines().zip(recorded.lines()) {
        assert_eq!(got, want, "the reading of an example differs");
    }
    assert_eq!(record.lines().count(), recorded.lines().count());
}
