//! Raw HTML, found where CommonMark 0.31.2 finds it (its sections 4.6 and
//! 6.6). Nothing here reads what a tag means: this module says where HTML
//! starts and where it ends, so that the blocks and the text around it are
//! the ones a Markdown reader sees. A valid file holds none (see `check`).

/// The tags that start an HTML block which ends with its closing tag.
const VERBATIM: [&str; 4] = ["pre", "script", "style", "textarea"];

/// The tags that start an HTML block which ends at a blank line, in the
/// order of the alphabet.
const BLOCKS: [&str; 62] = [
    "address",
    "article",
    "aside",
    "base",
    "basefont",
    "blockquote",
    "body",
    "caption",
    "center",
    "col",
    "colgroup",
    "dd",
    "details",
    "dialog",
    "dir",
    "div",
    "dl",
    "dt",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "frame",
    "frameset",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "head",
    "header",
    "hr",
    "html",
    "iframe",
    "legend",
    "li",
    "link",
    "main",
    "menu",
    "menuitem",
    "nav",
    "noframes",
    "ol",
    "optgroup",
    "option",
    "p",
    "param",
    "search",
    "section",
    "summary",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "title",
    "tr",
    "track",
    "ul",
];

/// How an HTML block ends, which is what CommonMark numbers from 1 to 7.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ends {
    /// With a line that holds the closing tag of `pre`, `script`, `style`
    /// or `textarea`.
    Verbatim,
    /// With a line that holds `-->`.
    Comment,
    /// With a line that holds `?>`.
    Instruction,
    /// With a line that holds `>`.
    Declaration,
    /// With a line that holds `]]>`.
    Cdata,
    /// Before a blank line. `true` if a paragraph does not end for it: the
    /// block starts with a tag that is not one of a known list.
    Blank(bool),
}

/// What kind of HTML block starts with `t`, a line without what indents it.
pub(crate) fn block_start(t: &str) -> Option<Ends> {
    let b = t.as_bytes();
    if b.first() != Some(&b'<') {
        return None;
    }
    if t.starts_with("<!--") {
        return Some(Ends::Comment);
    }
    if t.starts_with("<?") {
        return Some(Ends::Instruction);
    }
    if t.starts_with("<![CDATA[") {
        return Some(Ends::Cdata);
    }
    if b.get(1) == Some(&b'!') && b.get(2).is_some_and(u8::is_ascii_alphabetic) {
        return Some(Ends::Declaration);
    }
    let closing = b.get(1) == Some(&b'/');
    let from = if closing { 2 } else { 1 };
    let letters = b[from..]
        .iter()
        .take_while(|c| c.is_ascii_alphanumeric())
        .count();
    let name = &t[from..from + letters];
    let after = &t[from + letters..];
    let is = |names: &[&str]| names.iter().any(|known| name.eq_ignore_ascii_case(known));
    let ended = after.is_empty() || after.starts_with([' ', '\t', '>']);
    if !closing && ended && is(&VERBATIM) {
        return Some(Ends::Verbatim);
    }
    if (ended || after.starts_with("/>")) && is(&BLOCKS) {
        return Some(Ends::Blank(false));
    }
    // Any other tag, whole and alone on its line. A tag that opens is not
    // one of the four above, with whatever follows its name.
    let len = if closing { closing_tag(b) } else { open_tag(b) }?;
    let alone = t[len..].bytes().all(|c| c == b' ' || c == b'\t');
    let name = &t[from..from + name_len(&b[from..])];
    let verbatim = !closing
        && VERBATIM
            .iter()
            .any(|known| name.eq_ignore_ascii_case(known));
    (alone && !verbatim).then_some(Ends::Blank(true))
}

/// Whether `line` is the last of an HTML block that does not end at a blank
/// line.
pub(crate) fn block_ends(ends: Ends, line: &str) -> bool {
    match ends {
        Ends::Verbatim => {
            let b = line.as_bytes();
            let closes = |at: usize| {
                VERBATIM.iter().any(|name| {
                    let end = at + 2 + name.len();
                    b.get(end) == Some(&b'>')
                        && line
                            .get(at + 2..end)
                            .is_some_and(|found| found.eq_ignore_ascii_case(name))
                })
            };
            line.match_indices("</").any(|(at, _)| closes(at))
        }
        Ends::Comment => line.contains("-->"),
        Ends::Instruction => line.contains("?>"),
        Ends::Declaration => line.contains('>'),
        Ends::Cdata => line.contains("]]>"),
        Ends::Blank(_) => false,
    }
}

