//! Markdown body analysis on the `pulldown-cmark` event stream (SPEC §4.2, §5.1, §6.1, §10.3).
//!
//! Everything is extracted from parser events, never from raw-text regexes, so
//! `` `[^id]` `` or `` `[[note]]` `` inside inline code or fenced blocks is never
//! reported. All byte ranges and line numbers are relative to the whole file.

use std::ops::Range;

use pulldown_cmark::{CodeBlockKind, Event, LinkType, Options, Parser, Tag, TagEnd};
use serde::Serialize;

use crate::path::{BundleRelPath, ResolvedRef};

/// Markdown dialect from SPEC §4.2: `CommonMark` + GFM tables + `[^label]` footnotes.
#[must_use]
pub fn okf_markdown_options() -> Options {
    Options::ENABLE_TABLES | Options::ENABLE_FOOTNOTES
}

/// What a Markdown body contains.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
pub struct MarkdownAnalysis {
    /// `[text](target)` and reference-style links, including autolinks.
    pub links: Vec<MarkdownLink>,
    /// `![alt](target)` images.
    pub images: Vec<MarkdownLink>,
    /// `[^label]` references.
    pub footnote_refs: Vec<FootnoteRef>,
    /// `[^label]: ...` definitions.
    pub footnote_defs: Vec<FootnoteDef>,
    /// ATX/setext heading sections in document order.
    pub sections: Vec<HeadingSection>,
    /// First fenced code block inside a section titled `Computation` (SPEC §10.3).
    pub inline_computation_block: Option<FencedCodeBlock>,
    /// Obsidian `[[wikilinks]]` found in plain text (not links in OKF, SPEC §6.1).
    pub wikilinks: Vec<WikilinkSpan>,
}

/// A Markdown link or image.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MarkdownLink {
    /// The visible text (alt text for images).
    pub text: String,
    /// The destination as written (email autolinks get a `mailto:` prefix).
    pub raw_target: String,
    /// The destination resolved per SPEC §6.
    pub resolved: ResolvedRef,
    /// File byte range of the whole link.
    pub byte_range: Range<usize>,
    /// 1-based file line.
    pub line: usize,
}

/// A footnote reference `[^label]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FootnoteRef {
    /// The label (a `sources[].id` by convention).
    pub label: String,
    /// File byte range.
    pub byte_range: Range<usize>,
    /// 1-based file line.
    pub line: usize,
}

/// A footnote definition `[^label]: ...`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FootnoteDef {
    /// The label.
    pub label: String,
    /// 1-based file line.
    pub line: usize,
}

/// A heading and the content it governs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HeadingSection {
    /// 1–6.
    pub level: u8,
    /// Heading text, trimmed.
    pub title: String,
    /// From the heading start to the next heading of the same or higher level (or EOF).
    pub byte_range: Range<usize>,
    /// 1-based file line of the heading.
    pub start_line: usize,
}

/// A fenced code block.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FencedCodeBlock {
    /// The info string (language), possibly empty.
    pub info: String,
    /// The code, without fences.
    pub code: String,
    /// File byte range including fences.
    pub byte_range: Range<usize>,
    /// 1-based file line of the opening fence.
    pub start_line: usize,
}

/// An Obsidian wikilink (`[[target#fragment|alias]]`, or `![[...]]` embed).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WikilinkSpan {
    /// The exact source text, including brackets and a leading `!` for embeds.
    pub raw: String,
    /// The note/file name or path part.
    pub target: String,
    /// Heading or block reference after `#`.
    pub fragment: Option<String>,
    /// Display text after `|`.
    pub alias: Option<String>,
    /// `![[...]]` embed.
    pub embed: bool,
    /// File byte range of `raw`.
    pub byte_range: Range<usize>,
    /// 1-based file line.
    pub line: usize,
}

struct LineIndex {
    starts: Vec<usize>,
    first_line: usize,
}

impl LineIndex {
    fn new(text: &str, first_line: usize) -> Self {
        let starts = std::iter::once(0)
            .chain(text.match_indices('\n').map(|(i, _)| i + 1))
            .collect();
        Self { starts, first_line }
    }

    fn line(&self, offset: usize) -> usize {
        self.first_line + self.starts.partition_point(|&start| start <= offset) - 1
    }
}

struct OpenLink {
    image: bool,
    raw_target: String,
    text: String,
    start: usize,
}

