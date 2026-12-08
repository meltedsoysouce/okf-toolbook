//! Compact, token-efficient text rendering of a [`GrepReport`] (architecture §5.3).

use std::fmt::Write as _;

use okf_core::{Freshness, LifecycleStatus};

use crate::grep::{FileMatch, GrepLineKind, GrepReport, SkippedConceptMatch};
use crate::summary::SkipReason;

/// Render `report` in the agent format: one metadata header per file, ripgrep-style
/// `N:` match and `N-` context lines, and a `skipped` footer naming gated concepts that
/// matched (with `redirect:` lines for superseded ones). Empty when nothing matched.
#[must_use]
pub fn render_grep_compact(report: &GrepReport) -> String {
    let mut out = String::new();
    for file in &report.matches {
        render_file(&mut out, file);
    }
    if report.files_truncated {
        let _ = writeln!(
            out,
            "... stopped after {} files with matches (raise --max-files to see more)",
            report.matches.len()
        );
    }
    if !report.skipped.is_empty() {
        render_skipped(&mut out, report);
    }
    out
}

fn render_file(out: &mut String, file: &FileMatch) {
    let _ = write!(
        out,
        "{} [type=\"{}\" | trust={} | {}",
        file.path,
        file.type_name,
        file.trust_tier.as_str(),
        freshness_label(&file.freshness)
    );
    if file.status != LifecycleStatus::Stable {
        let _ = write!(out, " | status={}", file.status);
    }
    out.push_str("]\n");

    let has_context = file.lines.iter().any(|l| l.kind == GrepLineKind::Context);
    let mut previous: Option<u64> = None;
    for line in &file.lines {
        if has_context && previous.is_some_and(|prev| line.line_number > prev + 1) {
            out.push_str("  --\n");
        }
        let sep = match line.kind {
            GrepLineKind::Match => ':',
            GrepLineKind::Context => '-',
        };
        let _ = writeln!(out, "  {}{sep} {}", line.line_number, line.text);
        previous = Some(line.line_number);
    }
    if file.truncated {
        let shown = file
            .lines
            .iter()
            .filter(|l| l.kind == GrepLineKind::Match)
            .count();
        let _ = writeln!(
            out,
            "  ... {} more matches not shown",
            file.match_count.saturating_sub(shown)
        );
    }
}

fn freshness_label(freshness: &Freshness) -> String {
    match freshness {
        Freshness::NoDeadline => "fresh".to_owned(),
        Freshness::Fresh { until } => format!("fresh_until={until}"),
        Freshness::Stale { since } => format!("STALE since {since}"),
        Freshness::Malformed { raw } => format!("STALE (malformed stale_after {raw:?})"),
    }
}

fn render_skipped(out: &mut String, report: &GrepReport) {
    let counts = &report.skipped_counts;
    let mut parts = Vec::new();
    let mut flags = Vec::new();
    if counts.stale > 0 {
        parts.push(format!("{} stale", counts.stale));
        flags.push("--stale=warn");
    }
    if counts.deprecated > 0 {
        parts.push(format!("{} deprecated", counts.deprecated));
        flags.push("--include-deprecated");
    }
    if counts.draft > 0 {
        parts.push(format!("{} draft", counts.draft));
        flags.push("--include-draft");
    }
    if counts.custom_status > 0 {
        parts.push(format!("{} custom-status", counts.custom_status));
        flags.push("--include-custom-status");
    }
    let noun = if counts.total() == 1 {
        "concept"
    } else {
        "concepts"
    };
    let _ = writeln!(
        out,
        "---\nskipped: {} {noun} matched pattern (pass {} to inspect)",
        parts.join(", "),
        join_or(&flags)
    );
    for skipped in &report.skipped {
        let _ = writeln!(out, "  {}: {}", skip_label(skipped), skipped.path);
    }
    for skipped in &report.skipped {
        if let Some(target) = &skipped.redirect_to {
            let _ = writeln!(out, "redirect: {} -> {target}", skipped.path);
        }
    }
}

fn skip_label(skipped: &SkippedConceptMatch) -> String {
    match &skipped.reason {
        SkipReason::Stale {
            freshness: Freshness::Stale { since },
        } => format!("stale since {since}"),
        SkipReason::Stale { .. } => "stale (malformed stale_after)".to_owned(),
        SkipReason::Deprecated => match (&skipped.superseded_by, &skipped.redirect_to) {
            (Some(raw), None) => {
                format!("deprecated (superseded_by {raw:?} is outside the bundle)")
            }
            _ => "deprecated".to_owned(),
        },
        SkipReason::Draft => "draft".to_owned(),
        SkipReason::CustomStatus { status } => format!("status={status}"),
    }
}

/// `a`, `a or b`, `a, b, or c`.
fn join_or(items: &[&str]) -> String {
    match items {
        [] => String::new(),
        [one] => (*one).to_owned(),
        [a, b] => format!("{a} or {b}"),
        [init @ .., last] => format!("{}, or {last}", init.join(", ")),
    }
}