/// What has been looked for in a text and is not there, so that it is
/// looked for once: the end of a comment, of a processing instruction, of a
/// declaration and of a CDATA section.
#[derive(Default)]
pub(crate) struct Missing {
    comment: bool,
    instruction: bool,
    declaration: bool,
    cdata: bool,
}

/// The length of the HTML that `src` has at `pos`, where a `<` is: a tag
/// that opens or closes, a comment, a processing instruction, a declaration
/// or a CDATA section.
pub(crate) fn inline(src: &str, pos: usize, missing: &mut Missing) -> Option<usize> {
    let s = &src[pos..];
    let b = s.as_bytes();
    // The end of what starts here, after `skip` bytes, if it has one.
    let until = |skip: usize, end: &str, missing: &mut bool| {
        if *missing {
            return None;
        }
        let found = s.get(skip..)?.find(end).map(|at| skip + at + end.len());
        *missing = found.is_none();
        found
    };
    if let Some(rest) = s.strip_prefix("<!--") {
        if rest.starts_with('>') {
            return Some(5);
        }
        if rest.starts_with("->") {
            return Some(6);
        }
        return until(4, "-->", &mut missing.comment);
    }
    if s.starts_with("<?") {
        return until(2, "?>", &mut missing.instruction);
    }
    if s.starts_with("<![CDATA[") {
        return until(9, "]]>", &mut missing.cdata);
    }
    if s.starts_with("<!") {
        let letter = b.get(2).is_some_and(u8::is_ascii_alphabetic);
        return until(2, ">", &mut missing.declaration).filter(|_| letter);
    }
    if s.starts_with("</") {
        return closing_tag(b);
    }
    open_tag(b)
}

/// The length of the tag name that `b` starts with: a letter, then letters,
/// digits and hyphens.
fn name_len(b: &[u8]) -> usize {
    if !b.first().is_some_and(u8::is_ascii_alphabetic) {
        return 0;
    }
    b.iter()
        .take_while(|c| c.is_ascii_alphanumeric() || **c == b'-')
        .count()
}

/// Where the white space that `b` has at `at` ends: spaces, tabs and one
/// line end at most.
fn gap(b: &[u8], mut at: usize) -> usize {
    let blank = |at: usize| matches!(b.get(at), Some(b' ' | b'\t'));
    while blank(at) {
        at += 1;
    }
    if b.get(at) == Some(&b'\n') {
        at += 1;
        while blank(at) {
            at += 1;
        }
    }
    at
}

/// The length of the closing tag that `b` starts with: `</`, a name,
/// white space if any, and `>`.
fn closing_tag(b: &[u8]) -> Option<usize> {
    let name = name_len(b.get(2..)?);
    let end = gap(b, 2 + name);
    (name > 0 && b.get(end) == Some(&b'>')).then_some(end + 1)
}

