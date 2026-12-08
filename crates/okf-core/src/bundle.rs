//! An in-memory bundle: parsed `.md` files plus asset paths, with graph-level queries.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use crate::markdown::{WikilinkSpan, escape_link_text};
use crate::model::RootIndexMeta;
use crate::parse::{BundleEntry, ConceptDoc, ParsedFile};
use crate::path::{BundleRelPath, ResolvedRef, encode_path_segment, relative_link};

/// Every file of a bundle, already read and parsed by the caller.
#[derive(Debug, Clone, Default)]
pub struct BundleSnapshot {
    files: BTreeMap<BundleRelPath, ParsedFile>,
    assets: BTreeSet<BundleRelPath>,
}

/// How an Attested Computation's computation is supplied (SPEC §10.3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ComputationSource {
    /// A fenced block in the `Computation` section.
    Inline,
    /// The file that `computation` refers to.
    File {
        /// The resolved file.
        path: BundleRelPath,
    },
}

/// Why a computation concept cannot be shown as attested.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AttestabilityGap {
    /// No `runtime` (SPEC §10.2).
    MissingRuntime,
    /// No `attester` with a `resource` (SPEC §10.2).
    MissingAttester,
    /// No `computation` field and no fenced block under `Computation` (SPEC §10.3).
    MissingComputation,
    /// `computation` does not resolve to a file in the bundle.
    ComputationFileNotFound {
        /// The `computation` value as written.
        raw: String,
    },
}

/// Attestability of one file (SPEC §10.2–§10.3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Attestability {
    /// Not a concept of `type: Attested Computation`.
    NotAComputation,
    /// Has runtime, attester, and a computation.
    Attestable {
        /// Where the computation is.
        source: ComputationSource,
    },
    /// A computation concept that MUST NOT be shown as attested.
    NotAttestable {
        /// Every missing piece.
        gaps: Vec<AttestabilityGap>,
    },
}

/// Result of resolving an Obsidian wikilink target to a bundle file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", content = "paths", rename_all = "snake_case")]
pub enum WikilinkResolution {
    /// Exactly one file matches.
    Exact(BundleRelPath),
    /// Several files match; no unique rewrite exists.
    Ambiguous(Vec<BundleRelPath>),
    /// No file matches.
    NotFound,
}

impl BundleSnapshot {
    /// An empty snapshot.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Add or replace a parsed `.md` file.
    pub fn insert_file(&mut self, file: ParsedFile) {
        self.files.insert(file.path.clone(), file);
    }

    /// Add a non-`.md` asset path.
    pub fn insert_asset(&mut self, path: BundleRelPath) {
        self.assets.insert(path);
    }

    /// All parsed `.md` files, ordered by path.
    #[must_use]
    pub fn files(&self) -> &BTreeMap<BundleRelPath, ParsedFile> {
        &self.files
    }

    /// All asset paths, ordered.
    #[must_use]
    pub fn assets(&self) -> &BTreeSet<BundleRelPath> {
        &self.assets
    }

    /// A parsed file by path.
    #[must_use]
    pub fn file(&self, path: &BundleRelPath) -> Option<&ParsedFile> {
        self.files.get(path)
    }

    /// A concept by path.
    #[must_use]
    pub fn concept(&self, path: &BundleRelPath) -> Option<&ConceptDoc> {
        self.file(path)?.concept()
    }

    /// All concepts with their files, ordered by path.
    pub fn concepts(&self) -> impl Iterator<Item = (&ParsedFile, &ConceptDoc)> {
        self.files
            .values()
            .filter_map(|file| file.concept().map(|doc| (file, doc)))
    }

    /// Bundle metadata from the root `index.md` frontmatter.
    #[must_use]
    pub fn root_meta(&self) -> Option<&RootIndexMeta> {
        let root = self.files.get(&BundleRelPath::new("index.md").ok()?)?;
        match &root.entry {
            BundleEntry::RootIndex(doc) => doc.meta.as_ref(),
            _ => None,
        }
    }

    /// Whether a file (concept, reserved file, other `.md`, or asset) exists at `path`.
    #[must_use]
    pub fn contains_path(&self, path: &BundleRelPath) -> bool {
        self.files.contains_key(path) || self.assets.contains(path)
    }

    /// Whether `dir` is a directory that contains at least one bundle file.
    #[must_use]
    pub fn contains_dir(&self, dir: &str) -> bool {
        self.all_paths().any(|path| path.is_inside_dir(dir))
    }

    /// Whether a resolved reference points at something that exists in the bundle.
    /// External and escaping references are never "in the bundle".
    #[must_use]
    pub fn ref_exists(&self, resolved: &ResolvedRef) -> bool {
        match resolved {
            ResolvedRef::InBundle { target, .. } => {
                self.contains_path(target) || self.contains_dir(target.as_str())
            }
            ResolvedRef::BundleRoot { .. } => true,
            ResolvedRef::ExternalUri(_)
            | ResolvedRef::EscapesBundle { .. }
            | ResolvedRef::FragmentOnly(_) => false,
        }
    }

