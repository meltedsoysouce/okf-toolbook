//! Sync-safe atomic bundle mutations (`BundleWriter`) for `okf init`, `okf new`, and `okf lint --fix`.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::ops::Range;

use camino::{Utf8Path, Utf8PathBuf};
use okf_core::author::{
    IndexEntry, NewConceptSpec, TtlDuration, apply_byte_replacements, prepend_log_entry,
    render_new_concept, render_or_update_index,
};
use okf_core::markdown::escape_link_text;
use okf_core::path::relative_link;
use okf_core::{
    BundleEntry, BundleRelPath, ConceptId, LifecycleStatus, Now, OkfTimestamp, RootIndexMeta,
    case_collisions, parse_frontmatter_only,
};
use serde::Serialize;
use tempfile::NamedTempFile;

use crate::config::{CONFIG_FILE_NAME, VaultConfig};
use crate::error::StoreError;
use crate::path_io::{
    dangling_symlink_escapes, normalize_concept_target, verify_contained_path, walk_bundle_files,
};
use crate::reader::BundleReader;

/// Default fallback actor when neither CLI request nor `.okf.toml` specifies one.
pub const DEFAULT_FALLBACK_ACTOR: &str = "human:unknown";

/// Request parameters for [`BundleWriter::init_bundle`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InitBundleRequest {
    /// Optional bundle title for a newly created root `index.md`.
    pub title: Option<String>,
    /// Optional one-line description for a newly created root `index.md`.
    pub description: Option<String>,
    /// Optional SPDX license expression or path for a newly created root `index.md`.
    pub license: Option<String>,
    /// Write `<root>/.okf.toml` when missing.
    pub write_config: bool,
    /// Overwrite an existing `<root>/.okf.toml` when `write_config` is `true`.
    pub overwrite_config: bool,
    /// Configuration payload to serialize when writing `.okf.toml`.
    pub config: VaultConfig,
}

impl Default for InitBundleRequest {
    fn default() -> Self {
        Self {
            title: None,
            description: None,
            license: None,
            write_config: true,
            overwrite_config: false,
            config: VaultConfig::default(),
        }
    }
}

/// Summary of actions taken by [`BundleWriter::init_bundle`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InitBundleOutcome {
    /// Bundle root directory.
    pub root: Utf8PathBuf,
    /// `true` when root `index.md` was newly created; `false` when an existing file was preserved.
    pub created_index: bool,
    /// `true` when root `log.md` was newly created; `false` when an existing file was preserved.
    pub created_log: bool,
    /// `true` when `.okf.toml` was written.
    pub wrote_config: bool,
}

/// Request parameters for [`BundleWriter::create_concept`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateConceptRequest {
    /// Requested bundle-relative target path (`.md` is auto-appended when no extension is present).
    pub target: BundleRelPath,
    /// REQUIRED OKF concept `type` (e.g. `"Runbook"`, `"Attested Computation"`).
    pub concept_type: String,
    /// Optional human display title.
    pub title: Option<String>,
    /// Optional one-line summary.
    pub description: Option<String>,
    /// Optional canonical `resource` URI or bundle path.
    pub resource: Option<String>,
    /// Optional tags.
    pub tags: Vec<String>,
    /// Optional lifecycle status (`None` omits `status`, defaulting to `stable` per SPEC §5.4).
    pub status: Option<LifecycleStatus>,
    /// Explicit actor for `generated.by`; falls back to `.okf.toml` `default_actor`, then `"human:unknown"`.
    pub actor: Option<String>,
    /// Explicit absolute `stale_after` timestamp (takes precedence over `ttl` and `.okf.toml`).
    pub stale_after: Option<OkfTimestamp>,
    /// Relative TTL converted against `now` when `stale_after` is `None`.
    pub ttl: Option<TtlDuration>,
    /// Required when `concept_type` is `"Attested Computation"` (SPEC §10.2).
    pub runtime: Option<String>,
    /// Optional code fence language for `"Attested Computation"` inline `# Computation` blocks.
    pub computation_language: Option<String>,
    /// Allow overwriting an existing file at the exact same case-sensitive path.
    pub overwrite: bool,
    /// Update (or create) the containing directory's `index.md`.
    pub update_index: bool,
    /// Prepend a creation entry to root `log.md`.
    pub update_log: bool,
}

