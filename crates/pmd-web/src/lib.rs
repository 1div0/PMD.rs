//! What a web page needs to show a PMD file: the reference implementation
//! as a WebAssembly module.
//!
//! [`Viewer`] opens a file and gives its pages as SVG, the words and links
//! of each page for the layer that a reader selects text and follows links
//! on, the embedded fonts, and the file as a PDF. Everything a page gets is
//! text as JSON or SVG, or bytes.
//!
//! The module has no bindings made by a tool. A page writes a file into
//! the buffer that `pmd_input` gives, calls a function, and reads the
//! answer from `pmd_result`: see `web/pmd.js`. No code here is `unsafe`,
//! but the functions of the module are exported by name, which the
//! language counts as such.

use std::fmt::Write;

use pmd_layout::{Item, Layout};
use pmd_parser::{Document, Error};
use pmd_style::Units;

#[cfg(target_arch = "wasm32")]
mod module;

/// A file that a page has opened.
#[derive(Default)]
pub struct Viewer {
    source: String,
    layout: Option<Layout>,
    /// Whether the file has a layout section that is not the layout of its
    /// document. The pages are then what the section says.
    stale: bool,
    /// The layout of the document of such a file, if it can be laid out.
    fresh: Option<Layout>,
}

/// Writes text as a JSON string.
fn string(out: &mut String, text: &str) {
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            ch if u32::from(ch) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", u32::from(ch));
            }
            ch => out.push(ch),
        }
    }
    out.push('"');
}

/// Writes units as points, with as many decimals as are needed.
fn pt(out: &mut String, units: Units) {
    let sign = if units < 0 { "-" } else { "" };
    let (whole, part) = (units.abs() / 1000, units.abs() % 1000);
    let _ = write!(out, "{sign}{whole}");
    if part > 0 {
        let digits = format!("{part:03}");
        let _ = write!(out, ".{}", digits.trim_end_matches('0'));
    }
}

/// Writes numbers in points, each after a comma.
fn pts(out: &mut String, numbers: &[Units]) {
    for number in numbers {
        out.push(',');
        pt(out, *number);
    }
}

fn problem(out: &mut String, error: &Error, warning: bool) {
    let _ = write!(out, "{{\"line\":{},\"code\":", error.line);
    string(out, error.code);
    out.push_str(",\"message\":");
    string(out, &error.message);
    let _ = write!(out, ",\"warning\":{warning}}}");
}

/// Lays a document out, or paints what its layout section says: a viewer
/// does not lay out a document that has its layout recorded.
fn pages(doc: &Document<'_>) -> Result<Layout, Error> {
    match doc.layout {
        Some(_) => pmd_layout::paint(doc),
        None => pmd_layout::layout(doc),
    }
}

impl Viewer {
    /// Opens a file, and says as JSON what a page shows of it before any of
    /// its pages: whether it is valid, with every problem found; its title
    /// and language; how many pages it has and how large they are; the
    /// label of each page; how many fonts it embeds; the place of every
    /// id; and its headings with their places.
    ///
    /// A layout section is painted as it is, and checked: `stale` says
    /// whether it is another layout than that of the document, and the
    /// problems then say where the two part.
    pub fn open(&mut self, source: String) -> String {
        *self = Viewer {
            source,
            ..Viewer::default()
        };
        let mut problems = Vec::new();
        let mut out = String::from("{");
        let doc = match pmd_parser::parse(&self.source) {
            Ok(doc) => Some(doc),
            Err(error) => {
                problems.push((error, false));
                None
            }
        };
        if let Some(doc) = &doc {
            problems.extend(pmd_parser::check(doc).into_iter().map(|e| (e, false)));
            for (key, value) in [("title", "title"), ("lang", "lang")] {
                if let Some(value) = doc.meta_value(value) {
                    let _ = write!(out, "\"{key}\":");
                    string(&mut out, value);
                    out.push(',');
                }
            }
            let _ = write!(out, "\"recorded\":{},", doc.layout.is_some());
        }
        if let Some(doc) = doc.as_ref().filter(|_| problems.is_empty()) {
            match pages(doc) {
                Ok(layout) => {
                    if let Some(section) = &doc.layout {
                        let fresh = pmd_layout::layout(doc);
                        let confirmed = match &fresh {
                            Ok(fresh) => fresh.confirm(section),
                            Err(error) => Err(error.clone()),
                        };
                        if let Err(error) = confirmed {
                            problems.push((error, false));
                            (self.stale, self.fresh) = (true, fresh.ok());
                        }
                    }
                    describe(&mut out, &layout, doc);
                    let warnings = layout.warnings.iter().cloned();
                    problems.extend(warnings.map(|warning| (warning, true)));
                    self.layout = Some(layout);
                }
                Err(error) => problems.push((error, false)),
            }
        }
        let _ = write!(out, "\"stale\":{},", self.stale);
        let _ = write!(out, "\"valid\":{},\"problems\":[", self.layout.is_some());
        for (index, (error, warning)) in problems.iter().enumerate() {
            if index > 0 {
                out.push(',');
            }
            problem(&mut out, error, *warning);
        }
        out.push_str("]}");
        out
    }

