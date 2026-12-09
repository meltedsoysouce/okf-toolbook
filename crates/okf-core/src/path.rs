//! Bundle-relative paths, concept IDs, and link / path-field resolution (SPEC §2, §6).

use std::collections::BTreeMap;
use std::fmt;

use percent_encoding::{AsciiSet, CONTROLS, percent_decode_str, utf8_percent_encode};
use serde::{Deserialize, Serialize};

use crate::error::CoreError;

/// A normalized, UTF-8, `/`-separated path relative to the bundle root.
///
/// Invariants: non-empty, no leading or trailing `/`, no empty / `.` / `..`
/// segments, no `\`. Comparison is byte-wise and therefore case-sensitive (SPEC §6).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct BundleRelPath(String);

impl BundleRelPath {
    /// Validate and wrap a bundle-relative path.
    ///
    /// # Errors
    /// Returns [`CoreError::InvalidPath`] when `raw` violates any invariant of the type.
    pub fn new(raw: &str) -> Result<Self, CoreError> {
        let reject = |reason| {
            Err(CoreError::InvalidPath {
                raw: raw.to_owned(),
                reason,
            })
        };
        if raw.is_empty() {
            return reject("empty path");
        }
        if raw.contains('\\') {
            return reject("contains a backslash");
        }
        if raw.contains('\0') {
            return reject("contains a NUL byte");
        }
        if raw.starts_with('/') {
            return reject("has a leading '/'");
        }
        if raw.ends_with('/') {
            return reject("has a trailing '/'");
        }
        for segment in raw.split('/') {
            match segment {
                "" => return reject("contains an empty segment"),
                "." | ".." => return reject("contains a '.' or '..' segment"),
                _ => {}
            }
        }
        Ok(Self(raw.to_owned()))
    }

    /// Build from segments that are already known to be valid.
    fn from_segments(segments: &[String]) -> Option<Self> {
        Self::new(&segments.join("/")).ok()
    }

    /// The path as a string slice.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The containing directory, or `None` for a file at the bundle root.
    #[must_use]
    pub fn parent_dir(&self) -> Option<&str> {
        self.0.rsplit_once('/').map(|(dir, _)| dir)
    }

    /// The last path segment.
    #[must_use]
    pub fn file_name(&self) -> &str {
        self.0.rsplit_once('/').map_or(&self.0, |(_, name)| name)
    }

    /// The extension of the file name without the dot. Dot-files have no extension.
    #[must_use]
    pub fn extension(&self) -> Option<&str> {
        match self.file_name().rsplit_once('.') {
            Some((stem, ext)) if !stem.is_empty() && !ext.is_empty() => Some(ext),
            _ => None,
        }
    }

    /// Whether the file name ends in `.md` (SPEC §3.2 is case-sensitive).
    #[must_use]
    pub fn is_markdown(&self) -> bool {
        self.extension() == Some("md")
    }

    /// The bundle-root `index.md`.
    #[must_use]
    pub fn is_root_index(&self) -> bool {
        self.0 == "index.md"
    }

    /// An `index.md` inside a subdirectory.
    #[must_use]
    pub fn is_subdir_index(&self) -> bool {
        self.0.ends_with("/index.md")
    }

    /// A `log.md` at any level.
    #[must_use]
    pub fn is_log(&self) -> bool {
        self.0 == "log.md" || self.0.ends_with("/log.md")
    }

    /// A reserved filename (SPEC §3.1) that is never a concept.
    #[must_use]
    pub fn is_reserved(&self) -> bool {
        self.is_root_index() || self.is_subdir_index() || self.is_log()
    }

    /// Whether any segment starts with `.`; such paths are not part of the bundle (SPEC §3.2).
    #[must_use]
    pub fn is_hidden(&self) -> bool {
        self.0.split('/').any(|segment| segment.starts_with('.'))
    }