impl CreateConceptRequest {
    /// Create a minimal concept creation request with sensible defaults.
    #[must_use]
    pub fn new(target: BundleRelPath, concept_type: impl Into<String>) -> Self {
        Self {
            target,
            concept_type: concept_type.into(),
            title: None,
            description: None,
            resource: None,
            tags: Vec::new(),
            status: None,
            actor: None,
            stale_after: None,
            ttl: None,
            runtime: None,
            computation_language: None,
            overwrite: false,
            update_index: false,
            update_log: false,
        }
    }
}

/// Result returned by [`BundleWriter::create_concept`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CreatedConcept {
    /// Final normalized bundle-relative `.md` path of the created concept.
    pub path: BundleRelPath,
    /// Full filesystem path written on disk.
    pub full_path: Utf8PathBuf,
    /// Concept ID (`path` without `.md`).
    pub concept_id: ConceptId,
    /// Resolved actor recorded in `generated.by`.
    pub generated_by: String,
    /// Resolved absolute `stale_after` timestamp, if any.
    pub stale_after: Option<OkfTimestamp>,
    /// Directory `index.md` updated or created during this call, if any.
    pub updated_index: Option<BundleRelPath>,
    /// Root `log.md` updated or created during this call, if any.
    pub updated_log: Option<BundleRelPath>,
}

/// Atomic Sync-safe bundle mutation handle.
#[derive(Debug, Clone)]
pub struct BundleWriter {
    reader: BundleReader,
}

impl BundleWriter {
    /// Open an existing directory as a writable OKF bundle root.
    ///
    /// # Errors
    /// Returns [`StoreError`] if `root` does not exist, is not a directory, or `.okf.toml` is
    /// invalid.
    pub fn open(root: &Utf8Path) -> Result<Self, StoreError> {
        Ok(Self {
            reader: BundleReader::open(root)?,
        })
    }

    /// Create `root` (and any missing parent directories) if absent, then open it.
    ///
    /// Convenient for `okf init <new-dir>`.
    ///
    /// # Errors
    /// Returns [`StoreError`] on directory creation or open failure.
    pub fn create_or_open(root: &Utf8Path) -> Result<Self, StoreError> {
        if !root.exists() {
            std::fs::create_dir_all(root.as_std_path()).map_err(|source| StoreError::Io {
                path: root.to_path_buf(),
                source,
            })?;
        }
        Self::open(root)
    }

    /// Discover the bundle root walking upward from `start` and open it for writing.
    ///
    /// # Errors
    /// Returns [`StoreError::BundleNotFound`] if no bundle root is found, or any error from
    /// [`Self::open`].
    pub fn discover(start: &Utf8Path) -> Result<Self, StoreError> {
        Ok(Self {
            reader: BundleReader::discover(start)?,
        })
    }

    /// Underlying read-only [`BundleReader`].
    #[must_use]
    pub fn reader(&self) -> &BundleReader {
        &self.reader
    }

    /// Bundle root directory.
    #[must_use]
    pub fn root(&self) -> &Utf8Path {
        self.reader.root()
    }

    /// Vault configuration active when this writer was opened.
    #[must_use]
    pub fn config(&self) -> &VaultConfig {
        self.reader.config()
    }

    /// Atomically write `content` (UTF-8) to `path` inside the bundle.
    ///
    /// Verifies canonical containment across all existing ancestor directories (so symlinked
    /// subdirectories cannot escape), creates missing parent directories, writes to a temporary
    /// file in the same directory, `sync_all()`s it, and atomically `persist`s onto the target
    /// path so Obsidian Sync never observes a truncated or partial write.
    ///
    /// # Errors
    /// Returns [`StoreError::HiddenPath`] for dot-prefixed paths,
    /// [`StoreError::SymlinkEscapesBundle`] if any ancestor or target symlink escapes the bundle,
    /// or [`StoreError::Io`] on filesystem failure.
    pub fn write_atomic(
        &self,
        path: &BundleRelPath,
        content: &str,
    ) -> Result<Utf8PathBuf, StoreError> {
        let dest_path =
            verify_contained_path(self.reader.canonical_root(), self.reader.root(), path)?;
        self.write_dest_atomic(&dest_path, content)
    }

