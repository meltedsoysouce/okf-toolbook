//! `okf grep`: regex search behind the visibility gate (architecture §5.3).
//!
//! Included concepts are searched with `grep-searcher`. Gated concepts (stale,
//! deprecated, draft, custom status) are checked with a cheap `is_match`; only those
//! that actually match the pattern are reported in [`GrepReport::skipped`], so an
//! agent never mistakes "all matches are stale" for "nothing exists".

use grep_matcher::{LineTerminator, Matcher};
use grep_regex::{RegexMatcher, RegexMatcherBuilder};
use grep_searcher::{Searcher, SearcherBuilder, Sink, SinkContext, SinkMatch};
use okf_core::{
    BundleRelPath, ConceptDoc, ConceptId, Freshness, LifecycleStatus, Now, TrustTier,
    VisibilityPolicy, VisibilityVerdict, evaluate_visibility, split_frontmatter,
};
use okf_store::{BundleReader, FrontmatterRecord, IgnoreGlobSet};
use serde::Serialize;

use crate::error::SearchError;
use crate::ls::SkippedCounts;
use crate::summary::{SkipReason, concept_records, effective_title, resolve_superseded};

/// Parameters for [`grep_bundle`].
#[derive(Debug, Clone, Default)]
pub struct GrepRequest {
    /// Regex (or literal with [`Self::fixed_strings`]).
    pub pattern: String,
    /// `-F`: treat the pattern as a literal string.
    pub fixed_strings: bool,
    /// `-i`: case-insensitive matching.
    pub case_insensitive: bool,
    /// `-B`: context lines before each match.
    pub before_context: usize,
    /// `-A`: context lines after each match.
    pub after_context: usize,
    /// Search the frontmatter too. By default only the body is searched.
    pub search_frontmatter: bool,
    /// Only search paths matching this POSIX glob (e.g. `projects/**`).
    pub path_glob: Option<String>,
    /// Stop collecting match lines in one file after this many matches.
    pub max_matches_per_file: Option<usize>,
    /// Stop after this many files with matches.
    pub max_files: Option<usize>,
    /// Query filters and lifecycle gates.
    pub policy: VisibilityPolicy,
}

/// Whether a reported line matched or is context.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GrepLineKind {
    /// The line matched the pattern.
    Match,
    /// A `-B`/`-A` context line.
    Context,
}

/// One output line with its 1-based line number in the file on disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GrepLine {
    /// 1-based file line number (frontmatter height included).
    pub line_number: u64,
    /// Match or context.
    pub kind: GrepLineKind,
    /// Line text without the trailing line terminator.
    pub text: String,
}

/// A visible concept with at least one match.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FileMatch {
    /// Bundle-relative path.
    pub path: BundleRelPath,
    /// Concept ID.
    pub id: ConceptId,
    /// `type`.
    #[serde(rename = "type")]
    pub type_name: String,
    /// `title`, or the file stem when absent.
    pub title: String,
    /// Trust tier.
    pub trust_tier: TrustTier,
    /// Freshness at `now`.
    pub freshness: Freshness,
    /// Lifecycle status.
    pub status: LifecycleStatus,
    /// Included only because `--stale=warn`.
    pub stale_warning: bool,
    /// Match and context lines in file order.
    pub lines: Vec<GrepLine>,
    /// Matching lines found in the file, including any beyond the per-file cap.
    pub match_count: usize,
    /// `lines` stops at `max_matches_per_file`.
    pub truncated: bool,
}

/// A gated concept whose content, title, or path matches the pattern.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SkippedConceptMatch {
    /// Bundle-relative path.
    pub path: BundleRelPath,
    /// Concept ID.
    pub id: ConceptId,
    /// `type`.
    #[serde(rename = "type")]
    pub type_name: String,
    /// `title`, or the file stem when absent.
    pub title: String,
    /// The gate that held it back.
    #[serde(flatten)]
    pub reason: SkipReason,
    /// `superseded_by` as written.
    pub superseded_by: Option<String>,
    /// `superseded_by` resolved to a bundle path, when it points inside the bundle.
    pub redirect_to: Option<BundleRelPath>,
}