struct OpenHeading {
    level: u8,
    title: String,
    start: usize,
}

struct OpenCode {
    fenced: bool,
    info: String,
    code: String,
    start: usize,
}

/// Analyze `body`, which starts at file byte `body_offset` and file line `body_start_line`.
/// Link targets resolve relative to `from`.
#[must_use]
pub fn analyze_markdown(
    body: &str,
    body_offset: usize,
    body_start_line: usize,
    from: &BundleRelPath,
) -> MarkdownAnalysis {
    let mut collector = Collector {
        body,
        body_offset,
        from,
        line_index: LineIndex::new(body, body_start_line),
        out: MarkdownAnalysis::default(),
        open_links: Vec::new(),
        heading: None,
        code: None,
        fenced_blocks: Vec::new(),
        headings: Vec::new(),
        text_run: None,
    };
    for (event, range) in Parser::new_ext(body, okf_markdown_options()).into_offset_iter() {
        collector.on_event(event, range);
    }
    collector.finish()
}

struct Collector<'a> {
    body: &'a str,
    body_offset: usize,
    from: &'a BundleRelPath,
    line_index: LineIndex,
    out: MarkdownAnalysis,
    open_links: Vec<OpenLink>,
    heading: Option<OpenHeading>,
    code: Option<OpenCode>,
    fenced_blocks: Vec<FencedCodeBlock>,
    headings: Vec<(u8, String, usize)>,
    text_run: Option<Range<usize>>,
}

impl Collector<'_> {
    fn abs(&self, range: Range<usize>) -> Range<usize> {
        (range.start + self.body_offset)..(range.end + self.body_offset)
    }

    fn flush_text_run(&mut self) {
        if let Some(run) = self.text_run.take() {
            scan_wikilinks(
                self.body,
                run,
                self.body_offset,
                &self.line_index,
                &mut self.out.wikilinks,
            );
        }
    }

    fn on_event(&mut self, event: Event<'_>, range: Range<usize>) {
        let plain_text = matches!(event, Event::Text(_)) && self.code.is_none();
        if !plain_text {
            self.flush_text_run();
        }
        match event {
            Event::Start(Tag::Heading { level, .. }) => {
                self.heading = Some(OpenHeading {
                    level: level as u8,
                    title: String::new(),
                    start: range.start,
                });
            }
            Event::End(TagEnd::Heading(_)) => {
                if let Some(h) = self.heading.take() {
                    self.headings
                        .push((h.level, h.title.trim().to_owned(), h.start));
                }
            }
            Event::Start(Tag::CodeBlock(kind)) => {
                let (fenced, info) = match kind {
                    CodeBlockKind::Fenced(info) => (true, info.trim().to_owned()),
                    CodeBlockKind::Indented => (false, String::new()),
                };
                self.code = Some(OpenCode {
                    fenced,
                    info,
                    code: String::new(),
                    start: range.start,
                });
            }
            Event::End(TagEnd::CodeBlock) => {
                if let Some(block) = self.code.take().filter(|block| block.fenced) {
                    self.fenced_blocks.push(FencedCodeBlock {
                        byte_range: self.abs(block.start..range.end),
                        start_line: self.line_index.line(block.start),
                        info: block.info,
                        code: block.code,
                    });
                }
            }
            Event::Start(Tag::Link {
                link_type,
                dest_url,
                ..
            }) => self.open_links.push(OpenLink {
                image: false,
                raw_target: if link_type == LinkType::Email {
                    format!("mailto:{dest_url}")
                } else {
                    dest_url.into_string()
                },
                text: String::new(),
                start: range.start,
            }),
            Event::Start(Tag::Image { dest_url, .. }) => self.open_links.push(OpenLink {
                image: true,
                raw_target: dest_url.into_string(),
                text: String::new(),
                start: range.start,
            }),
            Event::End(TagEnd::Link | TagEnd::Image) => self.close_link(range.end),
            Event::FootnoteReference(label) => self.out.footnote_refs.push(FootnoteRef {
                label: label.into_string(),
                byte_range: self.abs(range.clone()),
                line: self.line_index.line(range.start),
            }),
            Event::Start(Tag::FootnoteDefinition(label)) => {
                self.out.footnote_defs.push(FootnoteDef {
                    label: label.into_string(),
                    line: self.line_index.line(range.start),
                });
            }
            Event::Text(text) => {
                if let Some(block) = self.code.as_mut() {
                    block.code.push_str(&text);
                } else {
                    self.push_inline_text(&text);
                    self.text_run = match self.text_run.take() {
                        Some(run) if run.end == range.start => Some(run.start..range.end),
                        Some(run) => {
                            self.text_run = Some(run);
                            self.flush_text_run();
                            Some(range)
                        }
                        None => Some(range),
                    };
                }
            }
            Event::Code(text) => self.push_inline_text(&text),
            _ => {}
        }
    }

    fn push_inline_text(&mut self, text: &str) {
        if let Some(h) = self.heading.as_mut() {
            h.title.push_str(text);
        }
        if let Some(link) = self.open_links.last_mut() {
            link.text.push_str(text);
        }
    }

    fn close_link(&mut self, end: usize) {
        let Some(link) = self.open_links.pop() else {
            return;
        };
        let record = MarkdownLink {
            resolved: ResolvedRef::resolve(self.from, &link.raw_target),
            byte_range: self.abs(link.start..end),
            line: self.line_index.line(link.start),
            text: link.text,
            raw_target: link.raw_target,
        };
        if link.image {
            self.out.images.push(record);
        } else {
            self.out.links.push(record);
        }
    }

    fn finish(mut self) -> MarkdownAnalysis {
        self.flush_text_run();
        let mut out = self.out;
        out.sections = build_sections(
            &self.headings,
            self.body.len(),
            self.body_offset,
            &self.line_index,
        );
        // SPEC §10.3: the heading is ATX (`#`-prefixed) at any level; Setext does not count.
        let body = self.body;
        let body_offset = self.body_offset;
        let is_atx = |s: &HeadingSection| {
            body[s.byte_range.start - body_offset..]
                .trim_start_matches([' ', '\t'])
                .starts_with('#')
        };
        out.inline_computation_block = self.fenced_blocks.into_iter().find(|block| {
            out.sections.iter().any(|s| {
                s.title == "Computation"
                    && is_atx(s)
                    && s.byte_range.contains(&block.byte_range.start)
            })
        });
        out
    }
}

