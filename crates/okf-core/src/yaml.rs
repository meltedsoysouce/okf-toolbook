//! A small line-annotated YAML 1.2 tree built from the `saphyr` event stream.
//!
//! `saphyr`'s own loader stops at the first duplicate key. Building the tree from
//! events lets us record every duplicate key and custom tag with its line (SPEC §4)
//! and still return a best-effort tree: for a duplicate key, the last value wins.
//! Scalars keep their source text, so a field such as `okf_version: 0.3` can be
//! read back as the string `"0.3"` without float round-tripping.

use std::borrow::Cow;
use std::collections::HashMap;

use saphyr::Scalar;
use saphyr_parser::{Event, Parser, ScalarStyle, Span, SpannedEventReceiver, Tag};

use crate::issue::{ParseIssue, ParseIssueKind};

/// A YAML node and the 1-based file line where it starts.
#[derive(Debug, Clone, PartialEq)]
pub struct YamlNode {
    /// The node content.
    pub value: YamlValue,
    /// 1-based line in the containing file.
    pub line: usize,
}

/// YAML node content under the core schema.
#[derive(Debug, Clone, PartialEq)]
pub enum YamlValue {
    /// A scalar with its source text and resolved core-schema kind.
    Scalar(YamlScalar),
    /// A sequence.
    Sequence(Vec<YamlNode>),
    /// A mapping in document order. Duplicate keys stay in the list; lookups use the last.
    Mapping(Vec<YamlEntry>),
}

/// A scalar as written, plus its core-schema resolution.
#[derive(Debug, Clone, PartialEq)]
pub struct YamlScalar {
    /// The scalar text after YAML unescaping/folding.
    pub text: String,
    /// The core-schema type it resolves to.
    pub kind: ScalarKind,
}

/// Core-schema resolution of a scalar (YAML 1.2 §10.3).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ScalarKind {
    /// `null`, `~`, or an empty plain scalar.
    Null,
    /// `true` / `false`.
    Bool(bool),
    /// An integer.
    Int(i64),
    /// A floating-point number.
    Float(f64),
    /// Any other value, including every quoted scalar.
    Str,
}

/// One `key: value` pair of a mapping.
#[derive(Debug, Clone, PartialEq)]
pub struct YamlEntry {
    /// The key text. Non-scalar keys are dropped with an issue.
    pub key: String,
    /// 1-based file line of the key.
    pub key_line: usize,
    /// The value.
    pub value: YamlNode,
}

impl YamlNode {
    /// Look up a mapping key. For duplicate keys, the last value wins.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&YamlNode> {
        self.as_mapping()?
            .iter()
            .rev()
            .find(|entry| entry.key == key)
            .map(|entry| &entry.value)
    }

    /// Look up a key and treat null / empty string / empty list as absent (SPEC §11.2 rule 1).
    #[must_use]
    pub fn get_present(&self, key: &str) -> Option<&YamlNode> {
        self.get(key).filter(|node| !node.is_absent())
    }

    /// The mapping entries, if this is a mapping.
    #[must_use]
    pub fn as_mapping(&self) -> Option<&[YamlEntry]> {
        match &self.value {
            YamlValue::Mapping(entries) => Some(entries),
            _ => None,
        }
    }

    /// The sequence items, if this is a sequence.
    #[must_use]
    pub fn as_sequence(&self) -> Option<&[YamlNode]> {
        match &self.value {
            YamlValue::Sequence(items) => Some(items),
            _ => None,
        }
    }

    /// The scalar, if this is a scalar.
    #[must_use]
    pub fn as_scalar(&self) -> Option<&YamlScalar> {
        match &self.value {
            YamlValue::Scalar(scalar) => Some(scalar),
            _ => None,
        }
    }

    /// A non-null scalar's source text, trimmed; `None` when absent or not a scalar.
    #[must_use]
    pub fn as_text(&self) -> Option<&str> {
        match self.as_scalar()? {
            YamlScalar {
                kind: ScalarKind::Null,
                ..
            } => None,
            scalar => Some(scalar.text.trim()).filter(|text| !text.is_empty()),
        }
    }

    /// Null, empty (or whitespace-only) string, or empty sequence (SPEC §11.2 rule 1).
    #[must_use]
    pub fn is_absent(&self) -> bool {
        match &self.value {
            YamlValue::Scalar(scalar) => {
                scalar.kind == ScalarKind::Null || scalar.text.trim().is_empty()
            }
            YamlValue::Sequence(items) => items.is_empty(),
            YamlValue::Mapping(_) => false,
        }
    }

    /// A short description of the node shape for diagnostics.
    #[must_use]
    pub fn shape_name(&self) -> &'static str {
        match &self.value {
            YamlValue::Scalar(_) => "scalar",
            YamlValue::Sequence(_) => "sequence",
            YamlValue::Mapping(_) => "mapping",
        }
    }

    fn node_count(&self) -> usize {
        1 + match &self.value {
            YamlValue::Scalar(_) => 0,
            YamlValue::Sequence(items) => items.iter().map(Self::node_count).sum(),
            YamlValue::Mapping(entries) => entries.iter().map(|e| e.value.node_count()).sum(),
        }
    }
}