    /// Idempotently initialize an OKF v0.3 bundle at [`Self::root`].
    ///
    /// - Preserves root `index.md` byte-for-byte if it already exists; otherwise writes a new
    ///   root `index.md` with `okf_version: "0.3"` and any requested metadata.
    /// - Creates root `log.md` via [`prepend_log_entry`] if absent.
    /// - Writes `.okf.toml` if `req.write_config` is `true` and `.okf.toml` is absent (or
    ///   `req.overwrite_config` is `true`).
    ///
    /// # Errors
    /// Returns [`StoreError`] on symlink escape, serialization failure, or I/O error.
    pub fn init_bundle(
        &self,
        req: &InitBundleRequest,
        now: Now,
    ) -> Result<InitBundleOutcome, StoreError> {
        let index_rel = BundleRelPath::new("index.md")?;
        let index_dest =
            verify_contained_path(self.reader.canonical_root(), self.reader.root(), &index_rel)?;
        let created_index = if index_dest.exists() {
            false
        } else {
            let meta = RootIndexMeta {
                okf_version: Some("0.3".to_owned()),
                title: non_blank_owned(req.title.as_deref()),
                description: non_blank_owned(req.description.as_deref()),
                license: non_blank_owned(req.license.as_deref()),
            };
            let existing_concepts = self.collect_dir_index_entries(None, &index_rel)?;
            let rendered = render_or_update_index(None, true, Some(&meta), &existing_concepts)?;
            let _ = self.write_atomic(&index_rel, &rendered)?;
            true
        };

        let log_rel = BundleRelPath::new("log.md")?;
        let log_dest =
            verify_contained_path(self.reader.canonical_root(), self.reader.root(), &log_rel)?;
        let created_log = if log_dest.exists() {
            false
        } else {
            let rendered = prepend_log_entry(
                None,
                now.date(),
                "Initialization",
                "Initialized OKF v0.3 bundle ([index.md](index.md)).",
            );
            let _ = self.write_atomic(&log_rel, &rendered)?;
            true
        };

        let wrote_config = if req.write_config {
            let cfg_dest = self.verify_root_config_contained()?;
            if !cfg_dest.exists() || req.overwrite_config {
                let toml_text = req.config.to_toml_string()?;
                let _ = self.write_dest_atomic(&cfg_dest, &toml_text)?;
                true
            } else {
                false
            }
        } else {
            false
        };

        Ok(InitBundleOutcome {
            root: self.root().to_path_buf(),
            created_index,
            created_log,
            wrote_config,
        })
    }

    /// Create a new OKF v0.3 concept file, enforcing cross-OS case-collision checks, relative TTL
    /// conversion, and optional directory `index.md` + root `log.md` updates.
    ///
    /// # Errors
    /// Returns [`StoreError::HiddenPath`], [`StoreError::ReservedPath`],
    /// [`StoreError::InvalidConceptPath`], [`StoreError::CaseCollision`],
    /// [`StoreError::AlreadyExists`], [`StoreError::SymlinkEscapesBundle`],
    /// [`StoreError::Core`], or [`StoreError::Io`].
    pub fn create_concept(
        &self,
        req: &CreateConceptRequest,
        now: Now,
    ) -> Result<CreatedConcept, StoreError> {
        let target = normalize_concept_target(&req.target)?;
        let Some(concept_id) = target.to_concept_id() else {
            return Err(StoreError::ReservedPath { path: target });
        };

        // Reload `.okf.toml` from disk if present so calling `init_bundle` then `create_concept`
        // on the same `BundleWriter` picks up newly initialized settings seamlessly.
        let active_config = if self.root().join(CONFIG_FILE_NAME).exists() {
            VaultConfig::load_with_canonical_root(self.root(), self.reader.canonical_root())?
        } else {
            self.reader.config().clone()
        };

        // Check containment on `target` before scanning or writing.
        let _ = verify_contained_path(self.reader.canonical_root(), self.reader.root(), &target)?;

        // Scan existing bundle files for cross-OS case collisions (SPEC §6) and exact duplicates.
        let existing_files = walk_bundle_files(self.reader.canonical_root(), self.reader.root())?;
        reject_case_collision(existing_files.iter().map(|(path, _)| path), &target)?;
        if !req.overwrite
            && existing_files
                .iter()
                .any(|(existing, _)| *existing == target)
        {
            return Err(StoreError::AlreadyExists { path: target });
        }

        let generated_by = req
            .actor
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                active_config
                    .default_actor
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or(DEFAULT_FALLBACK_ACTOR)
            .to_owned();

        let stale_after = if let Some(explicit) = req.stale_after {
            Some(explicit)
        } else if let Some(ttl) = req.ttl {
            Some(ttl.stale_after_from(now)?)
        } else if let Some(raw_ttl) = active_config.ttl_for_type(&req.concept_type) {
            Some(TtlDuration::parse(raw_ttl)?.stale_after_from(now)?)
        } else {
            None
        };

        let spec = NewConceptSpec {
            type_name: req.concept_type.clone(),
            title: req.title.clone(),
            description: req.description.clone(),
            resource: req.resource.clone(),
            tags: req.tags.clone(),
            status: req.status.clone(),
            generated_by: Some(generated_by.clone()),
            stale_after,
            runtime: req.runtime.clone(),
            computation_language: req.computation_language.clone(),
        };

        let rendered = render_new_concept(&spec, now)?;
        let full_path = self.write_atomic(&target, &rendered)?;

        let updated_index = if req.update_index || active_config.auto_update_index {
            Some(self.regenerate_directory_index(target.parent_dir())?)
        } else {
            None
        };

        let updated_log = if req.update_log || active_config.auto_update_log {
            let log_rel = BundleRelPath::new("log.md")?;
            let existing_log = self.read_optional_text(&log_rel)?;
            let href = relative_link(&log_rel, &target);
            let display_label = req
                .title
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| concept_id.as_str());
            let escaped = escape_link_text(display_label);
            let entry_md = format!("Created {} [{escaped}]({href}).", req.concept_type.trim());
            let new_log =
                prepend_log_entry(existing_log.as_deref(), now.date(), "Creation", &entry_md);
            let _ = self.write_atomic(&log_rel, &new_log)?;
            Some(log_rel)
        } else {
            None
        };

