//! Cross-platform OS path conversion, bundle root discovery, and symlink containment checks.

use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

use camino::{Utf8Path, Utf8PathBuf};
use okf_core::{BundleEntry, BundleRelPath, parse_frontmatter_only};

use crate::config::CONFIG_FILE_NAME;
use crate::error::StoreError;

/// Walk upward from `start` looking for an OKF bundle root.
///
/// A directory is recognized as a bundle root when it contains either:
/// - `.okf.toml`, or
/// - an `index.md` whose parsed frontmatter declares `okf_version` (SPEC §8.1).
///
/// Subdirectory `index.md` files (which have no `okf_version`) are skipped so discovery
/// from nested folders finds the true bundle root.
///
/// # Errors
/// Returns [`StoreError::BundleNotFound`] when no ancestor directory qualifies, or
/// [`StoreError::NonUtf8Path`] / [`StoreError::Io`] if a relative starting path cannot be
/// resolved.
pub fn discover_bundle_root(start: &Utf8Path) -> Result<Utf8PathBuf, StoreError> {
    let search_start = if start.is_absolute() {
        normalize_utf8_lexical(start)
    } else {
        resolve_relative_start(start)?
    };

    let initial_dir = if std::fs::metadata(search_start.as_std_path()).is_ok_and(|m| m.is_file()) {
        search_start
            .parent()
            .map_or_else(|| search_start.clone(), Utf8Path::to_path_buf)
    } else {
        search_start
    };

    for candidate in initial_dir.ancestors() {
        if candidate.as_str().is_empty() {
            break;
        }
        if std::fs::metadata(candidate.as_std_path()).is_ok_and(|m| m.is_dir())
            && is_bundle_root_dir(candidate)?
        {
            return Ok(candidate.to_path_buf());
        }
    }

    Err(StoreError::BundleNotFound {
        start: start.to_path_buf(),
    })
}

fn is_bundle_root_dir(dir: &Utf8Path) -> Result<bool, StoreError> {
    let cfg_path = dir.join(CONFIG_FILE_NAME);
    if std::fs::metadata(cfg_path.as_std_path()).is_ok_and(|m| m.is_file()) {
        return Ok(true);
    }

    let index_path = dir.join("index.md");
    if std::fs::metadata(index_path.as_std_path()).is_ok_and(|m| m.is_file())
        && let Ok(raw) = std::fs::read_to_string(index_path.as_std_path())
    {
        let index_rel = BundleRelPath::new("index.md")?;
        let parsed = parse_frontmatter_only(&index_rel, &raw);
        if let BundleEntry::RootIndex(doc) = &parsed.entry
            && doc
                .meta
                .as_ref()
                .is_some_and(|meta| meta.okf_version.is_some())
        {
            return Ok(true);
        }
    }

    Ok(false)
}

fn normalize_utf8_lexical(path: &Utf8Path) -> Utf8PathBuf {
    let mut out = PathBuf::new();
    for comp in path.as_std_path().components() {
        match comp {
            Component::Prefix(p) => out.push(p.as_os_str()),
            Component::RootDir => out.push(comp.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                let _ = out.pop();
            }
            Component::Normal(seg) => out.push(seg),
        }
    }
    Utf8PathBuf::from_path_buf(out).unwrap_or_else(|_| path.to_path_buf())
}

fn resolve_relative_start(start: &Utf8Path) -> Result<Utf8PathBuf, StoreError> {
    let mut existing = start;
    let mut tail: Vec<&str> = Vec::new();

    loop {
        let probe = if existing.as_str().is_empty() {
            Utf8Path::new(".")
        } else {
            existing
        };
        if std::fs::metadata(probe.as_std_path()).is_ok() {
            let canonical =
                std::fs::canonicalize(probe.as_std_path()).map_err(|source| StoreError::Io {
                    path: probe.to_path_buf(),
                    source,
                })?;
            let clean = strip_windows_verbatim_prefix(canonical);
            let mut utf8 = Utf8PathBuf::from_path_buf(clean)
                .map_err(|path| StoreError::NonUtf8Path { path })?;
            for seg in tail.into_iter().rev() {
                utf8.push(seg);
            }
            return Ok(normalize_utf8_lexical(&utf8));
        }

        let Some(file_name) = existing.file_name() else {
            return Err(StoreError::BundleNotFound {
                start: start.to_path_buf(),
            });
        };
        tail.push(file_name);
        existing = existing.parent().unwrap_or_else(|| Utf8Path::new(""));
    }
}

