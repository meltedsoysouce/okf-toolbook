//! Frontmatter splitting and best-effort parsing of one bundle file (SPEC §3, §4, §8, §9, §11).

use serde::Serialize;
use time::Date;
use time::macros::format_description;

use crate::issue::{ParseIssue, ParseIssueKind};
use crate::markdown::{MarkdownAnalysis, analyze_markdown};
use crate::model::{ConceptFrontmatter, RootIndexMeta};
use crate::path::{BundleRelPath, ConceptId};
use crate::yaml::{YamlLoad, YamlNode, load_yaml};

/// A file split into frontmatter and body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrontmatterSplit<'a> {
    /// The YAML text between the delimiters, when the file has frontmatter.
    pub frontmatter: Option<&'a str>,
    /// The whole frontmatter block, from the first byte of the file through the
    /// newline after the closing `---`, byte-for-byte (for lossless rewrites).
    pub raw_block: Option<&'a str>,
    /// Everything after the frontmatter block.
    pub body: &'a str,
    /// Byte offset of `body` in the file.
    pub body_offset: usize,
    /// 1-based line number of the first body line.
    pub body_start_line: usize,
    /// The file starts with `---` but no closing `---` line follows.
    pub unterminated: bool,
}

/// Split frontmatter per SPEC §4: line 1 is exactly `---`, the block ends at the next
/// line that is exactly `---`. Accepts `\n` and `\r\n`, and a leading UTF-8 BOM.
#[must_use]
pub fn split_frontmatter(raw: &str) -> FrontmatterSplit<'_> {
    let no_frontmatter = |unterminated| FrontmatterSplit {
        frontmatter: None,
        raw_block: None,
        body: raw,
        body_offset: 0,
        body_start_line: 1,
        unterminated,
    };
    let bom = if raw.starts_with('\u{feff}') { 3 } else { 0 };
    let rest = &raw[bom..];
    let yaml_start = bom
        + if rest.starts_with("---\n") {
            4
        } else if rest.starts_with("---\r\n") {
            5
        } else {
            return no_frontmatter(false);
        };

    let mut pos = yaml_start;
    let mut line_no = 2;
    while pos <= raw.len() {
        let line_end = raw[pos..].find('\n').map_or(raw.len(), |i| pos + i);
        let line = raw[pos..line_end]
            .strip_suffix('\r')
            .unwrap_or(&raw[pos..line_end]);
        if line == "---" {
            let block_end = (line_end + 1).min(raw.len());
            return FrontmatterSplit {
                frontmatter: Some(&raw[yaml_start..pos]),
                raw_block: Some(&raw[..block_end]),
                body: &raw[block_end..],
                body_offset: block_end,
                body_start_line: line_no + 1,
                unterminated: false,
            };
        }
        if line_end == raw.len() {
            break;
        }
        pos = line_end + 1;
        line_no += 1;
    }
    no_frontmatter(true)
}

/// A parsed concept.
#[derive(Debug, Clone, PartialEq)]
pub struct ConceptDoc {
    /// The concept ID.
    pub id: ConceptId,
    /// Typed frontmatter.
    pub frontmatter: ConceptFrontmatter,
    /// The full YAML tree, including extension keys (SPEC §4.1).
    pub yaml: YamlNode,
}

/// The bundle-root `index.md`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RootIndexDoc {
    /// Bundle metadata, when the file has a frontmatter mapping.
    pub meta: Option<RootIndexMeta>,
}

/// A level-2 heading of a `log.md`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LogDateHeading {
    /// Heading text.
    pub raw: String,
    /// The date, when the heading is a valid `YYYY-MM-DD`.
    #[serde(skip)]
    pub date: Option<Date>,
    /// 1-based file line.
    pub line: usize,
}

/// A `log.md` file.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LogDoc {
    /// Level-2 date headings in document order (empty for frontmatter-only parses).
    pub date_headings: Vec<LogDateHeading>,
}

/// Why a `.md` file is not a concept (SPEC §3.2 rule 2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum UnmanagedReason {
    /// No frontmatter block.
    NoFrontmatter,
    /// Frontmatter is not a YAML mapping, or has a syntax error.
    InvalidFrontmatter,
    /// Frontmatter mapping without a non-empty `type`.
    MissingType,
}