        Ok(CreatedConcept {
            path: target,
            full_path,
            concept_id,
            generated_by,
            stale_after,
            updated_index,
            updated_log,
        })
    }

    /// Apply deterministic byte-range replacements across multiple bundle files atomically
    /// (powers `okf lint --fix`).
    ///
    /// `plan` offsets index into `expected_originals[path]`, the bytes the plan was computed
    /// from. Every file is re-read and compared with its expected original, and every edit is
    /// validated in memory, before any file is written. Returns the sorted list of modified paths.
    ///
    /// # Errors
    /// Returns [`StoreError::ConcurrentModification`] if a planned file is missing from
    /// `expected_originals` or its bytes on disk differ from it, and other [`StoreError`]s if any
    /// file cannot be read, any byte range is invalid or overlapping, or any atomic write fails.
    pub fn apply_replacements(
        &self,
        expected_originals: &BTreeMap<BundleRelPath, String>,
        plan: &BTreeMap<BundleRelPath, Vec<(Range<usize>, String)>>,
    ) -> Result<Vec<BundleRelPath>, StoreError> {
        let mut staged: Vec<(BundleRelPath, String)> = Vec::new();
        for (path, edits) in plan {
            if edits.is_empty() {
                continue;
            }
            let current = self.reader.read_text(path)?;
            let Some(expected) = expected_originals.get(path).filter(|e| **e == current) else {
                return Err(StoreError::ConcurrentModification { path: path.clone() });
            };
            let rewritten = apply_byte_replacements(expected, edits)?;
            staged.push((path.clone(), rewritten));
        }

        let mut written = Vec::with_capacity(staged.len());
        for (path, content) in staged {
            let _ = self.write_atomic(&path, &content)?;
            written.push(path);
        }
        Ok(written)
    }

    fn regenerate_directory_index(&self, dir: Option<&str>) -> Result<BundleRelPath, StoreError> {
        let (index_rel, is_root) = match dir {
            None => (BundleRelPath::new("index.md")?, true),
            Some(d) => (BundleRelPath::new(&format!("{d}/index.md"))?, false),
        };
        let existing_index = self.read_optional_text(&index_rel)?;
        let entries = self.collect_dir_index_entries(dir, &index_rel)?;
        let fallback_meta = is_root.then(|| RootIndexMeta {
            okf_version: Some("0.3".to_owned()),
            ..RootIndexMeta::default()
        });
        let rendered = render_or_update_index(
            existing_index.as_deref(),
            is_root,
            fallback_meta.as_ref(),
            &entries,
        )?;
        let _ = self.write_atomic(&index_rel, &rendered)?;
        Ok(index_rel)
    }

    fn collect_dir_index_entries(
        &self,
        dir: Option<&str>,
        index_rel: &BundleRelPath,
    ) -> Result<Vec<IndexEntry>, StoreError> {
        let files = walk_bundle_files(self.reader.canonical_root(), self.reader.root())?;
        let mut entries = Vec::new();

        for (rel_path, full_path) in files {
            if !rel_path.is_markdown() || rel_path.is_reserved() || rel_path.parent_dir() != dir {
                continue;
            }
            let raw = std::fs::read_to_string(full_path.as_std_path()).map_err(|source| {
                StoreError::Io {
                    path: full_path,
                    source,
                }
            })?;
            let parsed = parse_frontmatter_only(&rel_path, &raw);
            let BundleEntry::Concept(doc) = parsed.entry else {
                continue;
            };
            let fallback_title = rel_path
                .file_name()
                .strip_suffix(".md")
                .unwrap_or_else(|| doc.id.as_str());
            let title = doc
                .frontmatter
                .title
                .unwrap_or_else(|| fallback_title.to_owned());
            let target = relative_link(index_rel, &rel_path);
            entries.push(IndexEntry {
                section: doc.frontmatter.type_name,
                title,
                target,
                description: doc.frontmatter.description,
            });
        }

        Ok(entries)
    }

    fn read_optional_text(&self, path: &BundleRelPath) -> Result<Option<String>, StoreError> {
        let full = verify_contained_path(self.reader.canonical_root(), self.reader.root(), path)?;
        match std::fs::read_to_string(full.as_std_path()) {
            Ok(text) => Ok(Some(text)),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(source) => Err(StoreError::Io { path: full, source }),
        }
    }

    fn verify_root_config_contained(&self) -> Result<Utf8PathBuf, StoreError> {
        let cfg_path = self.root().join(CONFIG_FILE_NAME);
        match std::fs::symlink_metadata(cfg_path.as_std_path()) {
            Ok(meta) => match std::fs::canonicalize(cfg_path.as_std_path()) {
                Ok(canon) => {
                    if !canon.starts_with(self.reader.canonical_root()) {
                        return Err(StoreError::SymlinkEscapesBundle { path: cfg_path });
                    }
                }
                Err(source) => {
                    if meta.file_type().is_symlink()
                        && dangling_symlink_escapes(self.reader.canonical_root(), &cfg_path)
                    {
                        return Err(StoreError::SymlinkEscapesBundle { path: cfg_path });
                    }
                    return Err(StoreError::Io {
                        path: cfg_path,
                        source,
                    });
                }
            },
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(source) => {
                return Err(StoreError::Io {
                    path: cfg_path,
                    source,
                });
            }
        }
        Ok(cfg_path)
    }

    fn write_dest_atomic(
        &self,
        dest_path: &Utf8Path,
        content: &str,
    ) -> Result<Utf8PathBuf, StoreError> {
        let parent_dir = dest_path.parent().unwrap_or_else(|| self.reader.root());
        if !parent_dir.exists() {
            std::fs::create_dir_all(parent_dir.as_std_path()).map_err(|source| StoreError::Io {
                path: parent_dir.to_path_buf(),
                source,
            })?;
        }

        let parent_canon =
            std::fs::canonicalize(parent_dir.as_std_path()).map_err(|source| StoreError::Io {
                path: parent_dir.to_path_buf(),
                source,
            })?;
        if !parent_canon.starts_with(self.reader.canonical_root()) {
            return Err(StoreError::SymlinkEscapesBundle {
                path: parent_dir.to_path_buf(),
            });
        }

        let mut tmp =
            NamedTempFile::new_in(parent_dir.as_std_path()).map_err(|source| StoreError::Io {
                path: parent_dir.to_path_buf(),
                source,
            })?;
        tmp.write_all(content.as_bytes())
            .map_err(|source| StoreError::Io {
                path: dest_path.to_path_buf(),
                source,
            })?;
        tmp.flush().map_err(|source| StoreError::Io {
            path: dest_path.to_path_buf(),
            source,
        })?;
        tmp.as_file().sync_all().map_err(|source| StoreError::Io {
            path: dest_path.to_path_buf(),
            source,
        })?;
        let _ = tmp
            .persist(dest_path.as_std_path())
            .map_err(|err| StoreError::Io {
                path: dest_path.to_path_buf(),
                source: err.error,
            })?;

        Ok(dest_path.to_path_buf())
    }
}

/// Reject `target` when it, or one of its directories, differs only by case from an existing
/// path (SPEC §6 cross-OS safety).
fn reject_case_collision<'a>(
    existing: impl Iterator<Item = &'a BundleRelPath>,
    target: &'a BundleRelPath,
) -> Result<(), StoreError> {
    let is_requested =
        |spelling: &str| target.as_str() == spelling || target.is_inside_dir(spelling);
    for collision in case_collisions(existing.chain(std::iter::once(target))) {
        if !collision.variants.iter().any(|(s, _)| is_requested(s)) {
            continue;
        }
        if let Some((_, existing)) = collision.variants.iter().find(|(s, _)| !is_requested(s)) {
            return Err(StoreError::CaseCollision {
                existing: (*existing).clone(),
                requested: target.clone(),
            });
        }
    }
    Ok(())
}

fn non_blank_owned(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}