    /// A page as an SVG document. Pages are counted from zero.
    pub fn page(&self, index: usize) -> Option<String> {
        let layout = self.layout.as_ref()?;
        (index < layout.pages.len()).then(|| layout.page_svg(index))
    }

    /// What a reader selects and follows on a page, as JSON: every word
    /// with its left end, its baseline, its size, its face and its text,
    /// every part of a link with its box and what it leads to, and every
    /// form field with its name, its kind, the value it stands for if it is
    /// a choice, what the form section gives it, its box, and the face and
    /// the size of what is typed into it. Lengths are in points from the
    /// top left corner of the page.
    pub fn text(&self, index: usize) -> Option<String> {
        let items = self.layout.as_ref()?.pages.get(index)?;
        let doc = pmd_parser::parse(&self.source).ok()?;
        let kinds = doc.field_list();
        let (mut words, mut links, mut fields) = (String::new(), String::new(), String::new());
        for item in items {
            match item {
                Item::Field {
                    x,
                    y,
                    width,
                    height,
                    name,
                    value,
                    face,
                    size,
                    ..
                } => {
                    let Some(field) = kinds.iter().find(|field| field.name == name) else {
                        continue;
                    };
                    fields.push_str(if fields.is_empty() { "[" } else { ",[" });
                    string(&mut fields, name);
                    fields.push(',');
                    string(&mut fields, field.kind);
                    for text in [value.as_deref(), doc.form_value(name)] {
                        fields.push(',');
                        match text {
                            Some(text) => string(&mut fields, text),
                            None => fields.push_str("null"),
                        }
                    }
                    pts(&mut fields, &[*x, *y, *width, *height]);
                    let _ = write!(fields, ",{face}");
                    pts(&mut fields, &[*size]);
                    fields.push(']');
                }
                Item::Text(run) => {
                    words.push_str(if words.is_empty() { "[" } else { ",[" });
                    let _ = write!(words, "{}", run.face);
                    pts(&mut words, &[run.x, run.baseline, run.size]);
                    words.push(',');
                    string(&mut words, &run.text);
                    words.push(']');
                }
                Item::Link {
                    x,
                    y,
                    width,
                    height,
                    target,
                } => {
                    links.push_str(if links.is_empty() { "[" } else { ",[" });
                    string(&mut links, target);
                    pts(&mut links, &[*x, *y, *width, *height]);
                    links.push(']');
                }
                _ => {}
            }
        }
        Some(format!(
            "{{\"words\":[{words}],\"links\":[{links}],\"fields\":[{fields}]}}"
        ))
    }

    /// The font file of a face, as the document embeds it. Faces are
    /// counted as the words of [`Viewer::text`] count them.
    pub fn face(&self, index: usize) -> Option<Vec<u8>> {
        let asset = self.layout.as_ref()?.faces().nth(index)?.to_string();
        let doc = pmd_parser::parse(&self.source).ok()?;
        doc.asset(&asset)?.bytes().ok()
    }

    /// The pages as a PDF file. A layout section that is not the layout of
    /// the document gives none: the file would show what the document does
    /// not say.
    pub fn pdf(&self) -> Result<Vec<u8>, String> {
        let layout = self.layout.as_ref().ok_or("no document is open")?;
        if self.stale {
            return Err("the layout section is not the layout of this document".to_string());
        }
        let doc = pmd_parser::parse(&self.source).map_err(|e| e.to_string())?;
        layout.pdf(&doc).map_err(|e| e.to_string())
    }

    /// The structure of the document as JSON.
    pub fn json(&self) -> Result<String, String> {
        let doc = pmd_parser::parse(&self.source).map_err(|e| e.to_string())?;
        Ok(pmd_parser::to_json(&doc))
    }

