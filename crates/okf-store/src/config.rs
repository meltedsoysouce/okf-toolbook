//! Vault-local `.okf.toml` configuration and deterministic POSIX glob matching.

use std::collections::BTreeMap;
use std::path::Path;

use camino::Utf8Path;
use okf_core::BundleRelPath;
use serde::{Deserialize, Serialize};

use crate::error::StoreError;

/// File name of the optional vault-local configuration at the bundle root.
pub const CONFIG_FILE_NAME: &str = ".okf.toml";

/// Vault-local configuration loaded from `<bundle_root>/.okf.toml`.
///
/// Because `.okf.toml` begins with `.`, OKF v0.3 §3.2 excludes it from the bundle itself.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct VaultConfig {
    /// Default actor recorded in `generated.by` when creating concepts (e.g. `"human:alice"`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_actor: Option<String>,

    /// Fallback relative TTL (e.g. `"90d"`) when no type-specific TTL matches.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_ttl: Option<String>,

    /// Per-concept-type relative TTLs (e.g. `Runbook = "90d"`), matched case-insensitively.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub type_ttls: BTreeMap<String, String>,

    /// POSIX glob patterns matched against [`BundleRelPath::as_str`] (e.g. `["daily/**", "templates/**"]`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ignore_globs: Vec<String>,

    /// Automatically update the directory `index.md` on `okf new`.
    pub auto_update_index: bool,

    /// Automatically prepend an entry to root `log.md` on `okf new`.
    pub auto_update_log: bool,
}

impl VaultConfig {
    /// Look up the configured relative TTL string for `concept_type` (case-insensitive),
    /// falling back to [`Self::default_ttl`].
    #[must_use]
    pub fn ttl_for_type(&self, concept_type: &str) -> Option<&str> {
        let trimmed = concept_type.trim();
        if let Some(exact) = self.type_ttls.get(trimmed) {
            return Some(exact.as_str());
        }
        let folded = trimmed.to_lowercase();
        self.type_ttls
            .iter()
            .find(|(key, _)| key.trim().to_lowercase() == folded)
            .map(|(_, ttl)| ttl.as_str())
            .or(self.default_ttl.as_deref())
    }

    /// Load `<bundle_root>/.okf.toml` if it exists, or return [`Self::default`] when absent.
    ///
    /// Also validates [`Self::ignore_globs`] and verifies `.okf.toml` does not escape
    /// `bundle_root` via a symlink.
    ///
    /// # Errors
    /// Returns [`StoreError`] on I/O failure, symlink escape, invalid TOML, or invalid globs.
    pub fn load(bundle_root: &Utf8Path) -> Result<Self, StoreError> {
        let canonical_root =
            std::fs::canonicalize(bundle_root.as_std_path()).map_err(|source| StoreError::Io {
                path: bundle_root.to_path_buf(),
                source,
            })?;
        Self::load_with_canonical_root(bundle_root, &canonical_root)
    }

    pub(crate) fn load_with_canonical_root(
        bundle_root: &Utf8Path,
        canonical_root: &Path,
    ) -> Result<Self, StoreError> {
        let config_path = bundle_root.join(CONFIG_FILE_NAME);
        let meta = match std::fs::symlink_metadata(config_path.as_std_path()) {
            Ok(meta) => meta,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::default());
            }
            Err(source) => {
                return Err(StoreError::Io {
                    path: config_path,
                    source,
                });
            }
        };

        let canonical_cfg = std::fs::canonicalize(config_path.as_std_path()).map_err(|source| {
            if meta.file_type().is_symlink() {
                StoreError::SymlinkEscapesBundle {
                    path: config_path.clone(),
                }
            } else {
                StoreError::Io {
                    path: config_path.clone(),
                    source,
                }
            }
        })?;
        if !canonical_cfg.starts_with(canonical_root) {
            return Err(StoreError::SymlinkEscapesBundle { path: config_path });
        }

        let raw = std::fs::read_to_string(config_path.as_std_path()).map_err(|source| {
            StoreError::Io {
                path: config_path.clone(),
                source,
            }
        })?;
        let config: Self = toml::from_str(&raw).map_err(|source| StoreError::ConfigParse {
            path: config_path,
            source,
        })?;
        let _ = config.compile_ignores()?;
        Ok(config)
    }

    /// Compile [`Self::ignore_globs`] into a deterministic POSIX glob matcher.
    ///
    /// # Errors
    /// Returns [`StoreError::InvalidGlob`] if any pattern is empty, contains `\`, or has
    /// malformed character-class brackets.
    pub fn compile_ignores(&self) -> Result<IgnoreGlobSet, StoreError> {
        IgnoreGlobSet::new(&self.ignore_globs)
    }

    /// Serialize this configuration as clean, LF-terminated TOML text.
    ///
    /// # Errors
    /// Returns [`StoreError::ConfigSerialize`] if TOML serialization fails.
    pub fn to_toml_string(&self) -> Result<String, StoreError> {
        toml::to_string_pretty(self)
            .map(|s| s.replace("\r\n", "\n"))
            .map_err(|source| StoreError::ConfigSerialize { source })
    }
}