/// What a bundle `.md` file is.
#[derive(Debug, Clone, PartialEq)]
pub enum BundleEntry {
    /// The bundle-root `index.md`.
    RootIndex(RootIndexDoc),
    /// An `index.md` in a subdirectory.
    SubdirIndex,
    /// A `log.md`.
    Log(LogDoc),
    /// A concept.
    Concept(Box<ConceptDoc>),
    /// A `.md` file that is not a concept.
    UnmanagedMarkdown(UnmanagedReason),
}

impl BundleEntry {
    /// The concept, if this entry is one.
    #[must_use]
    pub fn as_concept(&self) -> Option<&ConceptDoc> {
        match self {
            Self::Concept(doc) => Some(doc),
            _ => None,
        }
    }
}

/// One parsed `.md` file.
#[derive(Debug, Clone, PartialEq)]
pub struct ParsedFile {
    /// Bundle-relative path.
    pub path: BundleRelPath,
    /// Classification and typed content.
    pub entry: BundleEntry,
    /// Problems found; parsing still produced `entry`.
    pub issues: Vec<ParseIssue>,
    /// Byte offset of the body in the file.
    pub raw_body_offset: usize,
    /// 1-based line of the first body line.
    pub body_start_line: usize,
    /// Body analysis; `None` for [`parse_frontmatter_only`].
    pub markdown: Option<MarkdownAnalysis>,
}

impl ParsedFile {
    /// The concept, if this file is one.
    #[must_use]
    pub fn concept(&self) -> Option<&ConceptDoc> {
        self.entry.as_concept()
    }
}

/// Fully parse a `.md` file: frontmatter, classification, and body analysis.
#[must_use]
pub fn parse_file(path: &BundleRelPath, raw: &str) -> ParsedFile {
    parse_impl(path, raw, true)
}

/// Parse frontmatter and classify, without the Markdown body pass (for search pre-filtering).
#[must_use]
pub fn parse_frontmatter_only(path: &BundleRelPath, raw: &str) -> ParsedFile {
    parse_impl(path, raw, false)
}

fn parse_impl(path: &BundleRelPath, raw: &str, analyze_body: bool) -> ParsedFile {
    let split = split_frontmatter(raw);
    let mut issues = Vec::new();
    if split.unterminated {
        issues.push(ParseIssue::new(
            ParseIssueKind::YamlSyntaxError,
            Some(1),
            "file starts with `---` but has no closing `---` line; it is read as having no frontmatter",
        ));
    }

    let (root, yaml_ok) = match split.frontmatter {
        None => (None, false),
        Some(yaml) => {
            let YamlLoad {
                root,
                issues: yaml_issues,
            } = load_yaml(yaml, 2);
            let syntax_error = yaml_issues
                .iter()
                .any(|issue| issue.kind == ParseIssueKind::YamlSyntaxError && root.is_none());
            issues.extend(yaml_issues);
            match root {
                Some(node) if node.as_mapping().is_none() && !node.is_absent() => {
                    issues.push(ParseIssue::new(
                        ParseIssueKind::YamlNotMapping,
                        Some(node.line),
                        format!(
                            "frontmatter must be a YAML mapping, found a {}",
                            node.shape_name()
                        ),
                    ));
                    (None, false)
                }
                // An empty block (`---\n---`) is an empty mapping.
                Some(node) if node.as_mapping().is_some() => (Some(node), true),
                _ => (None, !syntax_error),
            }
        }
    };

    let markdown = analyze_body
        .then(|| analyze_markdown(split.body, split.body_offset, split.body_start_line, path));

    let entry = if path.is_root_index() {
        BundleEntry::RootIndex(RootIndexDoc {
            meta: root
                .as_ref()
                .map(|node| RootIndexMeta::extract(node, &mut issues)),
        })
    } else if path.is_subdir_index() {
        if split.frontmatter.is_some() {
            issues.push(ParseIssue::new(
                ParseIssueKind::SubdirIndexHasFrontmatter,
                Some(1),
                "an `index.md` in a subdirectory has no frontmatter (SPEC §8)",
            ));
        }
        BundleEntry::SubdirIndex
    } else if path.is_log() {
        if split.frontmatter.is_some() {
            issues.push(ParseIssue::new(
                ParseIssueKind::LogHasFrontmatter,
                Some(1),
                "`log.md` has no frontmatter (SPEC §9)",
            ));
        }
        let date_headings = markdown.as_ref().map(log_headings).unwrap_or_default();
        for heading in date_headings.iter().filter(|h| h.date.is_none()) {
            issues.push(ParseIssue::new(
                ParseIssueKind::LogInvalidDateHeading,
                Some(heading.line),
                format!(
                    "log date heading {:?} is not YYYY-MM-DD (SPEC §9)",
                    heading.raw
                ),
            ));
        }
        BundleEntry::Log(LogDoc { date_headings })
    } else {
        classify_concept(
            path,
            split.frontmatter.is_some(),
            yaml_ok,
            root,
            &mut issues,
        )
    };

    ParsedFile {
        path: path.clone(),
        entry,
        issues,
        raw_body_offset: split.body_offset,
        body_start_line: split.body_start_line,
        markdown,
    }
}