    /// The layout of the document: not what a stale layout section says.
    fn own(&self) -> Option<&Layout> {
        match self.stale {
            true => self.fresh.as_ref(),
            false => self.layout.as_ref(),
        }
    }

    /// The file with the layout of its document in its layout section.
    pub fn recorded(&self) -> Result<String, String> {
        let layout = self.own().ok_or("there is no layout to record")?;
        let record = layout.record();
        pmd_parser::with_layout(&self.source, Some(&record)).map_err(|e| e.to_string())
    }

    /// The layout section that the layout of the document gives.
    pub fn record(&self) -> Option<String> {
        Some(self.own()?.record())
    }

    /// The file with `value` as what its form section gives the field
    /// `name`, and nothing else changed. An empty value leaves the field
    /// with no entry. The open file stays as it is. A layout section is
    /// recorded again.
    pub fn fill(&self, name: &str, value: &str) -> Result<String, String> {
        let filled = pmd_parser::with_field(&self.source, name, Some(value));
        again(filled.map_err(|e| e.to_string())?)
    }

    /// The file with every cell that a formula is about holding what the
    /// formula gives. The open file stays as it is. A layout section is
    /// recorded again.
    pub fn recalculate(&self) -> Result<String, String> {
        again(pmd_parser::recalculated(&self.source).map_err(|e| e.to_string())?)
    }
}

/// A text that was changed, with its layout recorded again if it has one
/// recorded: section 10.3 of `LAYOUT.md`. A text that is not valid is given
/// back as it is, for [`Viewer::open`] to say why.
fn again(text: String) -> Result<String, String> {
    let record = pmd_parser::parse(&text)
        .ok()
        .filter(|doc| doc.layout.is_some() && pmd_parser::check(doc).is_empty())
        .map(|doc| pmd_layout::layout(&doc).map(|layout| layout.record()))
        .transpose()
        .map_err(|e| e.to_string())?;
    match record {
        Some(record) => pmd_parser::with_layout(&text, Some(&record)).map_err(|e| e.to_string()),
        None => Ok(text),
    }
}