fn strip_windows_verbatim_prefix(path: PathBuf) -> PathBuf {
    if let Some(s) = path.to_str()
        && let Some(stripped) = s.strip_prefix(r"\\?\")
        && !stripped.starts_with(r"UNC\")
    {
        return PathBuf::from(stripped);
    }
    path
}

/// Convert an OS-relative user input path (POSIX `/` or Windows `\`) into a validated
/// [`BundleRelPath`].
///
/// Converts `\` to `/`, strips leading `./` prefixes, rejects empty strings, leading `/`,
/// Windows drive prefixes (`C:...`), and `.` or `..` segments.
///
/// # Errors
/// Returns [`StoreError::InvalidOsRelPath`] or [`StoreError::Core`] when `raw` is empty,
/// rooted, has a Windows drive prefix, climbs out with `..`, or otherwise violates
/// [`BundleRelPath`] invariants.
pub fn normalize_os_rel_input(raw: &str) -> Result<BundleRelPath, StoreError> {
    if raw.is_empty() {
        return Err(StoreError::InvalidOsRelPath {
            raw: raw.to_owned(),
            reason: "empty path",
        });
    }
    if raw.contains('\0') {
        return Err(StoreError::InvalidOsRelPath {
            raw: raw.to_owned(),
            reason: "contains a NUL byte",
        });
    }
    if has_windows_drive_prefix(raw) {
        return Err(StoreError::InvalidOsRelPath {
            raw: raw.to_owned(),
            reason: "Windows drive prefix is not allowed in a bundle-relative path",
        });
    }

    let unified = raw.replace('\\', "/");
    if unified.starts_with('/') {
        return Err(StoreError::InvalidOsRelPath {
            raw: raw.to_owned(),
            reason: "leading '/' or '\\' is not allowed in a bundle-relative path",
        });
    }

    let mut stripped = unified.as_str();
    while let Some(rest) = stripped.strip_prefix("./") {
        stripped = rest;
    }

    if has_windows_drive_slash_prefix(stripped) {
        return Err(StoreError::InvalidOsRelPath {
            raw: raw.to_owned(),
            reason: "Windows drive prefix is not allowed in a bundle-relative path",
        });
    }

    Ok(BundleRelPath::new(stripped)?)
}

/// Normalize a concept target [`BundleRelPath`] for `okf new`:
/// - rejects dot-prefixed hidden paths (SPEC §3.2 rule 4),
/// - auto-appends `.md` when no extension was given,
/// - rejects non-`.md` extensions, and
/// - rejects reserved filenames `index.md` and `log.md` (SPEC §3.1).
///
/// # Errors
/// Returns [`StoreError::HiddenPath`], [`StoreError::InvalidConceptPath`],
/// [`StoreError::ReservedPath`], or [`StoreError::Core`].
pub fn normalize_concept_target(target: &BundleRelPath) -> Result<BundleRelPath, StoreError> {
    if target.is_hidden() {
        return Err(StoreError::HiddenPath {
            path: target.clone(),
        });
    }

    let with_md = if target.is_markdown() {
        target.clone()
    } else if target.extension().is_none() {
        BundleRelPath::new(&format!("{}.md", target.as_str()))?
    } else {
        return Err(StoreError::InvalidConceptPath {
            path: target.clone(),
            reason: "concept path must have a `.md` extension",
        });
    };

    if with_md.is_reserved() {
        return Err(StoreError::ReservedPath { path: with_md });
    }

    Ok(with_md)
}

/// Convenience helper combining [`normalize_os_rel_input`] and [`normalize_concept_target`].
///
/// For example, `"projects\\okf\\note"` normalizes to `"projects/okf/note.md"`.
///
/// # Errors
/// Returns [`StoreError`] if the input is not a valid concept path.
pub fn normalize_concept_rel_input(raw: &str) -> Result<BundleRelPath, StoreError> {
    let rel = normalize_os_rel_input(raw)?;
    normalize_concept_target(&rel)
}

fn has_windows_drive_prefix(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

fn has_windows_drive_slash_prefix(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'/'
}

/// Verify that `rel` under `bundle_root` does not cross a hidden dot-segment or escape
/// `canonical_root` via any existing ancestor or leaf symlink.
///
/// Works for both existing paths (reads) and not-yet-created paths (atomic writes).
pub(crate) fn verify_contained_path(
    canonical_root: &Path,
    bundle_root: &Utf8Path,
    rel: &BundleRelPath,
) -> Result<Utf8PathBuf, StoreError> {
    if rel.is_hidden() {
        return Err(StoreError::HiddenPath { path: rel.clone() });
    }

    let mut current = bundle_root.to_path_buf();
    for segment in rel.as_str().split('/') {
        current.push(segment);
        match std::fs::symlink_metadata(current.as_std_path()) {
            Ok(meta) => match std::fs::canonicalize(current.as_std_path()) {
                Ok(canon) => {
                    if !canon.starts_with(canonical_root) {
                        return Err(StoreError::SymlinkEscapesBundle { path: current });
                    }
                }
                Err(source) => {
                    if meta.file_type().is_symlink()
                        && dangling_symlink_escapes(canonical_root, &current)
                    {
                        return Err(StoreError::SymlinkEscapesBundle { path: current });
                    }
                    return Err(StoreError::Io {
                        path: current,
                        source,
                    });
                }
            },
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                // Deepest existing ancestor is verified inside `canonical_root`, and
                // `BundleRelPath` guarantees remaining segments contain no `.` or `..`.
                return Ok(bundle_root.join(rel.as_str()));
            }
            Err(source) => {
                return Err(StoreError::Io {
                    path: current,
                    source,
                });
            }
        }
    }

    Ok(current)
}

/// Walk all non-hidden files inside `bundle_root`, verifying every entry stays inside
/// `canonical_root` and returning `(BundleRelPath, Utf8PathBuf)` sorted by `BundleRelPath`.
pub(crate) fn walk_bundle_files(
    canonical_root: &Path,
    bundle_root: &Utf8Path,
) -> Result<Vec<(BundleRelPath, Utf8PathBuf)>, StoreError> {
    walk_bundle_files_under(canonical_root, bundle_root, None)
}

/// Like [`walk_bundle_files`], but only files inside directory `scope` are returned and
/// directories that cannot contain it are never entered.
pub(crate) fn walk_bundle_files_under(
    canonical_root: &Path,
    bundle_root: &Utf8Path,
    scope: Option<&BundleRelPath>,
) -> Result<Vec<(BundleRelPath, Utf8PathBuf)>, StoreError> {
    let mut active_ancestors = BTreeSet::new();
    active_ancestors.insert(canonical_root.to_path_buf());
    let mut files = Vec::new();
    walk_dir_recursive(
        canonical_root,
        bundle_root,
        "",
        scope.map(BundleRelPath::as_str),
        &mut active_ancestors,
        &mut files,
    )?;
    files.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(files)
}

fn walk_dir_recursive(
    canonical_root: &Path,
    dir_full: &Utf8Path,
    rel_prefix: &str,
    scope: Option<&str>,
    active_ancestors: &mut BTreeSet<PathBuf>,
    out: &mut Vec<(BundleRelPath, Utf8PathBuf)>,
) -> Result<(), StoreError> {
    let entries = std::fs::read_dir(dir_full.as_std_path()).map_err(|source| StoreError::Io {
        path: dir_full.to_path_buf(),
        source,
    })?;

    for entry_res in entries {
        let entry = entry_res.map_err(|source| StoreError::Io {
            path: dir_full.to_path_buf(),
            source,
        })?;
        let os_name = entry.file_name();
        let Some(name) = os_name.to_str() else {
            return Err(StoreError::NonUtf8Path { path: entry.path() });
        };

        // SPEC §3.2 rule 4: skip any file or directory starting with `.`
        if name.starts_with('.') {
            continue;
        }

        let child_rel = if rel_prefix.is_empty() {
            name.to_owned()
        } else {
            format!("{rel_prefix}/{name}")
        };
        let inside_scope = scope.is_none_or(|dir| {
            child_rel
                .strip_prefix(dir)
                .is_some_and(|rest| rest.starts_with('/'))
        });
        let toward_scope = scope.is_some_and(|dir| {
            dir == child_rel
                || dir
                    .strip_prefix(child_rel.as_str())
                    .is_some_and(|rest| rest.starts_with('/'))
        });
        if !inside_scope && !toward_scope {
            continue;
        }

        let child_full = dir_full.join(name);
        let file_type = entry.file_type().map_err(|source| StoreError::Io {
            path: child_full.clone(),
            source,
        })?;

        let canon = match std::fs::canonicalize(child_full.as_std_path()) {
            Ok(canon) => {
                if !canon.starts_with(canonical_root) {
                    return Err(StoreError::SymlinkEscapesBundle { path: child_full });
                }
                canon
            }
            Err(source) => {
                if file_type.is_symlink() && dangling_symlink_escapes(canonical_root, &child_full) {
                    return Err(StoreError::SymlinkEscapesBundle { path: child_full });
                }
                return Err(StoreError::Io {
                    path: child_full,
                    source,
                });
            }
        };

        let target_meta =
            std::fs::metadata(child_full.as_std_path()).map_err(|source| StoreError::Io {
                path: child_full.clone(),
                source,
            })?;

        if target_meta.is_dir() {
            if !active_ancestors.insert(canon.clone()) {
                return Err(StoreError::SymlinkLoop { path: child_full });
            }
            let res = walk_dir_recursive(
                canonical_root,
                &child_full,
                &child_rel,
                scope,
                active_ancestors,
                out,
            );
            active_ancestors.remove(&canon);
            res?;
        } else if target_meta.is_file() && inside_scope {
            let rel = BundleRelPath::new(&child_rel)?;
            out.push((rel, child_full));
        }
    }

    Ok(())
}

/// Determine whether a broken/dangling symlink at `link_path` resolves outside `canonical_root`.
pub(crate) fn dangling_symlink_escapes(canonical_root: &Path, link_path: &Utf8Path) -> bool {
    let Ok(raw_target) = std::fs::read_link(link_path.as_std_path()) else {
        return true;
    };
    let Some(parent) = link_path.parent() else {
        return true;
    };
    let Ok(parent_canon) = std::fs::canonicalize(parent.as_std_path()) else {
        return true;
    };

    let combined = if raw_target.is_absolute() {
        raw_target
    } else {
        parent_canon.join(raw_target)
    };

    let normalized = normalize_std_lexical(&combined);
    let resolved = canonicalize_with_existing_ancestor(&normalized);
    !resolved.starts_with(canonical_root)
}

fn normalize_std_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::Prefix(p) => out.push(p.as_os_str()),
            Component::RootDir => out.push(comp.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                let _ = out.pop();
            }
            Component::Normal(seg) => out.push(seg),
        }
    }
    out
}

