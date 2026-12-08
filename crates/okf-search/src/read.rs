//! `okf read`: one concept or one section, with lifecycle warnings and the freshness gate.

use std::collections::BTreeSet;

use okf_core::markdown::HeadingSection;
use okf_core::{
    BundleRelPath, ConceptDoc, ConceptId, Freshness, LifecycleStatus, Now, ParsedFile, TrustTier,
    parse_file,
};
use okf_store::{BundleReader, normalize_os_rel_input};
use serde::Serialize;

use crate::error::SearchError;
use crate::summary::{effective_title, file_stem, read_with_md_fallback, resolve_superseded};

/// Maximum `superseded_by` hops followed by [`ReadRequest::follow_superseded`].
const MAX_SUPERSEDED_HOPS: usize = 8;

/// Parameters for [`read_concept`].
#[allow(
    clippy::struct_excessive_bools,
    reason = "each bool is an independent `okf read` CLI flag"
)]
#[derive(Debug, Clone, Default)]
pub struct ReadRequest {
    /// Concept ID or path, with `/` or `\`, with or without `.md`.
    pub target: String,
    /// Return only the section under this heading (leading `#`s optional).
    pub section: Option<String>,
    /// Return the whole file including frontmatter (ignored when `section` is set).
    pub include_frontmatter: bool,
    /// Follow `superseded_by` from deprecated concepts to their replacement.
    pub follow_superseded: bool,
    /// Fail with [`SearchError::FreshnessGateBlocked`] on stale or deprecated concepts.
    pub require_fresh: bool,
    /// Allow reading reserved or unmanaged Markdown files.
    pub allow_raw_markdown: bool,
}

/// The result of [`read_concept`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReadReport {
    /// The path read (after any redirects).
    pub path: BundleRelPath,
    /// Concept ID; `None` for non-concept files.
    pub id: Option<ConceptId>,
    /// `type`; `None` for non-concept files.
    #[serde(rename = "type")]
    pub type_name: Option<String>,
    /// `title`, or the file stem when absent.
    pub title: String,
    /// `description`.
    pub description: Option<String>,
    /// Lifecycle status; `None` for non-concept files.
    pub status: Option<LifecycleStatus>,
    /// Trust tier; `None` for non-concept files.
    pub trust_tier: Option<TrustTier>,
    /// Freshness at `now`; `None` for non-concept files.
    pub freshness: Option<Freshness>,
    /// `superseded_by` as written.
    pub superseded_by: Option<String>,
    /// Deprecated concepts passed through on the way to [`Self::path`], in order.
    pub redirected_from: Vec<BundleRelPath>,
    /// Lifecycle warnings to show before the content.
    pub warnings: Vec<String>,
    /// The heading title of the extracted section.
    pub section: Option<String>,
    /// 1-based file line where [`Self::content`] starts.
    pub start_line: usize,
    /// The requested text.
    pub content: String,
}

/// Read one concept (or a section of it) from the bundle.
///
/// # Errors
/// Returns [`SearchError::NotFound`], [`SearchError::NotAConcept`],
/// [`SearchError::FreshnessGateBlocked`], [`SearchError::SectionNotFound`],
/// [`SearchError::AmbiguousSection`], or [`SearchError::Store`] for invalid paths and I/O.
pub fn read_concept(
    reader: &BundleReader,
    now: Now,
    req: &ReadRequest,
) -> Result<ReadReport, SearchError> {
    let requested = normalize_os_rel_input(req.target.trim())?;
    let (mut path, mut raw) =
        read_with_md_fallback(reader, &requested)?.ok_or_else(|| SearchError::NotFound {
            target: req.target.clone(),
        })?;
    let mut parsed = parse_file(&path, &raw);
    let mut redirected_from = Vec::new();
    let mut warnings = Vec::new();

    if req.follow_superseded {
        let mut visited = BTreeSet::from([path.clone()]);
        while let Some(next) = superseded_target(&parsed) {
            if redirected_from.len() == MAX_SUPERSEDED_HOPS {
                warnings.push(format!(
                    "stopped following superseded_by after {MAX_SUPERSEDED_HOPS} hops at {path}"
                ));
                break;
            }
            if visited.contains(&next) {
                warnings.push(format!(
                    "superseded_by cycle: {path} -> {next}; showing {path}"
                ));
                break;
            }
            let Some((next_path, next_raw)) = read_with_md_fallback(reader, &next)? else {
                warnings.push(format!(
                    "superseded_by target {next} of {path} does not exist"
                ));
                break;
            };
            let next_parsed = parse_file(&next_path, &next_raw);
            if next_parsed.concept().is_none() {
                warnings.push(format!(
                    "superseded_by target {next_path} of {path} is not a concept"
                ));
                break;
            }
            warnings.push(format!("redirected: {path} (deprecated) -> {next_path}"));
            visited.insert(next_path.clone());
            redirected_from.push(std::mem::replace(&mut path, next_path));
            raw = next_raw;
            parsed = next_parsed;
        }
    }

    let Some(doc) = parsed.concept() else {
        if !req.allow_raw_markdown {
            return Err(SearchError::NotAConcept { path });
        }
        warnings.push(format!("{path} is not a concept; no lifecycle metadata"));
        let (section, start_line, content) = select_content(&path, &raw, &parsed, req)?;
        return Ok(ReadReport {
            title: file_stem(&path).to_owned(),
            path,
            id: None,
            type_name: None,
            description: None,
            status: None,
            trust_tier: None,
            freshness: None,
            superseded_by: None,
            redirected_from,
            warnings,
            section,
            start_line,
            content,
        });
    };

    let fm = &doc.frontmatter;
    let freshness = fm.freshness(now);
    let replacement = fm
        .superseded_by
        .as_deref()
        .map(|raw_target| describe_replacement(&path, raw_target));
    if req.require_fresh
        && let Some(reason) = gate_reason(&freshness, &fm.status, replacement.as_deref())
    {
        return Err(SearchError::FreshnessGateBlocked { path, reason });
    }
    warnings.extend(lifecycle_warnings(
        &freshness,
        &fm.status,
        replacement.as_deref(),
    ));

    let (section, start_line, content) = select_content(&path, &raw, &parsed, req)?;
    Ok(ReadReport {
        id: Some(doc.id.clone()),
        type_name: Some(fm.type_name.clone()),
        title: effective_title(&path, doc),
        description: fm.description.clone(),
        status: Some(fm.status.clone()),
        trust_tier: Some(fm.trust_tier()),
        freshness: Some(freshness),
        superseded_by: fm.superseded_by.clone(),
        path,
        redirected_from,
        warnings,
        section,
        start_line,
        content,
    })
}