/// The result of loading a frontmatter YAML block.
#[derive(Debug, Clone, PartialEq)]
pub struct YamlLoad {
    /// The first document's root node; `None` for an empty document or a syntax error.
    pub root: Option<YamlNode>,
    /// Problems found while loading.
    pub issues: Vec<ParseIssue>,
}

/// Limit on nodes produced by alias expansion ("billion laughs" protection).
const ALIAS_NODE_BUDGET: usize = 10_000;

/// Load `src` (the text between the `---` delimiters) whose first line is file line `first_line`.
#[must_use]
pub fn load_yaml(src: &str, first_line: usize) -> YamlLoad {
    let mut builder = Builder {
        first_line,
        stack: Vec::new(),
        anchors: HashMap::new(),
        root: None,
        issues: Vec::new(),
        alias_budget: ALIAS_NODE_BUDGET,
        documents: 0,
    };
    let mut parser = Parser::new_from_str(src);
    if let Err(err) = parser.load(&mut builder, false) {
        let line = builder.file_line(err.marker().line());
        builder.issues.push(ParseIssue::new(
            ParseIssueKind::YamlSyntaxError,
            Some(line),
            format!("YAML syntax error: {}", err.info()),
        ));
        return YamlLoad {
            root: None,
            issues: builder.issues,
        };
    }
    YamlLoad {
        root: builder.root,
        issues: builder.issues,
    }
}

enum PendingKey {
    Key { text: String, line: usize },
    Skip,
}

enum Frame {
    Sequence {
        line: usize,
        anchor: usize,
        items: Vec<YamlNode>,
    },
    Mapping {
        line: usize,
        anchor: usize,
        entries: Vec<YamlEntry>,
        pending: Option<PendingKey>,
    },
}

struct Builder {
    first_line: usize,
    stack: Vec<Frame>,
    anchors: HashMap<usize, YamlNode>,
    root: Option<YamlNode>,
    issues: Vec<ParseIssue>,
    alias_budget: usize,
    documents: usize,
}

impl Builder {
    fn file_line(&self, yaml_line: usize) -> usize {
        self.first_line + yaml_line.saturating_sub(1)
    }

    fn check_tag(&mut self, tag: Option<&Cow<'_, Tag>>, line: usize) {
        if let Some(tag) = tag
            && !tag.is_yaml_core_schema()
        {
            self.issues.push(ParseIssue::new(
                ParseIssueKind::CustomYamlTag,
                Some(line),
                format!("custom YAML tag `{tag}` (SPEC §4: producers SHOULD NOT use custom tags)"),
            ));
        }
    }

    fn finish_node(&mut self, node: YamlNode, anchor: usize) {
        if anchor > 0 {
            self.anchors.insert(anchor, node.clone());
        }
        self.attach(node);
    }

    fn attach(&mut self, node: YamlNode) {
        match self.stack.last_mut() {
            None => {
                if self.root.is_none() {
                    self.root = Some(node);
                }
            }
            Some(Frame::Sequence { items, .. }) => items.push(node),
            Some(Frame::Mapping {
                entries, pending, ..
            }) => match pending.take() {
                None => {
                    if let Some(scalar) = node.as_scalar() {
                        *pending = Some(PendingKey::Key {
                            text: scalar.text.clone(),
                            line: node.line,
                        });
                    } else {
                        *pending = Some(PendingKey::Skip);
                        self.issues.push(ParseIssue::new(
                            ParseIssueKind::UnexpectedFieldShape,
                            Some(node.line),
                            "non-scalar mapping key is ignored",
                        ));
                    }
                }
                Some(PendingKey::Key { text, line }) => {
                    if entries.iter().any(|entry| entry.key == text) {
                        self.issues.push(ParseIssue::for_field(
                            ParseIssueKind::DuplicateYamlKey,
                            Some(line),
                            text.clone(),
                            format!("duplicate key `{text}` in mapping; the last value is used"),
                        ));
                    }
                    entries.push(YamlEntry {
                        key: text,
                        key_line: line,
                        value: node,
                    });
                }
                Some(PendingKey::Skip) => {}
            },
        }
    }

    fn resolve_alias(&mut self, id: usize, line: usize) -> YamlNode {
        let null = YamlNode {
            value: YamlValue::Scalar(YamlScalar {
                text: String::new(),
                kind: ScalarKind::Null,
            }),
            line,
        };
        let Some(target) = self.anchors.get(&id) else {
            return null;
        };
        let count = target.node_count();
        if count > self.alias_budget {
            self.issues.push(ParseIssue::new(
                ParseIssueKind::YamlSyntaxError,
                Some(line),
                "alias expansion exceeds the node budget",
            ));
            return null;
        }
        self.alias_budget -= count;
        target.clone()
    }
}

fn scalar_kind(text: &str, style: ScalarStyle, tag: Option<&Cow<'_, Tag>>) -> ScalarKind {
    match Scalar::parse_from_cow_and_metadata(Cow::Borrowed(text), style, tag) {
        Some(Scalar::Null) => ScalarKind::Null,
        Some(Scalar::Boolean(b)) => ScalarKind::Bool(b),
        Some(Scalar::Integer(i)) => ScalarKind::Int(i),
        Some(Scalar::FloatingPoint(f)) => ScalarKind::Float(f.into_inner()),
        Some(Scalar::String(_)) | None => ScalarKind::Str,
    }
}