    /// The concept ID for a non-reserved `.md` path (SPEC §2).
    #[must_use]
    pub fn to_concept_id(&self) -> Option<ConceptId> {
        if !self.is_markdown() || self.is_reserved() {
            return None;
        }
        self.0
            .strip_suffix(".md")
            .map(|id| ConceptId(id.to_owned()))
    }

    /// Key for detecting paths that differ only by case (SPEC §6).
    ///
    /// Uses Unicode lowercase. Unicode normalization (NFC) is not applied.
    #[must_use]
    pub fn case_fold_key(&self) -> String {
        self.0.to_lowercase()
    }

    /// Whether `self` lies inside directory `dir` (a bundle-relative directory path).
    #[must_use]
    pub fn is_inside_dir(&self, dir: &str) -> bool {
        self.0
            .strip_prefix(dir)
            .is_some_and(|rest| rest.starts_with('/'))
    }

    fn segments(&self) -> impl Iterator<Item = &str> {
        self.0.split('/')
    }
}

impl fmt::Display for BundleRelPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl TryFrom<String> for BundleRelPath {
    type Error = CoreError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(&value)
    }
}

impl From<BundleRelPath> for String {
    fn from(value: BundleRelPath) -> Self {
        value.0
    }
}

impl AsRef<str> for BundleRelPath {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

/// A concept ID: the bundle-relative path of a concept without its `.md` suffix (SPEC §2).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ConceptId(String);

impl ConceptId {
    /// The ID as a string slice.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The path of the concept file (`<id>.md`).
    #[must_use]
    pub fn to_path(&self) -> Option<BundleRelPath> {
        BundleRelPath::new(&format!("{}.md", self.0)).ok()
    }
}

impl fmt::Display for ConceptId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The result of resolving a link target or path-field value (SPEC §6).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ResolvedRef {
    /// A value with an RFC 3986 scheme, or a network-path reference (`//host/...`).
    ExternalUri(String),
    /// A location inside the bundle.
    InBundle {
        /// The normalized, percent-decoded target path.
        target: BundleRelPath,
        /// The `#fragment`, without `#`, as written.
        fragment: Option<String>,
    },
    /// The bundle root directory itself (e.g. `/` or `../` from a first-level file).
    BundleRoot {
        /// The `#fragment`, without `#`, as written.
        fragment: Option<String>,
    },
    /// A relative path whose `..` segments climb above the bundle root.
    /// Consumers MUST NOT read it from the local file system (SPEC §6).
    EscapesBundle {
        /// The value as written.
        raw: String,
    },
    /// A same-document reference: `#section`, or an empty target.
    FragmentOnly(String),
}

impl ResolvedRef {
    /// Resolve `raw` as written in the file at `from` (SPEC §6 resolution rules 1–3).
    #[must_use]
    pub fn resolve(from: &BundleRelPath, raw: &str) -> Self {
        let value = raw.trim();
        if value.is_empty() {
            return Self::FragmentOnly(String::new());
        }
        if let Some(fragment) = value.strip_prefix('#') {
            return Self::FragmentOnly(fragment.to_owned());
        }
        if has_uri_scheme(value) || value.starts_with("//") {
            return Self::ExternalUri(value.to_owned());
        }

        let (without_fragment, fragment) = match value.split_once('#') {
            Some((path, fragment)) => (path, Some(fragment.to_owned())),
            None => (value, None),
        };
        // A query component has no meaning for a file in a bundle; drop it.
        let path = without_fragment
            .split_once('?')
            .map_or(without_fragment, |(path, _)| path);

        let (mut stack, rest): (Vec<String>, &str) = match path.strip_prefix('/') {
            Some(rest) => (Vec::new(), rest),
            None => (
                from.parent_dir()
                    .map(|dir| dir.split('/').map(str::to_owned).collect())
                    .unwrap_or_default(),
                path,
            ),
        };

        for segment in rest.split('/') {
            match segment {
                "" | "." => {}
                ".." => {
                    if stack.pop().is_none() {
                        return Self::EscapesBundle {
                            raw: value.to_owned(),
                        };
                    }
                }
                other => stack.push(decode_segment(other)),
            }
        }

        if stack.is_empty() {
            return Self::BundleRoot { fragment };
        }
        match BundleRelPath::from_segments(&stack) {
            Some(target) => Self::InBundle { target, fragment },
            // A decoded segment produced a separator or NUL; it cannot name a bundle file.
            None => Self::EscapesBundle {
                raw: value.to_owned(),
            },
        }
    }