/// The result of [`grep_bundle`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
pub struct GrepReport {
    /// Visible concepts with matches, in path order.
    pub matches: Vec<FileMatch>,
    /// Gated concepts that match the pattern, in path order.
    pub skipped: Vec<SkippedConceptMatch>,
    /// Per-reason counts of [`Self::skipped`].
    pub skipped_counts: SkippedCounts,
    /// Visible concepts whose content was searched.
    pub files_searched: usize,
    /// Search stopped at `max_files`.
    pub files_truncated: bool,
}

/// Search the bundle for `req.pattern` behind the visibility gate.
///
/// # Errors
/// Returns [`SearchError::InvalidPattern`] for a bad regex, [`SearchError::Store`] for a bad
/// glob or an unreadable bundle, and [`SearchError::Search`] if searching a file fails.
pub fn grep_bundle(
    reader: &BundleReader,
    now: Now,
    req: &GrepRequest,
) -> Result<GrepReport, SearchError> {
    let matcher = build_matcher(req)?;
    let glob = req
        .path_glob
        .as_ref()
        .map(|glob| IgnoreGlobSet::new(std::slice::from_ref(glob)))
        .transpose()?;
    let mut searcher = SearcherBuilder::new()
        .line_terminator(LineTerminator::crlf())
        .line_number(true)
        .before_context(req.before_context)
        .after_context(req.after_context)
        .build();
    let mut report = GrepReport::default();

    for record in concept_records(reader)? {
        let Some(doc) = record.parsed.concept() else {
            continue;
        };
        if glob
            .as_ref()
            .is_some_and(|glob| !glob.is_match(&record.path))
        {
            continue;
        }
        let (haystack, line_offset) = haystack(&record, req.search_frontmatter);
        let verdict = evaluate_visibility(doc, now, &req.policy);
        if let VisibilityVerdict::Include { stale_warning } = verdict {
            if report.files_truncated {
                continue;
            }
            report.files_searched += 1;
            let mut sink = CollectSink::default();
            searcher
                .search_slice(&matcher, haystack.as_bytes(), &mut sink)
                .map_err(|err| SearchError::Search {
                    path: record.path.clone(),
                    message: err.to_string(),
                })?;
            if sink.match_count == 0 {
                continue;
            }
            report.matches.push(file_match(
                &record,
                doc,
                now,
                stale_warning,
                sink,
                line_offset,
                req,
            ));
            report.files_truncated = req.max_files.is_some_and(|max| report.matches.len() >= max);
            continue;
        }
        let Some(reason) = SkipReason::from_verdict(verdict) else {
            continue;
        };
        let title = effective_title(&record.path, doc);
        let hit = [haystack, title.as_str(), record.path.as_str()]
            .iter()
            .any(|text| is_match(&matcher, text));
        if hit {
            report.skipped_counts.record(&reason);
            report
                .skipped
                .push(skipped_match(&record, doc, title, reason));
        }
    }
    Ok(report)
}

fn build_matcher(req: &GrepRequest) -> Result<RegexMatcher, SearchError> {
    RegexMatcherBuilder::new()
        .fixed_strings(req.fixed_strings)
        .case_insensitive(req.case_insensitive)
        .crlf(true)
        .build(&req.pattern)
        .map_err(|err| SearchError::InvalidPattern {
            pattern: req.pattern.clone(),
            message: err.to_string(),
        })
}

/// The text to search and the number of file lines that precede it.
fn haystack(record: &FrontmatterRecord, search_frontmatter: bool) -> (&str, u64) {
    if search_frontmatter {
        return (&record.raw_text, 0);
    }
    let split = split_frontmatter(&record.raw_text);
    let offset = u64::try_from(split.body_start_line.saturating_sub(1)).unwrap_or(0);
    (split.body, offset)
}