/// The length of the open tag that `b` starts with: `<`, a name, attributes
/// with white space before each, white space if any, a `/` if any, and `>`.
fn open_tag(b: &[u8]) -> Option<usize> {
    let name = name_len(&b[1..]);
    if name == 0 {
        return None;
    }
    let mut at = 1 + name;
    loop {
        let start = gap(b, at);
        let first = |c: &u8| c.is_ascii_alphabetic() || matches!(c, b'_' | b':');
        if start == at || !b.get(start).is_some_and(first) {
            at = start;
            break;
        }
        let part = |c: &&u8| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b':' | b'-');
        at = start + b[start..].iter().take_while(part).count();
        // A value, after an equals sign: between quotes of one kind, or
        // with no white space and none of a few characters.
        let equals = gap(b, at);
        if b.get(equals) != Some(&b'=') {
            continue;
        }
        let value = gap(b, equals + 1);
        at = match b.get(value)? {
            quote @ (b'"' | b'\'') => {
                let close = b[value + 1..].iter().position(|c| c == quote)?;
                value + close + 2
            }
            _ => {
                let bare = |c: &&u8| {
                    !matches!(
                        c,
                        b' ' | b'\t' | b'\n' | b'"' | b'\'' | b'=' | b'<' | b'>' | b'`'
                    )
                };
                let len = b[value..].iter().take_while(bare).count();
                if len == 0 {
                    return None;
                }
                value + len
            }
        };
    }
    if b.get(at) == Some(&b'/') {
        at += 1;
    }
    (b.get(at) == Some(&b'>')).then_some(at + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn len(s: &str) -> Option<usize> {
        inline(s, 0, &mut Missing::default())
    }

    #[test]
    fn a_tag_is_found_whole() {
        for tag in [
            "<a>",
            "<b2/>",
            "<a  />",
            "<b2\ndata=\"foo\" >",
            "<a foo=\"bar\" bam = 'baz <em>\"</em>'\n_boolean zoop:33=zoop:33 />",
            "<responsive-image src=\"foo.jpg\" />",
            "</a>",
            "</foo >",
            "<a href=\"\\*\">",
        ] {
            assert_eq!(len(tag), Some(tag.len()), "{tag:?}");
            assert_eq!(len(&format!("{tag} and more")), Some(tag.len()), "{tag:?}");
        }
        for text in [
            "<33>",
            "<__>",
            "<a h*#ref=\"hi\">",
            "<a href=\"hi'>",
            "<a href=hi'>",
            "< a>",
            "<foo bar=baz\nbim!bop />",
            "<a href='bar'title=title>",
            "</a href=\"foo\">",
            "<a href=\"",
            "<a\n\nb>",
            "<",
            "</>",
        ] {
            assert_eq!(len(text), None, "{text:?}");
        }
    }

    #[test]
    fn a_comment_and_its_kind_end_where_their_last_characters_are() {
        for (text, found) in [
            ("<!-- a -- b -->c", 15),
            ("<!-->a -->", 5),
            ("<!--->a -->", 6),
            ("<!---->", 7),
            ("<?php echo $a; ?>b ?>", 17),
            ("<!ELEMENT br EMPTY>b>", 19),
            ("<![CDATA[>&<]]>]]>", 15),
        ] {
            assert_eq!(len(text), Some(found), "{text:?}");
        }
        for text in ["<!-- a", "<? a >", "<!a", "<![CDATA[ a ]>", "<!1>", "<!>"] {
            assert_eq!(len(text), None, "{text:?}");
        }
    }

    #[test]
    fn an_end_that_is_not_there_is_looked_for_once() {
        let text = "<!-- <!-- <? <? <!a <!a <![CDATA[ <![CDATA[";
        let mut missing = Missing::default();
        for (at, _) in text.match_indices('<') {
            assert_eq!(inline(text, at, &mut missing), None);
        }
        assert!(missing.comment && missing.instruction && missing.declaration && missing.cdata);
        // The two comments that need no end are found all the same.
        assert_eq!(inline("<!-- <!-->", 5, &mut missing), Some(5));
    }

    #[test]
    fn a_line_starts_a_block_of_html_as_its_tag_says() {
        for (line, ends) in [
            ("<pre>", Ends::Verbatim),
            ("<SCRIPT type=\"a\">", Ends::Verbatim),
            ("<style", Ends::Verbatim),
            ("<textarea\tx", Ends::Verbatim),
            ("<!-- a", Ends::Comment),
            ("<?php", Ends::Instruction),
            ("<!DOCTYPE html>", Ends::Declaration),
            ("<![CDATA[", Ends::Cdata),
            ("<div", Ends::Blank(false)),
            ("</DIV>", Ends::Blank(false)),
            ("<table><tr>", Ends::Blank(false)),
            ("<hr/>", Ends::Blank(false)),
            ("<h1 class=x>text", Ends::Blank(false)),
            ("<a href=\"foo\">", Ends::Blank(true)),
            ("</ins>  ", Ends::Blank(true)),
            ("<del />\t", Ends::Blank(true)),
            ("</pre>", Ends::Blank(true)),
        ] {
            assert_eq!(block_start(line), Some(ends), "{line:?}");
        }
        for line in [
            "<a> text",
            "<del>text</del>",
            "<pre/>",
            "<prex>x",
            "<divx",
            "<",
            "< div>",
            "text <div>",
            "<a href=\"foo",
            "<http://a.b>",
        ] {
            assert_eq!(block_start(line), None, "{line:?}");
        }
    }

    #[test]
    fn a_block_of_html_ends_with_the_line_that_holds_its_end() {
        assert!(block_ends(Ends::Verbatim, "a </PRE> b"));
        assert!(block_ends(Ends::Verbatim, "</pre </style>"));
        assert!(!block_ends(Ends::Verbatim, "</pre </div>"));
        assert!(block_ends(Ends::Comment, "<!-->"));
        assert!(!block_ends(Ends::Comment, "<!-- a"));
        assert!(block_ends(Ends::Instruction, "a ?> b"));
        assert!(block_ends(Ends::Declaration, "a>"));
        assert!(block_ends(Ends::Cdata, "]]>"));
        assert!(!block_ends(Ends::Cdata, "]] >"));
        assert!(!block_ends(Ends::Blank(false), "</div>"));
    }
}