/// Compiled set of POSIX glob patterns matched against `/`-separated [`BundleRelPath`] strings.
///
/// Supports `*` (within a path segment), `**` (zero or more path segments), `?` (one character
/// within a segment), and `[abc]` / `[a-z]` / `[!a-z]` character classes.
#[derive(Debug, Clone, Default)]
pub struct IgnoreGlobSet {
    patterns: Vec<CompiledGlob>,
}

impl IgnoreGlobSet {
    /// Compile a list of POSIX glob patterns.
    ///
    /// # Errors
    /// Returns [`StoreError::InvalidGlob`] if any pattern is malformed.
    pub fn new(raw_patterns: &[String]) -> Result<Self, StoreError> {
        let mut patterns = Vec::with_capacity(raw_patterns.len());
        for raw in raw_patterns {
            patterns.push(CompiledGlob::compile(raw)?);
        }
        Ok(Self { patterns })
    }

    /// Whether `path` matches at least one configured ignore glob.
    #[must_use]
    pub fn is_match(&self, path: &BundleRelPath) -> bool {
        self.is_match_str(path.as_str())
    }

    /// Whether a `/`-separated relative path string matches at least one configured ignore glob.
    #[must_use]
    pub fn is_match_str(&self, rel_path: &str) -> bool {
        if self.patterns.is_empty() {
            return false;
        }
        let segments: Vec<&str> = rel_path.split('/').collect();
        self.patterns
            .iter()
            .any(|pat| pat.matches_segments(&segments))
    }
}

#[derive(Debug, Clone)]
struct CompiledGlob {
    segments: Vec<SegmentPat>,
}

#[derive(Debug, Clone)]
enum SegmentPat {
    /// `**` matching zero or more path segments.
    Globstar,
    /// Matches any single non-empty path segment (used to expand trailing `dir/**` into
    /// `[dir, AnySingle, Globstar]` so `dir/**` requires at least one segment under `dir/`).
    AnySingle,
    /// Pattern matched against the characters of one path segment.
    Tokens(Vec<CharToken>),
}

#[derive(Debug, Clone)]
enum CharToken {
    /// `*` within a segment (zero or more non-`/` characters).
    Star,
    /// `?` within a segment (any single non-`/` character).
    AnyChar,
    /// Exact character.
    Literal(char),
    /// `[...]` character class.
    CharClass {
        negated: bool,
        ranges: Vec<(char, char)>,
    },
}

impl CharToken {
    fn matches_one(&self, ch: char) -> bool {
        match self {
            Self::Star => false,
            Self::AnyChar => true,
            Self::Literal(expected) => *expected == ch,
            Self::CharClass { negated, ranges } => {
                let hit = ranges.iter().any(|&(lo, hi)| ch >= lo && ch <= hi);
                if *negated { !hit } else { hit }
            }
        }
    }
}

impl CompiledGlob {
    fn compile(raw: &str) -> Result<Self, StoreError> {
        let invalid = |reason: &str| StoreError::InvalidGlob {
            pattern: raw.to_owned(),
            reason: reason.to_owned(),
        };

        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(invalid("glob pattern must not be empty"));
        }
        if trimmed.contains('\\') {
            return Err(invalid(
                "glob pattern must use '/' separators rather than '\\'",
            ));
        }