/// Writes what [`Viewer::open`] says of the pages, each entry before a comma.
fn describe(out: &mut String, layout: &Layout, doc: &Document<'_>) {
    let _ = write!(out, "\"pages\":{},\"width\":", layout.pages.len());
    pt(out, layout.page.width);
    out.push_str(",\"height\":");
    pt(out, layout.page.height);
    out.push_str(",\"labels\":[");
    for (index, label) in layout.labels.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        string(out, label);
    }
    let _ = write!(out, "],\"faces\":{},", layout.faces().count());

    // The place of each id is where it is first, and the place of each
    // heading where the heading starts.
    let headings = doc.heading_list();
    let mut places = vec![None; headings.len()];
    let mut anchors = String::new();
    let mut seen = std::collections::BTreeSet::new();
    for (page, items) in layout.pages.iter().enumerate() {
        for item in items {
            match item {
                Item::Anchor { y, id, .. } if seen.insert(id.as_str()) => {
                    anchors.push_str(if anchors.is_empty() { "" } else { "," });
                    string(&mut anchors, id);
                    let _ = write!(anchors, ":[{page}");
                    pts(&mut anchors, &[*y]);
                    anchors.push(']');
                }
                Item::Heading { y, heading, .. } => {
                    if let Some(place) = places.get_mut(*heading).filter(|place| place.is_none()) {
                        *place = Some((page, *y));
                    }
                }
                _ => {}
            }
        }
    }
    let _ = write!(out, "\"anchors\":{{{anchors}}},\"outline\":[");
    let placed = headings.iter().zip(places).filter_map(|(heading, place)| {
        let (page, y) = place?;
        Some((heading, page, y))
    });
    for (index, (heading, page, y)) in placed.enumerate() {
        if index > 0 {
            out.push(',');
        }
        let _ = write!(out, "[{},", heading.level);
        string(out, &pmd_parser::text_of(heading.content));
        let _ = write!(out, ",{page}");
        pts(out, &[y]);
        out.push(']');
    }
    out.push_str("],");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(name: &str) -> String {
        let path = format!(
            "{}/../../spec/samples/{name}.pmd",
            env!("CARGO_MANIFEST_DIR")
        );
        std::fs::read_to_string(path).unwrap()
    }

    #[test]
    fn numbers_and_text_are_written_as_json_reads_them() {
        let mut out = String::new();
        pts(&mut out, &[70866, 11000, -500, 0, 1050]);
        assert_eq!(out, ",70.866,11,-0.5,0,1.05");
        let mut out = String::new();
        string(&mut out, "a \"b\" \\ c\n\u{1}é");
        assert_eq!(out, r#""a \"b\" \\ c\n\u0001é""#);
    }

    #[test]
    fn a_file_is_opened_and_its_pages_are_given() {
        let mut viewer = Viewer::default();
        let info = viewer.open(sample("report"));
        for part in [
            "{\"title\":\"Q3 2026 revenue report\",\"lang\":\"en\",\"recorded\":false,",
            "\"pages\":2,\"width\":595.276,\"height\":841.89,\"labels\":[\"1\",\"2\"],\"faces\":4,",
            // Every id has its page and how far down the page it is.
            "\"anchors\":{",
            "\"appendix\":[1,",
            // The headings are in the order of the body.
            "\"outline\":[[1,\"Q3 2026 revenue report\",0,",
            "[2,\"Results\",0,",
            "\"valid\":true,\"problems\":[]}",
        ] {
            assert!(info.contains(part), "{part}\n{info}");
        }
        let page = viewer.page(0).unwrap();
        assert!(page.starts_with("<svg ") && page.ends_with("</svg>\n"));
        assert_eq!((viewer.page(1).is_some(), viewer.page(2)), (true, None));

        // A word has its face, its left end, its baseline, its size and
        // its text, and a link its target and its box.
        let text = viewer.text(0).unwrap();
        assert!(
            text.starts_with("{\"words\":[[2,70.866,90.626,20,\"Q3\"],["),
            "{text}"
        );
        assert!(text.contains(",\"Revenue\"],["), "{text}");
        assert!(text.contains("\"links\":[[\"#appendix\","), "{text}");
        assert_eq!(viewer.text(2), None);

        // The fonts are the files that the document embeds.
        let font = viewer.face(0).unwrap();
        assert_eq!(font[..4], [0, 1, 0, 0]);
        assert_eq!((viewer.face(3).is_some(), viewer.face(4)), (true, None));
        assert!(viewer.pdf().unwrap().starts_with(b"%PDF-1.7\n"));
        assert!(viewer.json().unwrap().starts_with('{'));
    }

    #[test]
    fn a_form_says_where_its_fields_are_and_is_filled_in() {
        let mut viewer = Viewer::default();
        viewer.open(sample("form"));
        let text = viewer.text(0).unwrap();
        let fields = &text[text.find("\"fields\":").unwrap()..];
        // A field has its name, its kind, the value it stands for, the
        // value it holds, its box, and the face and size of its text.
        assert!(
            fields.starts_with("\"fields\":[[\"full-name\",\"field\",null,\"Ada Lovelace\","),
            "{fields}"
        );
        assert!(
            fields.contains("[\"organisation\",\"field\",null,null,"),
            "{fields}"
        );
        assert!(
            fields.contains("[\"day-2\",\"check\",null,\"no\","),
            "{fields}"
        );
        assert!(
            fields.contains("[\"lunch\",\"choice\",\"none\",\"vegetarian\","),
            "{fields}"
        );

        let filled = viewer.fill("organisation", "Analytical Engines").unwrap();
        assert!(
            filled.contains("\nlunch: vegetarian\norganisation: Analytical Engines\n%PMD:end\n")
        );
        let info = viewer.open(filled);
        assert!(info.contains("\"valid\":true,"), "{info}");
        let text = viewer.text(0).unwrap();
        assert!(text.contains(",\"Analytical\"],["), "{text}");
    }

    #[test]
    fn a_table_is_worked_out_again_after_a_change() {
        let mut viewer = Viewer::default();
        let changed = sample("invoice").replace("|   20 |      61.90 |", "|   21 |      61.90 |");
        let info = viewer.open(changed);
        assert!(info.contains("\"code\":\"wrong-value\""), "{info}");
        let info = viewer.open(viewer.recalculate().unwrap());
        assert!(info.contains("\"valid\":true,"), "{info}");
        assert!(viewer.text(0).unwrap().contains(",\"8.203,16\"]"));
    }

    #[test]
    fn a_file_with_its_layout_recorded_is_painted_from_it() {
        let mut viewer = Viewer::default();
        viewer.open(sample("invoice"));
        let (page, recorded) = (viewer.page(0).unwrap(), viewer.recorded().unwrap());
        assert!(recorded.contains("\n%PMD:layout\n"));
        let info = viewer.open(recorded);
        assert!(info.contains("\"recorded\":true,"), "{info}");
        assert!(
            info.contains("\"stale\":false,\"valid\":true,\"problems\":[]}"),
            "{info}"
        );
        assert_eq!(viewer.page(0).unwrap(), page);
        assert!(viewer.pdf().is_ok());
    }

    #[test]
    fn a_layout_that_is_not_the_document_s_is_told_apart() {
        let mut viewer = Viewer::default();
        viewer.open(sample("form"));
        let (page, recorded) = (viewer.page(0).unwrap(), viewer.recorded().unwrap());

        // An answer is changed by hand, and the layout section is left.
        let changed =
            recorded.replace("\nfull-name: Ada Lovelace\n", "\nfull-name: Grace Hopper\n");
        assert_ne!(changed, recorded);
        let info = viewer.open(changed);
        assert!(info.contains("\"recorded\":true,"), "{info}");
        assert!(
            info.contains("\"stale\":true,\"valid\":true,\"problems\":[{\"line\":"),
            "{info}"
        );
        assert!(info.contains("\"code\":\"stale-layout\""), "{info}");
        // The pages are those of the section, and no PDF is made of them.
        assert_eq!(viewer.page(0).unwrap(), page);
        assert!(viewer.text(0).unwrap().contains(",\"Lovelace\"],["));
        assert!(viewer.pdf().unwrap_err().contains("not the layout"));
        assert!(viewer.json().unwrap().contains("Grace Hopper"));

        // Recorded again, the pages are those of the document.
        let info = viewer.open(viewer.recorded().unwrap());
        assert!(info.contains("\"stale\":false,\"valid\":true,"), "{info}");
        assert!(viewer.text(0).unwrap().contains(",\"Hopper\"],["));
        assert!(viewer.pdf().is_ok());
    }

    #[test]
    fn a_change_to_a_recorded_file_records_its_layout_again() {
        let mut viewer = Viewer::default();
        viewer.open(sample("form"));
        viewer.open(viewer.recorded().unwrap());
        let filled = viewer.fill("organisation", "Analytical Engines").unwrap();
        let info = viewer.open(filled);
        assert!(info.contains("\"recorded\":true,"), "{info}");
        assert!(info.contains("\"stale\":false,\"valid\":true,"), "{info}");
        assert!(viewer.text(0).unwrap().contains(",\"Analytical\"],["));
        // An answer that the fonts of the file cannot show is refused, and
        // not written into a file that then has no pages.
        let refused = viewer
            .fill("organisation", "\u{141}\u{f3}d\u{17a}")
            .unwrap_err();
        assert!(refused.contains("[missing-glyph]"), "{refused}");

        viewer.open(sample("invoice"));
        let recorded = viewer.recorded().unwrap();
        let changed = recorded.replace("|   20 |      61.90 |", "|   21 |      61.90 |");
        let info = viewer.open(changed);
        assert!(info.contains("\"code\":\"wrong-value\""), "{info}");
        let info = viewer.open(viewer.recalculate().unwrap());
        assert!(info.contains("\"stale\":false,\"valid\":true,"), "{info}");
        assert!(viewer.text(0).unwrap().contains(",\"8.203,16\"]"));
    }

    #[test]
    fn a_file_that_is_not_valid_says_why_and_has_no_pages() {
        let mut viewer = Viewer::default();
        let info = viewer.open("%PMD-0.1\n%PMD:body\nText.\n".to_string());
        assert!(
            info.contains("\"valid\":false,\"problems\":[{\"line\":"),
            "{info}"
        );
        assert!(info.contains("\"code\":\"missing-end\""), "{info}");
        assert_eq!((viewer.page(0), viewer.text(0)), (None, None));
        assert!(viewer.pdf().is_err());

        // A file that is valid but cannot be laid out, here for want of a
        // font, says so as well.
        let info = viewer.open(sample("minimal"));
        assert!(info.contains("\"title\":\"Hello\","), "{info}");
        assert!(info.contains("\"valid\":false,"), "{info}");
        assert!(info.contains("\"code\":\"no-font\""), "{info}");
    }
}