    /// Attestability of the file at `path`.
    #[must_use]
    pub fn attestability(&self, path: &BundleRelPath) -> Attestability {
        let Some(file) = self.file(path) else {
            return Attestability::NotAComputation;
        };
        let Some(doc) = file.concept() else {
            return Attestability::NotAComputation;
        };
        let fm = &doc.frontmatter;
        if !fm.is_attested_computation() {
            return Attestability::NotAComputation;
        }

        let mut gaps = Vec::new();
        if fm.runtime.is_none() {
            gaps.push(AttestabilityGap::MissingRuntime);
        }
        if fm
            .attester
            .as_ref()
            .and_then(|a| a.resource.as_ref())
            .is_none()
        {
            gaps.push(AttestabilityGap::MissingAttester);
        }
        let source = if let Some(raw) = &fm.computation {
            match ResolvedRef::resolve(path, raw) {
                ResolvedRef::InBundle { target, .. } if self.contains_path(&target) => {
                    Some(ComputationSource::File { path: target })
                }
                _ => {
                    gaps.push(AttestabilityGap::ComputationFileNotFound { raw: raw.clone() });
                    None
                }
            }
        } else if file
            .markdown
            .as_ref()
            .is_some_and(|md| md.inline_computation_block.is_some())
        {
            Some(ComputationSource::Inline)
        } else {
            gaps.push(AttestabilityGap::MissingComputation);
            None
        };
        match source {
            Some(source) if gaps.is_empty() => Attestability::Attestable { source },
            _ => Attestability::NotAttestable { gaps },
        }
    }

    /// Whether the file at `path` may be shown as attested.
    #[must_use]
    pub fn is_attestable(&self, path: &BundleRelPath) -> bool {
        matches!(self.attestability(path), Attestability::Attestable { .. })
    }

    /// Resolve a wikilink target (`Note`, `Note.md`, `dir/Note`, `img.png`, with an
    /// optional `#fragment`) the way Obsidian does: by file name, or by path suffix when
    /// the target contains `/`. Case-sensitive first, then case-insensitive.
    #[must_use]
    pub fn resolve_wikilink(&self, target: &str) -> WikilinkResolution {
        let name = target.split('#').next().unwrap_or_default().trim();
        let name = name.trim_start_matches('/');
        if name.is_empty() {
            return WikilinkResolution::NotFound;
        }
        let mut candidates = vec![name.to_owned()];
        let has_md_extension = name
            .rsplit_once('.')
            .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("md"));
        if !has_md_extension {
            candidates.push(format!("{name}.md"));
        }