fn canonicalize_with_existing_ancestor(path: &Path) -> PathBuf {
    let mut cur = path;
    let mut tail = Vec::new();
    loop {
        if let Ok(mut canon) = std::fs::canonicalize(cur) {
            for seg in tail.into_iter().rev() {
                canon.push(seg);
            }
            return canon;
        }
        let Some(name) = cur.file_name() else {
            return path.to_path_buf();
        };
        tail.push(name.to_os_string());
        let Some(parent) = cur.parent() else {
            return path.to_path_buf();
        };
        cur = parent;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_windows_and_posix_relative_inputs() {
        assert_eq!(
            normalize_os_rel_input("projects\\okf-toolbook\\architecture.md")
                .unwrap()
                .as_str(),
            "projects/okf-toolbook/architecture.md"
        );
        assert_eq!(
            normalize_os_rel_input(".\\projects\\okf\\note.md")
                .unwrap()
                .as_str(),
            "projects/okf/note.md"
        );
        assert_eq!(
            normalize_os_rel_input("././notes/auth.md")
                .unwrap()
                .as_str(),
            "notes/auth.md"
        );
        assert_eq!(
            normalize_concept_rel_input("projects\\okf\\note")
                .unwrap()
                .as_str(),
            "projects/okf/note.md"
        );
    }

    #[test]
    fn rejects_escaping_rooted_and_drive_inputs() {
        for bad in [
            "",
            ".",
            "./",
            ".\\",
            "..\\outside.md",
            "../outside.md",
            "projects\\..\\..\\outside.md",
            "/etc/passwd",
            "\\Windows\\System32\\drivers\\etc\\hosts",
            "\\\\server\\share\\note.md",
            "C:\\Vault\\note.md",
            "c:/Vault/note.md",
            "D:note.md",
            ".\\C:\\Vault\\note.md",
            "notes\\trailing\\",
        ] {
            assert!(
                normalize_os_rel_input(bad).is_err(),
                "expected {bad:?} to be rejected"
            );
        }
    }

    #[test]
    fn rejects_reserved_hidden_and_non_md_concept_targets() {
        for reserved in [
            "index",
            "index.md",
            "sub\\index",
            "sub/index.md",
            "log",
            "log.md",
            "a/log.md",
        ] {
            assert!(
                matches!(
                    normalize_concept_rel_input(reserved),
                    Err(StoreError::ReservedPath { .. })
                ),
                "expected {reserved:?} to fail as reserved"
            );
        }

        assert!(matches!(
            normalize_concept_rel_input(".obsidian\\workspace"),
            Err(StoreError::HiddenPath { .. })
        ));
        assert!(matches!(
            normalize_concept_rel_input("assets\\diagram.png"),
            Err(StoreError::InvalidConceptPath { .. })
        ));
    }
}