/// The in-bundle replacement of a deprecated concept, if any.
fn superseded_target(parsed: &ParsedFile) -> Option<BundleRelPath> {
    let doc: &ConceptDoc = parsed.concept()?;
    if doc.frontmatter.status != LifecycleStatus::Deprecated {
        return None;
    }
    let raw = doc.frontmatter.superseded_by.as_deref()?;
    resolve_superseded(&parsed.path, raw)
}

/// `superseded_by` as a resolved bundle path, or as written when it leaves the bundle.
fn describe_replacement(from: &BundleRelPath, raw: &str) -> String {
    resolve_superseded(from, raw).map_or_else(|| raw.to_owned(), |path| path.to_string())
}

fn gate_reason(
    freshness: &Freshness,
    status: &LifecycleStatus,
    replacement: Option<&str>,
) -> Option<String> {
    if *status == LifecycleStatus::Deprecated {
        return Some(match replacement {
            Some(target) => format!("deprecated; superseded by {target}"),
            None => "deprecated".to_owned(),
        });
    }
    match freshness {
        Freshness::Stale { since } => Some(format!("stale since {since}")),
        Freshness::Malformed { raw } => Some(format!("malformed stale_after {raw:?}")),
        Freshness::NoDeadline | Freshness::Fresh { .. } => None,
    }
}

fn lifecycle_warnings(
    freshness: &Freshness,
    status: &LifecycleStatus,
    replacement: Option<&str>,
) -> Vec<String> {
    let mut warnings = Vec::new();
    match freshness {
        Freshness::Stale { since } => warnings.push(format!(
            "STALE since {since}: verify before relying on this concept"
        )),
        Freshness::Malformed { raw } => warnings.push(format!(
            "STALE: stale_after {raw:?} is malformed; treat as needing review"
        )),
        Freshness::NoDeadline | Freshness::Fresh { .. } => {}
    }
    match status {
        LifecycleStatus::Deprecated => warnings.push(match replacement {
            Some(target) => format!("DEPRECATED: superseded by {target}"),
            None => "DEPRECATED: no superseded_by replacement given".to_owned(),
        }),
        LifecycleStatus::Draft => warnings.push("DRAFT: not yet reviewed".to_owned()),
        LifecycleStatus::Custom(raw) => {
            warnings.push(format!("STATUS {raw:?}: not a stable concept"));
        }
        LifecycleStatus::Stable => {}
    }
    warnings
}

/// `(section title, start line, content)` for the request.
fn select_content(
    path: &BundleRelPath,
    raw: &str,
    parsed: &ParsedFile,
    req: &ReadRequest,
) -> Result<(Option<String>, usize, String), SearchError> {
    if let Some(query) = &req.section {
        let sections = parsed
            .markdown
            .as_ref()
            .map_or(&[][..], |analysis| analysis.sections.as_slice());
        let section = find_section(path, sections, query)?;
        let content = raw.get(section.byte_range.clone()).unwrap_or_default();
        return Ok((
            Some(section.title.clone()),
            section.start_line,
            content.to_owned(),
        ));
    }
    if req.include_frontmatter {
        return Ok((None, 1, raw.to_owned()));
    }
    let body = raw.get(parsed.raw_body_offset..).unwrap_or_default();
    Ok((None, parsed.body_start_line, body.to_owned()))
}

/// Case-insensitive exact heading match first, then a unique case-insensitive substring.
fn find_section<'a>(
    path: &BundleRelPath,
    sections: &'a [HeadingSection],
    query: &str,
) -> Result<&'a HeadingSection, SearchError> {
    let wanted = query.trim().trim_start_matches('#').trim().to_lowercase();
    let not_found = || SearchError::SectionNotFound {
        path: path.clone(),
        section: query.to_owned(),
    };
    if wanted.is_empty() {
        return Err(not_found());
    }
    if let Some(exact) = sections.iter().find(|s| s.title.to_lowercase() == wanted) {
        return Ok(exact);
    }
    let partial: Vec<&HeadingSection> = sections
        .iter()
        .filter(|s| s.title.to_lowercase().contains(&wanted))
        .collect();
    match partial.as_slice() {
        [] => Err(not_found()),
        [only] => Ok(only),
        many => Err(SearchError::AmbiguousSection {
            path: path.clone(),
            section: query.to_owned(),
            candidates: many.iter().map(|s| s.title.clone()).collect(),
        }),
    }
}