    /// The in-bundle target, if any.
    #[must_use]
    pub fn in_bundle_target(&self) -> Option<&BundleRelPath> {
        match self {
            Self::InBundle { target, .. } => Some(target),
            _ => None,
        }
    }
}

/// Whether `value` begins with an RFC 3986 scheme (`ALPHA *( ALPHA / DIGIT / "+" / "-" / "." ) ":"`).
///
/// The scheme must appear before any `/`, `?` or `#`. Single-letter schemes are
/// rejected so a Windows drive letter (`C:/...`) is never mistaken for a URI.
fn has_uri_scheme(value: &str) -> bool {
    let Some(colon) = value.find(':') else {
        return false;
    };
    let scheme = &value[..colon];
    let mut chars = scheme.chars();
    let starts_alpha = chars.next().is_some_and(|c| c.is_ascii_alphabetic());
    starts_alpha
        && scheme.len() >= 2
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

fn decode_segment(segment: &str) -> String {
    match percent_decode_str(segment).decode_utf8() {
        Ok(decoded) => decoded.into_owned(),
        Err(_) => segment.to_owned(),
    }
}

/// Characters percent-encoded in a generated path segment (SPEC §6: spaces and reserved characters).
const SEGMENT_ENCODE: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'%')
    .add(b'(')
    .add(b')')
    .add(b'<')
    .add(b'>')
    .add(b'?')
    .add(b'[')
    .add(b'\\')
    .add(b']')
    .add(b'^')
    .add(b'`')
    .add(b'{')
    .add(b'|')
    .add(b'}');

/// Percent-encode one path segment for use in a Markdown link or path field.
#[must_use]
pub fn encode_path_segment(segment: &str) -> String {
    utf8_percent_encode(segment, SEGMENT_ENCODE).to_string()
}

/// A relative POSIX link from the directory of `from` to `to`, percent-encoded (SPEC §6).
///
/// The result resolves back to `to` with [`ResolvedRef::resolve`]. A `./` prefix is
/// added when the first segment contains `:` so it is not read as a URI scheme.
#[must_use]
pub fn relative_link(from: &BundleRelPath, to: &BundleRelPath) -> String {
    let from_dir: Vec<&str> = from
        .parent_dir()
        .map(|dir| dir.split('/').collect())
        .unwrap_or_default();
    let target: Vec<&str> = to.segments().collect();
    let common = from_dir
        .iter()
        .zip(&target)
        .take_while(|(a, b)| a == b)
        .count();
    // Never consume the file name itself as a common directory.
    let common = common.min(target.len().saturating_sub(1));

    let mut parts: Vec<String> = std::iter::repeat_n("..".to_owned(), from_dir.len() - common)
        .chain(target[common..].iter().map(|s| encode_path_segment(s)))
        .collect();
    if parts.first().is_some_and(|first| first.contains(':')) {
        parts.insert(0, ".".to_owned());
    }
    parts.join("/")
}

/// Spellings of one path or directory that differ only by letter case and so merge on
/// case-insensitive file systems (SPEC §6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaseCollision<'a> {
    /// Each colliding spelling (`Notes`, `notes/a.md`, ...), sorted, paired with the first
    /// input path at or under it.
    pub variants: Vec<(&'a str, &'a BundleRelPath)>,
}