fn classify_concept(
    path: &BundleRelPath,
    has_frontmatter: bool,
    yaml_ok: bool,
    root: Option<YamlNode>,
    issues: &mut Vec<ParseIssue>,
) -> BundleEntry {
    if !has_frontmatter {
        return BundleEntry::UnmanagedMarkdown(UnmanagedReason::NoFrontmatter);
    }
    if !yaml_ok {
        return BundleEntry::UnmanagedMarkdown(UnmanagedReason::InvalidFrontmatter);
    }
    let (Some(root), Some(id)) = (root, path.to_concept_id()) else {
        return BundleEntry::UnmanagedMarkdown(UnmanagedReason::MissingType);
    };
    match ConceptFrontmatter::extract(&root, issues) {
        Some(frontmatter) => BundleEntry::Concept(Box::new(ConceptDoc {
            id,
            frontmatter,
            yaml: root,
        })),
        None => BundleEntry::UnmanagedMarkdown(UnmanagedReason::MissingType),
    }
}

fn log_headings(markdown: &MarkdownAnalysis) -> Vec<LogDateHeading> {
    markdown
        .sections
        .iter()
        .filter(|section| section.level == 2)
        .map(|section| LogDateHeading {
            raw: section.title.clone(),
            date: parse_log_date(&section.title),
            line: section.start_line,
        })
        .collect()
}