fn build_sections(
    headings: &[(u8, String, usize)],
    body_len: usize,
    body_offset: usize,
    line_index: &LineIndex,
) -> Vec<HeadingSection> {
    headings
        .iter()
        .enumerate()
        .map(|(i, (level, title, start))| {
            let end = headings[i + 1..]
                .iter()
                .find(|(next_level, _, _)| next_level <= level)
                .map_or(body_len, |(_, _, next_start)| *next_start);
            HeadingSection {
                level: *level,
                title: title.clone(),
                byte_range: (start + body_offset)..(end + body_offset),
                start_line: line_index.line(*start),
            }
        })
        .collect()
}

/// Find `[[...]]` spans inside one run of contiguous plain-text events.
fn scan_wikilinks(
    body: &str,
    run: Range<usize>,
    body_offset: usize,
    line_index: &LineIndex,
    out: &mut Vec<WikilinkSpan>,
) {
    let text = &body[run.clone()];
    let mut pos = 0;
    while let Some(found) = text[pos..].find("[[") {
        let open = pos + found;
        let inner_start = open + 2;
        let Some(close_rel) = text[inner_start..].find("]]") else {
            break;
        };
        let close = inner_start + close_rel;
        let inner = &text[inner_start..close];
        if inner.trim().is_empty() || inner.contains(['\n', '[']) {
            pos = open + 1;
            continue;
        }
        let embed = text[..open].ends_with('!');
        let start = if embed { open - 1 } else { open };
        let end = close + 2;

        let (target_part, alias) = match inner.split_once('|') {
            // `\|` escapes the pipe inside a table cell.
            Some((left, right)) => (left.strip_suffix('\\').unwrap_or(left), Some(right.trim())),
            None => (inner, None),
        };
        let (target, fragment) = match target_part.split_once('#') {
            Some((target, fragment)) => (target, Some(fragment.trim().to_owned())),
            None => (target_part, None),
        };
        out.push(WikilinkSpan {
            raw: text[start..end].to_owned(),
            target: target.trim().to_owned(),
            fragment,
            alias: alias.filter(|a| !a.is_empty()).map(str::to_owned),
            embed,
            byte_range: (run.start + start + body_offset)..(run.start + end + body_offset),
            line: line_index.line(run.start + start),
        });
        pos = end;
    }
}