impl CaseCollision<'_> {
    /// Whether every variant is a whole path rather than a directory.
    #[must_use]
    pub fn is_file_level(&self) -> bool {
        self.variants
            .iter()
            .all(|(spelling, path)| *spelling == path.as_str())
    }
}

/// Find every case collision among `paths`, at file and directory level.
///
/// Two spellings collide when they sit in the same directory (identical raw parent) and their
/// last segments differ only by case. Clashes below an already colliding directory are not
/// reported again, so `Notes/a.md` vs `notes/a.md` is one directory collision.
#[must_use]
pub fn case_collisions<'a>(
    paths: impl IntoIterator<Item = &'a BundleRelPath>,
) -> Vec<CaseCollision<'a>> {
    // (raw parent, folded last segment) -> raw spelling -> first path under it.
    let mut groups: BTreeMap<(&str, String), BTreeMap<&str, &BundleRelPath>> = BTreeMap::new();
    for path in paths {
        let raw = path.as_str();
        let ends = raw
            .match_indices('/')
            .map(|(i, _)| i)
            .chain(std::iter::once(raw.len()));
        let mut parent_end: usize = 0;
        for end in ends {
            let parent = &raw[..parent_end.saturating_sub(1)];
            let segment = &raw[parent_end..end];
            let first = groups
                .entry((parent, segment.to_lowercase()))
                .or_default()
                .entry(&raw[..end])
                .or_insert(path);
            *first = (*first).min(path);
            parent_end = end + 1;
        }
    }
    groups
        .into_values()
        .filter(|variants| variants.len() > 1)
        .map(|variants| CaseCollision {
            variants: variants.into_iter().collect(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> BundleRelPath {
        BundleRelPath::new(s).unwrap()
    }

    #[test]
    fn rejects_unnormalized_paths() {
        for bad in [
            "",
            "/a.md",
            "a/",
            "a//b.md",
            "./a.md",
            "a/../b.md",
            "a\\b.md",
            "..",
        ] {
            assert!(
                BundleRelPath::new(bad).is_err(),
                "{bad:?} should be rejected"
            );
        }
    }

    #[test]
    fn path_accessors() {
        let path = p("metrics/income-statement.md");
        assert_eq!(path.parent_dir(), Some("metrics"));
        assert_eq!(path.file_name(), "income-statement.md");
        assert_eq!(path.extension(), Some("md"));
        assert_eq!(
            path.to_concept_id().unwrap().as_str(),
            "metrics/income-statement"
        );
        assert_eq!(p("a.md").parent_dir(), None);
        assert_eq!(p(".gitignore").extension(), None);
        assert!(p(".obsidian/app.json").is_hidden());
    }

    #[test]
    fn reserved_names() {
        assert!(p("index.md").is_root_index());
        assert!(!p("index.md").is_subdir_index());
        assert!(p("a/index.md").is_subdir_index());
        assert!(p("log.md").is_log() && p("a/b/log.md").is_log());
        assert!(!p("catalog.md").is_log());
        assert!(!p("myindex.md").is_reserved());
        assert!(p("a/log.md").to_concept_id().is_none());
        assert!(p("image.png").to_concept_id().is_none());
    }

    #[test]
    fn case_collisions_cover_directories_once() {
        let paths = [
            p("Notes/a.md"),
            p("notes/b.md"),
            p("Notes/X.md"),
            p("Notes/x.md"),
            p("Docs/a.md"),
            p("docs2/a.md"),
        ];
        let found = case_collisions(&paths);
        let spellings: Vec<Vec<&str>> = found
            .iter()
            .map(|c| c.variants.iter().map(|(s, _)| *s).collect())
            .collect();
        assert_eq!(
            spellings,
            vec![vec!["Notes", "notes"], vec!["Notes/X.md", "Notes/x.md"]]
        );
        assert_eq!(found[0].variants[0].1, &p("Notes/X.md"));
        assert!(!found[0].is_file_level());
        assert!(found[1].is_file_level());
        assert_eq!(
            case_collisions(&[p("Notes/A.md"), p("notes/a.md")]).len(),
            1
        );
    }

    #[test]
    fn case_fold_key_collides() {
        assert_eq!(
            p("A/Note.md").case_fold_key(),
            p("a/note.md").case_fold_key()
        );
    }

    #[test]
    fn serde_round_trip_validates() {
        let json = serde_json::to_string(&p("a/b.md")).unwrap();
        assert_eq!(json, "\"a/b.md\"");
        assert!(serde_json::from_str::<BundleRelPath>("\"../x.md\"").is_err());
    }

    #[test]
    fn resolves_relative_and_root_forms() {
        let from = p("metrics/income-statement.md");
        assert_eq!(
            ResolvedRef::resolve(&from, "../computations/revenue.md"),
            ResolvedRef::InBundle {
                target: p("computations/revenue.md"),
                fragment: None
            }
        );
        assert_eq!(
            ResolvedRef::resolve(&from, "/tables/customers.md#join-key"),
            ResolvedRef::InBundle {
                target: p("tables/customers.md"),
                fragment: Some("join-key".into())
            }
        );
        assert_eq!(
            ResolvedRef::resolve(&from, "./sub/./x%20y.md"),
            ResolvedRef::InBundle {
                target: p("metrics/sub/x y.md"),
                fragment: None
            }
        );
        assert_eq!(
            ResolvedRef::resolve(&from, "a/../b.md"),
            ResolvedRef::InBundle {
                target: p("metrics/b.md"),
                fragment: None
            }
        );
        assert_eq!(
            ResolvedRef::resolve(&from, "../"),
            ResolvedRef::BundleRoot { fragment: None }
        );
    }

    #[test]
    fn detects_escapes_fragments_and_schemes() {
        let from = p("metrics/income-statement.md");
        assert_eq!(
            ResolvedRef::resolve(&from, "../../secret.md"),
            ResolvedRef::EscapesBundle {
                raw: "../../secret.md".into()
            }
        );
        assert_eq!(
            ResolvedRef::resolve(&from, "/../x.md"),
            ResolvedRef::EscapesBundle {
                raw: "/../x.md".into()
            }
        );
        assert_eq!(
            ResolvedRef::resolve(&from, "#schema"),
            ResolvedRef::FragmentOnly("schema".into())
        );
        for external in [
            "https://example.com/a",
            "mailto:a@b.c",
            "urn:isbn:123",
            "//cdn.example.com/x",
        ] {
            assert_eq!(
                ResolvedRef::resolve(&from, external),
                ResolvedRef::ExternalUri(external.into()),
                "{external}"
            );
        }
        // Not schemes: colon after a slash, invalid scheme chars, drive letters.
        for relative in ["dir/a:b.md", "my file:x.md", "1abc:x", "C:/x.md"] {
            assert!(
                !matches!(
                    ResolvedRef::resolve(&from, relative),
                    ResolvedRef::ExternalUri(_)
                ),
                "{relative} must not be a URI"
            );
        }
    }

    #[test]
    fn relative_links_round_trip() {
        let cases = [
            (
                "metrics/income-statement.md",
                "computations/revenue.md",
                "../computations/revenue.md",
            ),
            ("index.md", "metrics/a b.md", "metrics/a%20b.md"),
            ("a/b/c.md", "a/d.md", "../d.md"),
            ("a/b.md", "a/c.md", "c.md"),
            ("x.md", "ns:thing.md", "./ns:thing.md"),
        ];
        for (from, to, expected) in cases {
            let link = relative_link(&p(from), &p(to));
            assert_eq!(link, expected);
            assert_eq!(
                ResolvedRef::resolve(&p(from), &link).in_bundle_target(),
                Some(&p(to))
            );
        }
    }
}