/// Parse a strict `YYYY-MM-DD` log heading date.
#[must_use]
pub fn parse_log_date(text: &str) -> Option<Date> {
    if text.len() != 10 {
        return None;
    }
    Date::parse(text, format_description!("[year]-[month]-[day]")).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::LifecycleStatus;

    fn p(s: &str) -> BundleRelPath {
        BundleRelPath::new(s).unwrap()
    }

    #[test]
    fn splits_lf_and_crlf() {
        let lf = "---\ntype: A\n---\n# Body\n";
        let s = split_frontmatter(lf);
        assert_eq!(s.frontmatter, Some("type: A\n"));
        assert_eq!(s.raw_block, Some("---\ntype: A\n---\n"));
        assert_eq!(s.body, "# Body\n");
        assert_eq!(s.body_offset, 16);
        assert_eq!(s.body_start_line, 4);

        let crlf = "---\r\ntype: A\r\n---\r\n# Body\r\n";
        let s = split_frontmatter(crlf);
        assert_eq!(s.frontmatter, Some("type: A\r\n"));
        assert_eq!(s.body, "# Body\r\n");
        assert_eq!(s.body_start_line, 4);
    }

    #[test]
    fn split_edge_cases() {
        assert_eq!(split_frontmatter("# no fm\n").frontmatter, None);
        assert_eq!(split_frontmatter("--- \ntype: A\n---\n").frontmatter, None);
        let eof = split_frontmatter("---\ntype: A\n---");
        assert_eq!(eof.frontmatter, Some("type: A\n"));
        assert_eq!(eof.body, "");
        let empty = split_frontmatter("---\n---\nbody");
        assert_eq!(empty.frontmatter, Some(""));
        let open = split_frontmatter("---\ntype: A\n");
        assert!(open.unterminated && open.frontmatter.is_none());
        let bom = split_frontmatter("\u{feff}---\ntype: A\n---\n");
        assert_eq!(bom.frontmatter, Some("type: A\n"));
        assert!(bom.raw_block.unwrap().starts_with('\u{feff}'));
    }

    #[test]
    fn classifies_entries() {
        let concept = parse_file(&p("a/b.md"), "---\ntype: Metric\nstatus: draft\n---\n# X\n");
        let doc = concept.concept().unwrap();
        assert_eq!(doc.id.as_str(), "a/b");
        assert_eq!(doc.frontmatter.status, LifecycleStatus::Draft);
        assert!(concept.issues.is_empty(), "{:?}", concept.issues);

        assert_eq!(
            parse_file(&p("README.md"), "# Readme\n").entry,
            BundleEntry::UnmanagedMarkdown(UnmanagedReason::NoFrontmatter)
        );
        assert_eq!(
            parse_file(&p("x.md"), "---\ntitle: t\n---\n").entry,
            BundleEntry::UnmanagedMarkdown(UnmanagedReason::MissingType)
        );
        let list = parse_file(&p("x.md"), "---\n- a\n---\n");
        assert_eq!(
            list.entry,
            BundleEntry::UnmanagedMarkdown(UnmanagedReason::InvalidFrontmatter)
        );
        assert_eq!(list.issues[0].kind, ParseIssueKind::YamlNotMapping);
    }

    #[test]
    fn reserved_files_are_never_concepts() {
        let sub = parse_file(&p("a/index.md"), "---\ntype: Metric\n---\n# A\n");
        assert_eq!(sub.entry, BundleEntry::SubdirIndex);
        assert_eq!(
            sub.issues[0].kind,
            ParseIssueKind::SubdirIndexHasFrontmatter
        );

        let log = parse_file(
            &p("log.md"),
            "---\ntype: Log\n---\n# Log\n\n## 2026-05-22\n* x\n\n## May 15\n* y\n",
        );
        let BundleEntry::Log(doc) = &log.entry else {
            unreachable!()
        };
        assert_eq!(doc.date_headings.len(), 2);
        let kinds: Vec<_> = log.issues.iter().map(|i| (i.kind, i.line)).collect();
        assert!(kinds.contains(&(ParseIssueKind::LogHasFrontmatter, Some(1))));
        assert!(kinds.contains(&(ParseIssueKind::LogInvalidDateHeading, Some(9))));

        let root = parse_file(
            &p("index.md"),
            "---\nokf_version: \"0.3\"\ntitle: T\n---\n# M\n",
        );
        let BundleEntry::RootIndex(doc) = &root.entry else {
            unreachable!()
        };
        assert_eq!(
            doc.meta.as_ref().unwrap().okf_version.as_deref(),
            Some("0.3")
        );
    }

    #[test]
    fn duplicate_keys_still_yield_a_best_effort_concept() {
        let parsed = parse_file(&p("a.md"), "---\ntype: A\ntitle: one\ntitle: two\n---\n");
        assert_eq!(parsed.issues.len(), 1);
        assert_eq!(parsed.issues[0].kind, ParseIssueKind::DuplicateYamlKey);
        assert_eq!(parsed.issues[0].line, Some(4));
        let doc = parsed.concept().unwrap();
        assert_eq!(doc.frontmatter.title.as_deref(), Some("two"));
    }

    #[test]
    fn yaml_syntax_error_is_unmanaged_with_issue() {
        let parsed = parse_file(&p("a.md"), "---\ntype: [A\n---\n");
        assert_eq!(
            parsed.entry,
            BundleEntry::UnmanagedMarkdown(UnmanagedReason::InvalidFrontmatter)
        );
        assert_eq!(parsed.issues[0].kind, ParseIssueKind::YamlSyntaxError);
    }

    #[test]
    fn frontmatter_only_skips_body() {
        let parsed = parse_frontmatter_only(&p("a.md"), "---\ntype: A\n---\n[[x]]\n");
        assert!(parsed.markdown.is_none());
        assert!(parsed.concept().is_some());
        assert_eq!(parsed.body_start_line, 4);
    }

    #[test]
    fn body_lines_are_file_absolute() {
        let parsed = parse_file(&p("a.md"), "---\ntype: A\n---\n\nSee [[x]].\n");
        let md = parsed.markdown.unwrap();
        assert_eq!(md.wikilinks[0].line, 5);
        assert_eq!(md.wikilinks[0].byte_range.start, 21);
    }
}