fn is_match(matcher: &RegexMatcher, text: &str) -> bool {
    matcher.is_match(text.as_bytes()).unwrap_or(false)
}

fn file_match(
    record: &FrontmatterRecord,
    doc: &ConceptDoc,
    now: Now,
    stale_warning: bool,
    sink: CollectSink,
    line_offset: u64,
    req: &GrepRequest,
) -> FileMatch {
    let match_count = sink.match_count;
    let (mut lines, truncated) = cap_lines(sink.lines, req.max_matches_per_file, req.after_context);
    for line in &mut lines {
        line.line_number += line_offset;
    }
    let fm = &doc.frontmatter;
    FileMatch {
        path: record.path.clone(),
        id: doc.id.clone(),
        type_name: fm.type_name.clone(),
        title: effective_title(&record.path, doc),
        trust_tier: fm.trust_tier(),
        freshness: fm.freshness(now),
        status: fm.status.clone(),
        stale_warning,
        lines,
        match_count,
        truncated,
    }
}

/// Keep the first `max` matches, their before-context, and the after-context of the last
/// kept match. Returns the kept lines and whether any match was dropped.
fn cap_lines(
    lines: Vec<GrepLine>,
    max: Option<usize>,
    after_context: usize,
) -> (Vec<GrepLine>, bool) {
    let Some(max) = max else {
        return (lines, false);
    };
    let mut kept = Vec::with_capacity(lines.len());
    let mut matches = 0;
    let mut last_kept_match = 0;
    let after = u64::try_from(after_context).unwrap_or(u64::MAX);
    for line in lines {
        if line.kind == GrepLineKind::Match {
            if matches == max {
                return (finish_after(kept, last_kept_match, after), true);
            }
            matches += 1;
            last_kept_match = line.line_number;
        }
        kept.push(line);
    }
    (kept, false)
}

fn finish_after(mut kept: Vec<GrepLine>, last_match: u64, after: u64) -> Vec<GrepLine> {
    kept.retain(|line| line.line_number <= last_match.saturating_add(after));
    kept
}

fn skipped_match(
    record: &FrontmatterRecord,
    doc: &ConceptDoc,
    title: String,
    reason: SkipReason,
) -> SkippedConceptMatch {
    let fm = &doc.frontmatter;
    let redirect_to = match reason {
        SkipReason::Deprecated => fm
            .superseded_by
            .as_deref()
            .and_then(|raw| resolve_superseded(&record.path, raw)),
        SkipReason::Stale { .. } | SkipReason::Draft | SkipReason::CustomStatus { .. } => None,
    };
    SkippedConceptMatch {
        path: record.path.clone(),
        id: doc.id.clone(),
        type_name: fm.type_name.clone(),
        title,
        reason,
        superseded_by: fm.superseded_by.clone(),
        redirect_to,
    }
}

/// Collects match and context lines from `grep-searcher`.
#[derive(Default)]
struct CollectSink {
    lines: Vec<GrepLine>,
    match_count: usize,
}

impl CollectSink {
    fn push(&mut self, line_number: Option<u64>, bytes: &[u8], kind: GrepLineKind) {
        let text = String::from_utf8_lossy(bytes);
        let text = text.trim_end_matches(['\n', '\r']);
        self.lines.push(GrepLine {
            line_number: line_number.unwrap_or(0),
            kind,
            text: text.to_owned(),
        });
    }
}

impl Sink for CollectSink {
    type Error = std::io::Error;

    fn matched(&mut self, _searcher: &Searcher, mat: &SinkMatch<'_>) -> Result<bool, Self::Error> {
        self.match_count += 1;
        self.push(mat.line_number(), mat.bytes(), GrepLineKind::Match);
        Ok(true)
    }

    fn context(
        &mut self,
        _searcher: &Searcher,
        context: &SinkContext<'_>,
    ) -> Result<bool, Self::Error> {
        self.push(
            context.line_number(),
            context.bytes(),
            GrepLineKind::Context,
        );
        Ok(true)
    }
}