/// Backslash-escape `[`, `]`, and `\\` so text is safe inside `[...]` link text.
#[must_use]
pub fn escape_link_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if matches!(c, '[' | ']' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn analyze(body: &str) -> MarkdownAnalysis {
        analyze_markdown(body, 0, 1, &BundleRelPath::new("dir/note.md").unwrap())
    }

    #[test]
    fn extracts_links_with_lines() {
        let md = "# A\n\nSee [x](../b.md#k) and <https://e.com> and ![i](img.png).\n";
        let a = analyze(md);
        assert_eq!(a.links.len(), 2);
        assert_eq!(a.links[0].text, "x");
        assert_eq!(a.links[0].line, 3);
        assert_eq!(
            a.links[0].resolved,
            ResolvedRef::InBundle {
                target: BundleRelPath::new("b.md").unwrap(),
                fragment: Some("k".into())
            }
        );
        assert!(matches!(a.links[1].resolved, ResolvedRef::ExternalUri(_)));
        assert_eq!(a.images[0].raw_target, "img.png");
        assert_eq!(&md[a.links[0].byte_range.clone()], "[x](../b.md#k)");
    }

    #[test]
    fn footnotes_ignore_code() {
        let md =
            "Claim.[^src]\n\nInline `[^code]` here.\n\n```\n[^fenced]\n```\n\n[^src]: Source\n";
        let a = analyze(md);
        let refs: Vec<_> = a.footnote_refs.iter().map(|r| r.label.as_str()).collect();
        assert_eq!(refs, vec!["src"]);
        assert_eq!(a.footnote_defs.len(), 1);
        assert_eq!(a.footnote_defs[0].line, 9);
    }

    #[test]
    fn wikilinks_only_in_text() {
        let md = "Go to [[Target Note#Head|alias]] and ![[pic.png]].\n\n`[[code]]`\n\n```\n[[fenced]]\n```\n\n- [[a/b]]\n";
        let a = analyze(md);
        let found: Vec<_> = a.wikilinks.iter().map(|w| w.target.as_str()).collect();
        assert_eq!(found, vec!["Target Note", "pic.png", "a/b"]);
        let first = &a.wikilinks[0];
        assert_eq!(first.fragment.as_deref(), Some("Head"));
        assert_eq!(first.alias.as_deref(), Some("alias"));
        assert_eq!(&md[first.byte_range.clone()], "[[Target Note#Head|alias]]");
        assert!(a.wikilinks[1].embed);
        assert_eq!(&md[a.wikilinks[1].byte_range.clone()], "![[pic.png]]");
        assert_eq!(a.wikilinks[2].line, 9);
    }

    #[test]
    fn sections_and_computation_block() {
        let md = "# Intro\n\n```sql\nSELECT 0\n```\n\n# Computation\n\n## Notes\n\n```sql\nSELECT 1\n```\n\n# After\n";
        let a = analyze(md);
        let titles: Vec<_> = a
            .sections
            .iter()
            .map(|s| (s.level, s.title.as_str()))
            .collect();
        assert_eq!(
            titles,
            vec![(1, "Intro"), (1, "Computation"), (2, "Notes"), (1, "After")]
        );
        let computation = &a.sections[1];
        assert!(md[computation.byte_range.clone()].starts_with("# Computation"));
        assert!(md[computation.byte_range.clone()].ends_with("```\n\n"));
        let block = a.inline_computation_block.unwrap();
        assert_eq!(block.code, "SELECT 1\n");
        assert_eq!(block.info, "sql");
        assert_eq!(block.start_line, 11);
    }

    #[test]
    fn setext_computation_heading_is_not_an_inline_computation() {
        let setext = analyze("Computation\n===========\n\n```sql\nSELECT 1\n```\n");
        assert_eq!(setext.sections[0].title, "Computation");
        assert_eq!(setext.inline_computation_block, None);

        let atx = analyze("  ### Computation\n\n```sql\nSELECT 1\n```\n");
        assert_eq!(
            atx.inline_computation_block.map(|b| b.code).as_deref(),
            Some("SELECT 1\n")
        );
    }

    #[test]
    fn offsets_are_file_absolute() {
        let a = analyze_markdown("[[x]]\n", 100, 7, &BundleRelPath::new("a.md").unwrap());
        assert_eq!(a.wikilinks[0].byte_range, 100..105);
        assert_eq!(a.wikilinks[0].line, 7);
    }
}
