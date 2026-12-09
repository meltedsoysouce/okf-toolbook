//! Read-only bundle handle (`BundleReader`) for `okf-lint` and `okf-search`.

use std::collections::{BTreeMap, BTreeSet};
use std::io::BufRead as _;
use std::path::{Path, PathBuf};

use camino::{Utf8Path, Utf8PathBuf};
use okf_core::{BundleRelPath, BundleSnapshot, ParsedFile, parse_file, parse_frontmatter_only};

use crate::config::{IgnoreGlobSet, VaultConfig};
use crate::error::StoreError;
use crate::path_io::{
    discover_bundle_root, verify_contained_path, walk_bundle_files, walk_bundle_files_under,
};

/// A full in-memory load of an OKF bundle produced by [`BundleReader::load_bundle`].
#[derive(Debug, Clone, Default)]
pub struct LoadedBundle {
    /// Parsed Markdown files and non-Markdown asset paths.
    pub snapshot: BundleSnapshot,
    /// Raw UTF-8 text of every `.md` file in the bundle, keyed by path.
    pub raw_markdown: BTreeMap<BundleRelPath, String>,
    /// Every `.md` path in the bundle that matched [`VaultConfig::ignore_globs`].
    pub ignored_paths: BTreeSet<BundleRelPath>,
}

/// Lightweight frontmatter scan record produced by [`BundleReader::scan_frontmatters`].
#[derive(Debug, Clone, PartialEq)]
pub struct FrontmatterRecord {
    /// Normalized bundle-relative path.
    pub path: BundleRelPath,
    /// Frontmatter-only classification (`markdown` body analysis is `None`).
    pub parsed: ParsedFile,
    /// Raw UTF-8 file text so `okf-search` can run `grep-searcher` without re-reading disk.
    pub raw_text: String,
}

/// Read-only filesystem handle to an OKF bundle root.
#[derive(Debug, Clone)]
pub struct BundleReader {
    root: Utf8PathBuf,
    canonical_root: PathBuf,
    config: VaultConfig,
    ignore_matcher: IgnoreGlobSet,
}

impl BundleReader {
    /// Open an explicit bundle root directory (e.g. `--bundle <dir>`), even if it has not yet
    /// been initialized with `index.md` or `.okf.toml`.
    ///
    /// # Errors
    /// Returns [`StoreError::Io`] if `explicit_root` does not exist or cannot be canonicalized,
    /// [`StoreError::NotADirectory`] if it is not a directory, or a configuration error if
    /// `.okf.toml` is malformed.
    pub fn open(explicit_root: &Utf8Path) -> Result<Self, StoreError> {
        let meta =
            std::fs::metadata(explicit_root.as_std_path()).map_err(|source| StoreError::Io {
                path: explicit_root.to_path_buf(),
                source,
            })?;
        if !meta.is_dir() {
            return Err(StoreError::NotADirectory {
                path: explicit_root.to_path_buf(),
            });
        }

        let canonical_root =
            std::fs::canonicalize(explicit_root.as_std_path()).map_err(|source| {
                StoreError::Io {
                    path: explicit_root.to_path_buf(),
                    source,
                }
            })?;
        let config = VaultConfig::load_with_canonical_root(explicit_root, &canonical_root)?;
        let ignore_matcher = config.compile_ignores()?;

        Ok(Self {
            root: explicit_root.to_path_buf(),
            canonical_root,
            config,
            ignore_matcher,
        })
    }

    /// Discover the bundle root walking upward from `start` and open it.
    ///
    /// # Errors
    /// Returns [`StoreError::BundleNotFound`] if no bundle root is found, or any error from
    /// [`Self::open`].
    pub fn discover(start: &Utf8Path) -> Result<Self, StoreError> {
        let root = discover_bundle_root(start)?;
        Self::open(&root)
    }

    /// The bundle root path as opened.
    #[must_use]
    pub fn root(&self) -> &Utf8Path {
        &self.root
    }

    /// Canonical OS path of the bundle root used for symlink containment checks.
    #[must_use]
    pub(crate) fn canonical_root(&self) -> &Path {
        &self.canonical_root
    }

    /// Vault configuration loaded from `<root>/.okf.toml` (or defaults when absent).
    #[must_use]
    pub fn config(&self) -> &VaultConfig {
        &self.config
    }

    /// Whether `path` matches any pattern in [`VaultConfig::ignore_globs`].
    #[must_use]
    pub fn is_ignored(&self, path: &BundleRelPath) -> bool {
        self.ignore_matcher.is_match(path)
    }

    /// Read a single UTF-8 text file inside the bundle after verifying dot-path and
    /// canonical symlink containment boundaries.
    ///
    /// # Errors
    /// Returns [`StoreError::HiddenPath`] if `path` has a dot-prefixed segment,
    /// [`StoreError::SymlinkEscapesBundle`] if any path component escapes the bundle root,
    /// or [`StoreError::Io`] if the file cannot be read as UTF-8.
    pub fn read_text(&self, path: &BundleRelPath) -> Result<String, StoreError> {
        let full = verify_contained_path(&self.canonical_root, &self.root, path)?;
        std::fs::read_to_string(full.as_std_path())
            .map_err(|source| StoreError::Io { path: full, source })
    }