        let mut normalized = trimmed;
        while let Some(rest) = normalized.strip_prefix("./") {
            normalized = rest;
        }
        if let Some(rest) = normalized.strip_prefix('/') {
            normalized = rest;
        }
        let trailing_dir = normalized.ends_with('/');
        if trailing_dir {
            normalized = normalized.trim_end_matches('/');
        }
        if normalized.is_empty() {
            return Err(invalid("glob pattern names no path segments"));
        }

        let mut raw_parts: Vec<&str> = normalized.split('/').collect();
        if raw_parts.contains(&"") {
            return Err(invalid("glob pattern contains an empty '/' segment"));
        }
        if trailing_dir {
            raw_parts.push("**");
        }

        let mut segments: Vec<SegmentPat> = Vec::with_capacity(raw_parts.len() + 1);
        for part in raw_parts {
            if part == "**" {
                if !matches!(segments.last(), Some(SegmentPat::Globstar)) {
                    segments.push(SegmentPat::Globstar);
                }
            } else {
                segments.push(SegmentPat::Tokens(compile_segment_tokens(raw, part)?));
            }
        }

        // Convert `prefix/**` into `prefix/*/**` so `daily/**` matches files inside `daily/`
        // (`>= 1` child segment) rather than a root file literally named `daily`.
        if segments.len() >= 2 && matches!(segments.last(), Some(SegmentPat::Globstar)) {
            let insert_at = segments.len() - 1;
            segments.insert(insert_at, SegmentPat::AnySingle);
        }

        Ok(Self { segments })
    }

    fn matches_segments(&self, path_segments: &[&str]) -> bool {
        let mut pattern_pos = 0;
        let mut segment_pos = 0;
        let mut last_globstar_pattern: Option<usize> = None;
        let mut last_globstar_segment = 0;

        while segment_pos < path_segments.len() {
            if let Some(seg_pat) = self.segments.get(pattern_pos) {
                match seg_pat {
                    SegmentPat::Globstar => {
                        last_globstar_pattern = Some(pattern_pos);
                        last_globstar_segment = segment_pos;
                        pattern_pos += 1;
                        continue;
                    }
                    SegmentPat::AnySingle => {
                        pattern_pos += 1;
                        segment_pos += 1;
                        continue;
                    }
                    SegmentPat::Tokens(tokens)
                        if match_segment_tokens(tokens, path_segments[segment_pos]) =>
                    {
                        pattern_pos += 1;
                        segment_pos += 1;
                        continue;
                    }
                    SegmentPat::Tokens(_) => {}
                }
            }

            if let Some(star_pat) = last_globstar_pattern {
                last_globstar_segment += 1;
                segment_pos = last_globstar_segment;
                pattern_pos = star_pat + 1;
            } else {
                return false;
            }
        }

        while matches!(self.segments.get(pattern_pos), Some(SegmentPat::Globstar)) {
            pattern_pos += 1;
        }
        pattern_pos == self.segments.len()
    }
}

fn compile_segment_tokens(
    whole_pattern: &str,
    segment: &str,
) -> Result<Vec<CharToken>, StoreError> {
    let invalid = |reason: &str| StoreError::InvalidGlob {
        pattern: whole_pattern.to_owned(),
        reason: reason.to_owned(),
    };

    let chars: Vec<char> = segment.chars().collect();
    let mut tokens = Vec::with_capacity(chars.len());
    let mut idx = 0;

    while idx < chars.len() {
        match chars[idx] {
            '*' => {
                if !matches!(tokens.last(), Some(CharToken::Star)) {
                    tokens.push(CharToken::Star);
                }
                idx += 1;
            }
            '?' => {
                tokens.push(CharToken::AnyChar);
                idx += 1;
            }
            '[' => {
                idx += 1;
                if idx >= chars.len() {
                    return Err(invalid("unclosed '[' character class"));
                }
                let negated = matches!(chars[idx], '!' | '^');
                if negated {
                    idx += 1;
                }
                let class_start = idx;
                let mut ranges = Vec::new();
                let mut closed = false;

                while idx < chars.len() {
                    if chars[idx] == ']' && idx > class_start {
                        closed = true;
                        idx += 1;
                        break;
                    }
                    let lo = chars[idx];
                    if idx + 2 < chars.len() && chars[idx + 1] == '-' && chars[idx + 2] != ']' {
                        let hi = chars[idx + 2];
                        if lo > hi {
                            return Err(invalid("descending character range in '[...]'"));
                        }
                        ranges.push((lo, hi));
                        idx += 3;
                    } else {
                        ranges.push((lo, lo));
                        idx += 1;
                    }
                }

                if !closed || ranges.is_empty() {
                    return Err(invalid("unclosed or empty '[...]' character class"));
                }
                tokens.push(CharToken::CharClass { negated, ranges });
            }
            ch => {
                tokens.push(CharToken::Literal(ch));
                idx += 1;
            }
        }
    }

    Ok(tokens)
}