impl<'input> SpannedEventReceiver<'input> for Builder {
    fn on_event(&mut self, event: Event<'input>, span: Span) {
        let line = self.file_line(span.start.line());
        if self.documents > 1 {
            return;
        }
        match event {
            Event::DocumentStart(_) => {
                self.documents += 1;
                if self.documents > 1 {
                    self.issues.push(ParseIssue::new(
                        ParseIssueKind::YamlSyntaxError,
                        Some(line),
                        "frontmatter contains more than one YAML document; extra documents are ignored",
                    ));
                }
            }
            Event::Scalar(text, style, anchor, tag) => {
                self.check_tag(tag.as_ref(), line);
                let kind = scalar_kind(&text, style, tag.as_ref());
                let node = YamlNode {
                    value: YamlValue::Scalar(YamlScalar {
                        text: text.into_owned(),
                        kind,
                    }),
                    line,
                };
                self.finish_node(node, anchor);
            }
            Event::SequenceStart(anchor, tag) => {
                self.check_tag(tag.as_ref(), line);
                self.stack.push(Frame::Sequence {
                    line,
                    anchor,
                    items: Vec::new(),
                });
            }
            Event::MappingStart(anchor, tag) => {
                self.check_tag(tag.as_ref(), line);
                self.stack.push(Frame::Mapping {
                    line,
                    anchor,
                    entries: Vec::new(),
                    pending: None,
                });
            }
            Event::SequenceEnd | Event::MappingEnd => match self.stack.pop() {
                Some(Frame::Sequence {
                    line,
                    anchor,
                    items,
                }) => {
                    let node = YamlNode {
                        value: YamlValue::Sequence(items),
                        line,
                    };
                    self.finish_node(node, anchor);
                }
                Some(Frame::Mapping {
                    line,
                    anchor,
                    entries,
                    ..
                }) => {
                    let node = YamlNode {
                        value: YamlValue::Mapping(entries),
                        line,
                    };
                    self.finish_node(node, anchor);
                }
                None => {}
            },
            Event::Alias(id) => {
                let node = self.resolve_alias(id, line);
                self.attach(node);
            }
            Event::Nothing | Event::StreamStart | Event::StreamEnd | Event::DocumentEnd => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_scalar_text_and_kinds() {
        let load = load_yaml(
            "okf_version: 0.3\nquoted: \"0.3\"\nflag: true\nn: 5\nnothing:\n",
            2,
        );
        assert!(load.issues.is_empty(), "{:?}", load.issues);
        let root = load.root.unwrap();
        let version = root.get("okf_version").unwrap();
        assert_eq!(version.as_text(), Some("0.3"));
        assert!(matches!(
            version.as_scalar().unwrap().kind,
            ScalarKind::Float(_)
        ));
        assert_eq!(
            root.get("quoted").unwrap().as_scalar().unwrap().kind,
            ScalarKind::Str
        );
        assert_eq!(
            root.get("flag").unwrap().as_scalar().unwrap().kind,
            ScalarKind::Bool(true)
        );
        assert!(root.get("nothing").unwrap().is_absent());
        assert_eq!(root.get("n").unwrap().line, 5);
    }

    #[test]
    fn reports_every_duplicate_key_with_lines_and_keeps_last() {
        let load = load_yaml("type: A\ntitle: x\ntype: B\nnested:\n  k: 1\n  k: 2\n", 2);
        let dups: Vec<_> = load
            .issues
            .iter()
            .filter(|i| i.kind == ParseIssueKind::DuplicateYamlKey)
            .map(|i| (i.field.clone().unwrap(), i.line.unwrap()))
            .collect();
        assert_eq!(dups, vec![("type".to_owned(), 4), ("k".to_owned(), 7)]);
        let root = load.root.unwrap();
        assert_eq!(root.get("type").unwrap().as_text(), Some("B"));
    }

    #[test]
    fn reports_custom_tags_but_not_core_tags() {
        let load = load_yaml("a: !custom x\nb: !!str 5\n", 2);
        let tags: Vec<_> = load
            .issues
            .iter()
            .filter(|i| i.kind == ParseIssueKind::CustomYamlTag)
            .collect();
        assert_eq!(tags.len(), 1);
        assert_eq!(tags[0].line, Some(2));
    }

    #[test]
    fn syntax_error_has_line() {
        let load = load_yaml("a: b\nc: [unclosed\n", 2);
        assert!(load.root.is_none());
        assert_eq!(load.issues[0].kind, ParseIssueKind::YamlSyntaxError);
        assert!(load.issues[0].line.is_some());
    }

    #[test]
    fn aliases_resolve() {
        let load = load_yaml("a: &x [1, 2]\nb: *x\n", 2);
        let root = load.root.unwrap();
        assert_eq!(root.get("b").unwrap().as_sequence().unwrap().len(), 2);
    }
}