        for fold in [false, true] {
            let norm = |s: &str| if fold { s.to_lowercase() } else { s.to_owned() };
            let wanted: Vec<String> = candidates.iter().map(|c| norm(c)).collect();
            let matches: Vec<&BundleRelPath> = self
                .all_paths()
                .filter(|path| {
                    let path = norm(path.as_str());
                    wanted
                        .iter()
                        .any(|w| path == *w || path.ends_with(&format!("/{w}")))
                })
                .collect();
            match matches.as_slice() {
                [] => {}
                [only] => return WikilinkResolution::Exact((*only).clone()),
                many => {
                    let exact: Vec<_> = many
                        .iter()
                        .filter(|path| wanted.contains(&norm(path.as_str())))
                        .collect();
                    if let [only] = exact.as_slice() {
                        return WikilinkResolution::Exact((**only).clone());
                    }
                    let mut all: Vec<BundleRelPath> = many.iter().map(|p| (*p).clone()).collect();
                    all.sort();
                    return WikilinkResolution::Ambiguous(all);
                }
            }
        }
        WikilinkResolution::NotFound
    }

    /// The standard Markdown link that replaces `span` in the file at `from`, when the
    /// wikilink resolves to exactly one file (for `okf lint --fix`, SPEC §6.1).
    #[must_use]
    pub fn wikilink_replacement(
        &self,
        from: &BundleRelPath,
        span: &WikilinkSpan,
    ) -> Option<String> {
        let WikilinkResolution::Exact(target) = self.resolve_wikilink(&span.target) else {
            return None;
        };
        let mut href = relative_link(from, &target);
        if let Some(fragment) = span.fragment.as_deref().filter(|f| !f.is_empty()) {
            href.push('#');
            href.push_str(&encode_path_segment(fragment));
        }
        let text = span.alias.as_deref().unwrap_or(&span.target);
        let text = escape_link_text(text);
        let image = span.embed && !target.is_markdown();
        Some(format!("{}[{text}]({href})", if image { "!" } else { "" }))
    }

    fn all_paths(&self) -> impl Iterator<Item = &BundleRelPath> {
        self.files.keys().chain(self.assets.iter())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::parse_file;

    fn p(s: &str) -> BundleRelPath {
        BundleRelPath::new(s).unwrap()
    }

    fn snapshot(files: &[(&str, &str)], assets: &[&str]) -> BundleSnapshot {
        let mut snap = BundleSnapshot::new();
        for (path, raw) in files {
            snap.insert_file(parse_file(&p(path), raw));
        }
        for asset in assets {
            snap.insert_asset(p(asset));
        }
        snap
    }

    #[test]
    fn wikilink_resolution() {
        let snap = snapshot(
            &[
                ("notes/Alpha.md", "# a"),
                ("other/Alpha.md", "# a"),
                ("notes/Beta Note.md", "# b"),
                ("Alpha.md", "# root alpha"),
            ],
            &["img/pic.png"],
        );
        assert_eq!(
            snap.resolve_wikilink("Beta Note"),
            WikilinkResolution::Exact(p("notes/Beta Note.md"))
        );
        assert_eq!(
            snap.resolve_wikilink("beta note#H"),
            WikilinkResolution::Exact(p("notes/Beta Note.md"))
        );
        assert_eq!(
            snap.resolve_wikilink("pic.png"),
            WikilinkResolution::Exact(p("img/pic.png"))
        );
        assert_eq!(
            snap.resolve_wikilink("other/Alpha"),
            WikilinkResolution::Exact(p("other/Alpha.md"))
        );
        // A full-path match wins over suffix matches.
        assert_eq!(
            snap.resolve_wikilink("Alpha"),
            WikilinkResolution::Exact(p("Alpha.md"))
        );
        assert_eq!(
            snap.resolve_wikilink("Missing"),
            WikilinkResolution::NotFound
        );

        let ambiguous = snapshot(&[("a/X.md", ""), ("b/X.md", "")], &[]);
        assert_eq!(
            ambiguous.resolve_wikilink("X"),
            WikilinkResolution::Ambiguous(vec![p("a/X.md"), p("b/X.md")])
        );
    }

    #[test]
    fn wikilink_replacement_builds_relative_links() {
        let snap = snapshot(
            &[
                ("notes/Beta Note.md", "# b"),
                (
                    "daily/today.md",
                    "See [[Beta Note#Part Two|beta]] ![[pic.png]]",
                ),
            ],
            &["img/pic.png"],
        );
        let from = p("daily/today.md");
        let md = snap.file(&from).unwrap().markdown.clone().unwrap();
        assert_eq!(
            snap.wikilink_replacement(&from, &md.wikilinks[0])
                .as_deref(),
            Some("[beta](../notes/Beta%20Note.md#Part%20Two)")
        );
        assert_eq!(
            snap.wikilink_replacement(&from, &md.wikilinks[1])
                .as_deref(),
            Some("![pic.png](../img/pic.png)")
        );
    }

    #[test]
    fn attestability_gaps() {
        let snap = snapshot(
            &[
                (
                    "c/file.md",
                    "---\ntype: Attested Computation\nruntime: dbt\ncomputation: ../lib/q.sql\nattester: { resource: /a.py }\n---\n",
                ),
                (
                    "c/missing.md",
                    "---\ntype: Attested Computation\ncomputation: nope.sql\n---\n# Computation\n\n```sql\nx\n```\n",
                ),
                (
                    "c/empty.md",
                    "---\ntype: Attested Computation\nruntime: bigquery\nattester: { resource: /a.py }\n---\n# Computation\n\nNo block.\n",
                ),
                ("m.md", "---\ntype: Metric\n---\n"),
            ],
            &["lib/q.sql"],
        );
        assert_eq!(
            snap.attestability(&p("c/file.md")),
            Attestability::Attestable {
                source: ComputationSource::File {
                    path: p("lib/q.sql")
                }
            }
        );
        assert_eq!(
            snap.attestability(&p("c/missing.md")),
            Attestability::NotAttestable {
                gaps: vec![
                    AttestabilityGap::MissingRuntime,
                    AttestabilityGap::MissingAttester,
                    AttestabilityGap::ComputationFileNotFound {
                        raw: "nope.sql".into()
                    },
                ]
            }
        );
        assert_eq!(
            snap.attestability(&p("c/empty.md")),
            Attestability::NotAttestable {
                gaps: vec![AttestabilityGap::MissingComputation]
            }
        );
        assert!(!snap.is_attestable(&p("m.md")));
    }

    #[test]
    fn existence_checks() {
        let snap = snapshot(&[("a/b.md", ""), ("index.md", "")], &["a/img.png"]);
        assert!(snap.contains_path(&p("a/img.png")));
        assert!(snap.contains_dir("a"));
        assert!(!snap.contains_dir("a/b"));
        let from = p("a/b.md");
        assert!(snap.ref_exists(&ResolvedRef::resolve(&from, "img.png")));
        assert!(snap.ref_exists(&ResolvedRef::resolve(&from, "/a/")));
        assert!(!snap.ref_exists(&ResolvedRef::resolve(&from, "c.md")));
    }
}