fn match_segment_tokens(tokens: &[CharToken], segment: &str) -> bool {
    let chars: Vec<char> = segment.chars().collect();
    let mut tok_idx = 0;
    let mut ch_idx = 0;
    let mut last_star_tok: Option<usize> = None;
    let mut last_star_ch = 0;

    while ch_idx < chars.len() {
        if let Some(tok) = tokens.get(tok_idx) {
            if matches!(tok, CharToken::Star) {
                last_star_tok = Some(tok_idx);
                last_star_ch = ch_idx;
                tok_idx += 1;
                continue;
            }
            if tok.matches_one(chars[ch_idx]) {
                tok_idx += 1;
                ch_idx += 1;
                continue;
            }
        }

        if let Some(star_tok) = last_star_tok {
            last_star_ch += 1;
            ch_idx = last_star_ch;
            tok_idx = star_tok + 1;
        } else {
            return false;
        }
    }

    while matches!(tokens.get(tok_idx), Some(CharToken::Star)) {
        tok_idx += 1;
    }
    tok_idx == tokens.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(raw: &str) -> BundleRelPath {
        BundleRelPath::new(raw).unwrap()
    }

    #[test]
    fn ttl_lookup_is_case_insensitive_with_default_fallback() {
        let mut cfg = VaultConfig {
            default_ttl: Some("180d".into()),
            ..VaultConfig::default()
        };
        cfg.type_ttls.insert("Runbook".into(), "90d".into());
        cfg.type_ttls
            .insert("Attested Computation".into(), "30d".into());

        assert_eq!(cfg.ttl_for_type("Runbook"), Some("90d"));
        assert_eq!(cfg.ttl_for_type("runbook"), Some("90d"));
        assert_eq!(cfg.ttl_for_type("RUNBOOK"), Some("90d"));
        assert_eq!(cfg.ttl_for_type("attested computation"), Some("30d"));
        assert_eq!(cfg.ttl_for_type("Metric"), Some("180d"));

        cfg.default_ttl = None;
        assert_eq!(cfg.ttl_for_type("Metric"), None);
    }

    #[test]
    fn deterministic_posix_glob_matching() {
        let globs = IgnoreGlobSet::new(&[
            "daily/**".into(),
            "templates/**".into(),
            "**/scratch-*.md".into(),
            "notes/item-?.md".into(),
            "archive/[0-9][0-9]/[!a-z]*.md".into(),
        ])
        .unwrap();

        assert!(globs.is_match(&p("daily/2026-12-09.md")));
        assert!(globs.is_match(&p("daily/2026/12/09.md")));
        assert!(!globs.is_match(&p("daily")));
        assert!(!globs.is_match(&p("daily.md")));
        assert!(!globs.is_match(&p("projects/daily/2026-12-09.md")));

        assert!(globs.is_match(&p("templates/runbook.md")));
        assert!(globs.is_match(&p("scratch-1.md")));
        assert!(globs.is_match(&p("a/b/scratch-notes.md")));

        assert!(globs.is_match(&p("notes/item-a.md")));
        assert!(!globs.is_match(&p("notes/item-ab.md")));

        assert!(globs.is_match(&p("archive/26/Report.md")));
        assert!(!globs.is_match(&p("archive/26/report.md")));
    }

    #[test]
    fn rejects_invalid_globs() {
        for bad in [
            "",
            "   ",
            "daily\\**",
            "notes/[a-z",
            "notes/[z-a].md",
            "a//b.md",
        ] {
            assert!(
                IgnoreGlobSet::new(&[bad.to_owned()]).is_err(),
                "expected {bad:?} to fail"
            );
        }
    }
}