    /// Load the entire bundle into memory: parse all `.md` files with [`okf_core::parse_file`],
    /// register all non-`.md` files as assets, retain raw UTF-8 Markdown contents, and collect
    /// ignored `.md` paths matching `config.ignore_globs`.
    ///
    /// # Errors
    /// Returns [`StoreError`] if traversal encounters a non-UTF-8 filename, an escaping symlink,
    /// a directory symlink loop, or an unreadable `.md` file.
    pub fn load_bundle(&self) -> Result<LoadedBundle, StoreError> {
        let files = walk_bundle_files(&self.canonical_root, &self.root)?;
        let mut snapshot = BundleSnapshot::new();
        let mut raw_markdown = BTreeMap::new();
        let mut ignored_paths = BTreeSet::new();

        for (rel_path, full_path) in files {
            if rel_path.is_markdown() {
                let raw = std::fs::read_to_string(full_path.as_std_path()).map_err(|source| {
                    StoreError::Io {
                        path: full_path,
                        source,
                    }
                })?;
                let parsed = parse_file(&rel_path, &raw);
                if self.is_ignored(&rel_path) {
                    ignored_paths.insert(rel_path.clone());
                }
                snapshot.insert_file(parsed);
                raw_markdown.insert(rel_path, raw);
            } else {
                snapshot.insert_asset(rel_path);
            }
        }

        Ok(LoadedBundle {
            snapshot,
            raw_markdown,
            ignored_paths,
        })
    }

    /// Lightweight frontmatter-only scan over all `.md` files in deterministic
    /// [`BundleRelPath`] order, keeping the raw text (powers `okf grep`).
    ///
    /// # Errors
    /// Returns [`StoreError`] if traversal encounters a non-UTF-8 filename, an escaping symlink,
    /// a directory symlink loop, or an unreadable `.md` file.
    pub fn scan_frontmatters(&self) -> Result<Vec<FrontmatterRecord>, StoreError> {
        let files = walk_bundle_files(&self.canonical_root, &self.root)?;
        let mut records = Vec::new();

        for (rel_path, full_path) in files {
            if !rel_path.is_markdown() {
                continue;
            }
            let raw_text = std::fs::read_to_string(full_path.as_std_path()).map_err(|source| {
                StoreError::Io {
                    path: full_path,
                    source,
                }
            })?;
            let parsed = parse_frontmatter_only(&rel_path, &raw_text);
            records.push(FrontmatterRecord {
                path: rel_path,
                parsed,
                raw_text,
            });
        }

        Ok(records)
    }

    /// Frontmatter-only parse of every `.md` file, reading each file only up to the line that
    /// closes its leading `---` block (powers `okf ls`). Markdown bodies are never read.
    ///
    /// With `folder_prefix`, only files inside that directory are returned and directories
    /// that cannot contain it are not traversed.
    ///
    /// # Errors
    /// Returns [`StoreError`] if traversal encounters a non-UTF-8 filename, an escaping symlink,
    /// a directory symlink loop, or an unreadable or non-UTF-8 frontmatter block.
    pub fn scan_frontmatter_headers(
        &self,
        folder_prefix: Option<&BundleRelPath>,
    ) -> Result<Vec<ParsedFile>, StoreError> {
        let files = walk_bundle_files_under(&self.canonical_root, &self.root, folder_prefix)?;
        let mut parsed = Vec::new();
        for (rel_path, full_path) in files {
            if !rel_path.is_markdown() {
                continue;
            }
            let header = read_frontmatter_header(&full_path).map_err(|source| StoreError::Io {
                path: full_path,
                source,
            })?;
            parsed.push(parse_frontmatter_only(&rel_path, &header));
        }
        Ok(parsed)
    }
}

/// The leading `---` ... `---` block of `path`, including both delimiter lines, or just the
/// first line when the file does not open a frontmatter block.
fn read_frontmatter_header(path: &Utf8Path) -> std::io::Result<String> {
    let mut reader = std::io::BufReader::new(std::fs::File::open(path.as_std_path())?);
    let mut header = String::new();
    reader.read_line(&mut header)?;
    let opener = header.strip_prefix('\u{feff}').unwrap_or(&header);
    if opener != "---\n" && opener != "---\r\n" {
        return Ok(header);
    }
    loop {
        let start = header.len();
        if reader.read_line(&mut header)? == 0 || is_delimiter(&header[start..]) {
            return Ok(header);
        }
    }
}

fn is_delimiter(line: &str) -> bool {
    let line = line.strip_suffix('\n').unwrap_or(line);
    line.strip_suffix('\r').unwrap_or(line) == "---"
}
