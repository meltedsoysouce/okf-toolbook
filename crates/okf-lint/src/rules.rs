//! The rules. Each `check_*` function appends diagnostics for one concern.

use std::collections::BTreeSet;

use okf_core::parse::UnmanagedReason;
use okf_core::yaml::YamlNode;
use okf_core::{
    Attestability, AttestabilityGap, BundleEntry, BundleRelPath, BundleSnapshot, ConceptDoc,
    Freshness, LifecycleStatus, Now, ParseIssueKind, ParsedFile, ResolvedRef, WikilinkResolution,
    case_collisions,
};

use crate::diagnostic::{Diagnostic, FixEdit, LintOptions, LintReport, RuleCode};

/// Lint every file of `snapshot` at instant `now`.
#[must_use]
pub fn check_bundle(snapshot: &BundleSnapshot, now: Now, options: &LintOptions) -> LintReport {
    let mut out = Vec::new();
    for file in snapshot.files().values() {
        check_parse_issues(file, &mut out);
        check_log_order(file, &mut out);
        check_unmanaged(file, options, &mut out);
        if links_are_checked(file) {
            check_body_links(file, snapshot, &mut out);
        }
        if let Some(doc) = file.concept() {
            check_attestability(snapshot, file, &mut out);
            check_path_fields(snapshot, file, doc, &mut out);
            check_freshness(file, doc, now, &mut out);
            check_supersession(snapshot, file, doc, &mut out);
            check_footnotes(file, doc, &mut out);
            check_wikilinks(snapshot, file, &mut out);
        }
    }
    check_case_collisions(snapshot, &mut out);
    LintReport::from_diagnostics(out)
}

/// OKF001–OKF004 and the parser's half of OKF006: map parse issues 1:1.
fn check_parse_issues(file: &ParsedFile, out: &mut Vec<Diagnostic>) {
    for issue in &file.issues {
        let code = match issue.kind {
            ParseIssueKind::YamlSyntaxError
            | ParseIssueKind::YamlNotMapping
            | ParseIssueKind::DuplicateYamlKey
            | ParseIssueKind::CustomYamlTag
            | ParseIssueKind::UnexpectedFieldShape => RuleCode::Okf001,
            ParseIssueKind::SubdirIndexHasFrontmatter
            | ParseIssueKind::LogHasFrontmatter
            | ParseIssueKind::LogInvalidDateHeading => RuleCode::Okf002,
            ParseIssueKind::InvalidTimestamp => RuleCode::Okf003,
            ParseIssueKind::MissingRequiredFamilyKey => RuleCode::Okf004,
            ParseIssueKind::AttestedComputationMissingRuntime => RuleCode::Okf006,
        };
        out.push(
            Diagnostic::new(&file.path, issue.line, code, issue.message.clone())
                .with_field(issue.field.clone()),
        );
    }
}

/// OKF002: `log.md` date headings must run newest first (SPEC §9).
fn check_log_order(file: &ParsedFile, out: &mut Vec<Diagnostic>) {
    let BundleEntry::Log(log) = &file.entry else {
        return;
    };
    let mut oldest_above: Option<(time::Date, &str)> = None;
    for heading in &log.date_headings {
        let Some(date) = heading.date else { continue };
        if let Some((above, above_raw)) = oldest_above
            && date > above
        {
            out.push(Diagnostic::new(
                &file.path,
                Some(heading.line),
                RuleCode::Okf002,
                format!(
                    "log date heading {} appears below the older {above_raw}; `log.md` lists the newest date first (SPEC §9)",
                    heading.raw
                ),
            ));
        } else {
            oldest_above = Some((date, &heading.raw));
        }
    }
}

/// OKF105: a non-reserved `.md` file that is not a concept (SPEC §3.2 rule 2).
fn check_unmanaged(file: &ParsedFile, options: &LintOptions, out: &mut Vec<Diagnostic>) {
    let BundleEntry::UnmanagedMarkdown(reason) = &file.entry else {
        return;
    };
    let broken_yaml = *reason == UnmanagedReason::InvalidFrontmatter
        || file.issues.iter().any(|issue| {
            matches!(
                issue.kind,
                ParseIssueKind::YamlSyntaxError | ParseIssueKind::YamlNotMapping
            )
        });
    if broken_yaml || options.ignored_paths.contains(&file.path) {
        return;
    }
    let why = match reason {
        UnmanagedReason::NoFrontmatter => "has no frontmatter",
        UnmanagedReason::InvalidFrontmatter | UnmanagedReason::MissingType => {
            "has no non-empty `type`"
        }
    };
    out.push(Diagnostic::new(
        &file.path,
        Some(1),
        RuleCode::Okf105,
        format!(
            "`.md` file {why}, so it is not a concept (SPEC §3.2); add `type` or ignore the path"
        ),
    ));
}

/// Body links are OKF links only in concepts and reserved files; unmanaged notes are not linted.
fn links_are_checked(file: &ParsedFile) -> bool {
    !matches!(file.entry, BundleEntry::UnmanagedMarkdown(_))
}

/// OKF005 / OKF104 over Markdown links and images in the body.
fn check_body_links(file: &ParsedFile, snapshot: &BundleSnapshot, out: &mut Vec<Diagnostic>) {
    let Some(md) = &file.markdown else { return };
    for (kind, link) in md
        .links
        .iter()
        .map(|l| ("link", l))
        .chain(md.images.iter().map(|l| ("image", l)))
    {
        let line = Some(link.line);
        if is_bundle_ref(&link.resolved) && has_unencoded_whitespace(&link.raw_target) {
            out.push(Diagnostic::new(
                &file.path,
                line,
                RuleCode::Okf104,
                format!(
                    "{kind} target {:?} contains unencoded whitespace; percent-encode it (`%20`) (SPEC §6)",
                    link.raw_target
                ),
            ));
        }
        match &link.resolved {
            ResolvedRef::EscapesBundle { raw } => out.push(Diagnostic::new(
                &file.path,
                line,
                RuleCode::Okf005,
                format!("{kind} target {raw:?} climbs above the bundle root (SPEC §6)"),
            )),
            resolved @ ResolvedRef::InBundle { target, .. } if !snapshot.ref_exists(resolved) => {
                out.push(Diagnostic::new(
                    &file.path,
                    line,
                    RuleCode::Okf104,
                    format!(
                        "{kind} target {:?} resolves to `{target}`, which is not in the bundle",
                        link.raw_target
                    ),
                ));
            }
            _ => {}
        }
    }
}

/// A reference into the bundle, which SPEC §6 requires to be an RFC 3986 URI reference.
fn is_bundle_ref(resolved: &ResolvedRef) -> bool {
    matches!(
        resolved,
        ResolvedRef::InBundle { .. } | ResolvedRef::BundleRoot { .. }
    )
}

/// URI references cannot contain literal whitespace; spaces are written `%20` (SPEC §6).
fn has_unencoded_whitespace(raw: &str) -> bool {
    raw.trim().contains(char::is_whitespace)
}

/// A path-valued frontmatter field with its dotted name and line.
struct PathField<'a> {
    field: String,
    raw: &'a str,
    line: Option<usize>,
    /// Whether OKF104 applies when the target is missing.
    check_exists: bool,
    /// Whether the value must be a URI reference; `false` for prose scope descriptors (SPEC §5.1).
    uri_ref: bool,
}

fn node_line(root: &YamlNode, keys: &[&str]) -> Option<usize> {
    let mut node = root;
    for key in keys {
        node = node.get_present(key)?;
    }
    Some(node.line)
}

/// `sources[].resource` may be a prose scope descriptor (SPEC §5.1); only path-shaped
/// values are checked for existence.
fn looks_like_bundle_path(raw: &str) -> bool {
    let raw = raw.trim();
    let path = raw.split('#').next().unwrap_or_default();
    raw.starts_with('/')
        || raw.starts_with("./")
        || raw.starts_with("../")
        || path
            .rsplit_once('.')
            .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("md"))
}

fn path_fields(doc: &ConceptDoc) -> Vec<PathField<'_>> {
    let fm = &doc.frontmatter;
    let root = &doc.yaml;
    let mut fields = Vec::new();
    if let Some(raw) = &fm.resource {
        fields.push(PathField {
            field: "resource".into(),
            raw,
            line: node_line(root, &["resource"]),
            check_exists: false,
            uri_ref: true,
        });
    }
    for (i, source) in fm.sources.iter().enumerate() {
        fields.push(PathField {
            field: format!("sources[{i}].resource"),
            raw: &source.resource,
            line: Some(source.line),
            check_exists: looks_like_bundle_path(&source.resource),
            uri_ref: looks_like_bundle_path(&source.resource),
        });
    }
    if let Some(raw) = &fm.computation {
        fields.push(PathField {
            field: "computation".into(),
            raw,
            line: node_line(root, &["computation"]),
            // For Attested Computations a missing file is OKF006.
            check_exists: !fm.is_attested_computation(),
            uri_ref: true,
        });
    }
    if let Some(raw) = fm.executor.as_ref().and_then(|e| e.resource.as_deref()) {
        fields.push(PathField {
            field: "executor.resource".into(),
            raw,
            line: node_line(root, &["executor", "resource"]),
            check_exists: true,
            uri_ref: true,
        });
    }
    if let Some(raw) = fm.attester.as_ref().and_then(|a| a.resource.as_deref()) {
        fields.push(PathField {
            field: "attester.resource".into(),
            raw,
            line: node_line(root, &["attester", "resource"]),
            check_exists: true,
            uri_ref: true,
        });
    }
    if let Some(raw) = &fm.superseded_by {
        fields.push(PathField {
            field: "superseded_by".into(),
            raw,
            line: node_line(root, &["superseded_by"]),
            // Existence of the replacement is OKF102.
            check_exists: false,
            uri_ref: true,
        });
    }
    fields
}

/// OKF005 / OKF104 over path fields (SPEC §6).
fn check_path_fields(
    snapshot: &BundleSnapshot,
    file: &ParsedFile,
    doc: &ConceptDoc,
    out: &mut Vec<Diagnostic>,
) {
    for pf in path_fields(doc) {
        let resolved = ResolvedRef::resolve(&file.path, pf.raw);
        if pf.uri_ref && is_bundle_ref(&resolved) && has_unencoded_whitespace(pf.raw) {
            out.push(
                Diagnostic::new(
                    &file.path,
                    pf.line,
                    RuleCode::Okf104,
                    format!(
                        "`{}` value {:?} contains unencoded whitespace; percent-encode it (`%20`) (SPEC §6)",
                        pf.field, pf.raw
                    ),
                )
                .with_field(Some(pf.field.clone())),
            );
        }
        match resolved {
            ResolvedRef::EscapesBundle { raw } => out.push(
                Diagnostic::new(
                    &file.path,
                    pf.line,
                    RuleCode::Okf005,
                    format!(
                        "`{}` value {raw:?} climbs above the bundle root (SPEC §6)",
                        pf.field
                    ),
                )
                .with_field(Some(pf.field)),
            ),
            resolved @ ResolvedRef::InBundle { .. }
                if pf.check_exists && !snapshot.ref_exists(&resolved) =>
            {
                let target = resolved.in_bundle_target().map(ToString::to_string);
                out.push(
                    Diagnostic::new(
                        &file.path,
                        pf.line,
                        RuleCode::Okf104,
                        format!(
                            "`{}` value {:?} resolves to `{}`, which is not in the bundle",
                            pf.field,
                            pf.raw,
                            target.unwrap_or_default()
                        ),
                    )
                    .with_field(Some(pf.field)),
                );
            }
            _ => {}
        }
    }
}

/// OKF006: an Attested Computation without runtime or computation (SPEC §10.2–§10.3).
fn check_attestability(snapshot: &BundleSnapshot, file: &ParsedFile, out: &mut Vec<Diagnostic>) {
    let Attestability::NotAttestable { gaps } = snapshot.attestability(&file.path) else {
        return;
    };
    let runtime_reported = file
        .issues
        .iter()
        .any(|issue| issue.kind == ParseIssueKind::AttestedComputationMissingRuntime);
    let root = file.concept().map(|doc| &doc.yaml);
    let line_of = |key: &str| root.and_then(|r| node_line(r, &[key]));
    for gap in gaps {
        let (field, line, message) = match gap {
            AttestabilityGap::MissingRuntime if !runtime_reported => (
                "runtime",
                root.map(|r| r.line),
                "`type: Attested Computation` requires `runtime` (SPEC §10.2)".to_owned(),
            ),
            AttestabilityGap::MissingComputation => (
                "computation",
                root.map(|r| r.line),
                "`type: Attested Computation` has neither a `computation` path nor a fenced block under a `Computation` heading (SPEC §10.3)".to_owned(),
            ),
            AttestabilityGap::ComputationFileNotFound { raw } => {
                // An escaping path is OKF005; do not report it twice.
                if matches!(
                    ResolvedRef::resolve(&file.path, &raw),
                    ResolvedRef::EscapesBundle { .. }
                ) {
                    continue;
                }
                (
                    "computation",
                    line_of("computation"),
                    format!(
                        "`computation` {raw:?} does not resolve to a file in the bundle (SPEC §10.3)"
                    ),
                )
            }
            AttestabilityGap::MissingRuntime | AttestabilityGap::MissingAttester => continue,
        };
        out.push(
            Diagnostic::new(&file.path, line, RuleCode::Okf006, message).with_field(Some(field)),
        );
    }
}

/// OKF101: past `stale_after` (SPEC §5.5). Malformed values are OKF003.
fn check_freshness(file: &ParsedFile, doc: &ConceptDoc, now: Now, out: &mut Vec<Diagnostic>) {
    if let Freshness::Stale { since } = doc.frontmatter.freshness(now) {
        out.push(
            Diagnostic::new(
                &file.path,
                node_line(&doc.yaml, &["stale_after"]),
                RuleCode::Okf101,
                format!(
                    "stale since {}; review the concept and move `stale_after` forward (SPEC §5.5)",
                    since.to_rfc3339()
                ),
            )
            .with_field(Some("stale_after")),
        );
    }
}

/// Where a `superseded_by` value points.
enum Successor<'a> {
    Concept(&'a ParsedFile, &'a ConceptDoc),
    NotAConcept(BundleRelPath),
    Missing(String),
    /// Escapes the bundle; reported as OKF005.
    Escapes,
}

fn successor<'a>(snapshot: &'a BundleSnapshot, from: &BundleRelPath, raw: &str) -> Successor<'a> {
    let target = match ResolvedRef::resolve(from, raw) {
        ResolvedRef::EscapesBundle { .. } => return Successor::Escapes,
        ResolvedRef::InBundle { target, .. } => target,
        ResolvedRef::BundleRoot { .. } => return Successor::Missing("the bundle root".into()),
        ResolvedRef::ExternalUri(uri) => return Successor::Missing(uri),
        ResolvedRef::FragmentOnly(_) => return Successor::Missing(raw.into()),
    };
    // Accept a concept ID written without `.md`.
    let with_md = (!target.is_markdown())
        .then(|| BundleRelPath::new(&format!("{}.md", target.as_str())).ok())
        .flatten();
    for candidate in std::iter::once(&target).chain(with_md.as_ref()) {
        if let Some(file) = snapshot.file(candidate) {
            return match file.concept() {
                Some(doc) => Successor::Concept(file, doc),
                None => Successor::NotAConcept(candidate.clone()),
            };
        }
    }
    if snapshot.contains_path(&target) {
        Successor::NotAConcept(target)
    } else {
        Successor::Missing(format!("`{target}`"))
    }
}

/// Whether following `superseded_by` from `start` comes back to `start`.
fn in_supersession_cycle(snapshot: &BundleSnapshot, start: &ParsedFile) -> bool {
    let mut seen = BTreeSet::new();
    let mut current = start;
    while let Some(raw) = current
        .concept()
        .and_then(|doc| doc.frontmatter.superseded_by.as_deref())
    {
        if !seen.insert(current.path.clone()) {
            return false;
        }
        let Successor::Concept(next, _) = successor(snapshot, &current.path, raw) else {
            return false;
        };
        if next.path == start.path {
            return true;
        }
        current = next;
    }
    false
}

/// OKF102: `status: deprecated` / `superseded_by` hygiene (SPEC §5.4).
fn check_supersession(
    snapshot: &BundleSnapshot,
    file: &ParsedFile,
    doc: &ConceptDoc,
    out: &mut Vec<Diagnostic>,
) {
    let fm = &doc.frontmatter;
    let deprecated = fm.status == LifecycleStatus::Deprecated;
    let warn = |out: &mut Vec<Diagnostic>, key: &str, message: String| {
        out.push(
            Diagnostic::new(
                &file.path,
                node_line(&doc.yaml, &[key]),
                RuleCode::Okf102,
                message,
            )
            .with_field(Some(key)),
        );
    };
    let Some(raw) = fm.superseded_by.as_deref() else {
        if deprecated {
            warn(
                out,
                "status",
                "`status: deprecated` without `superseded_by`; name the replacement concept if one exists (SPEC §5.4)".into(),
            );
        }
        return;
    };
    if !deprecated {
        warn(
            out,
            "superseded_by",
            format!(
                "`superseded_by` is set but `status` is `{}`, not `deprecated` (SPEC §5.4)",
                fm.status.as_str()
            ),
        );
    }
    match successor(snapshot, &file.path, raw) {
        Successor::Escapes => {}
        Successor::Missing(what) => warn(
            out,
            "superseded_by",
            format!(
                "`superseded_by` {raw:?} points at {what}, which is not a concept in the bundle"
            ),
        ),
        Successor::NotAConcept(path) => warn(
            out,
            "superseded_by",
            format!("`superseded_by` {raw:?} points at `{path}`, which is not a concept"),
        ),
        Successor::Concept(next, next_doc) => {
            if in_supersession_cycle(snapshot, file) {
                warn(
                    out,
                    "superseded_by",
                    format!("`superseded_by` {raw:?} is part of a supersession cycle"),
                );
            } else if next_doc.frontmatter.status == LifecycleStatus::Deprecated {
                warn(
                    out,
                    "superseded_by",
                    format!(
                        "`superseded_by` {raw:?} points at `{}`, which is itself deprecated; point at the current replacement",
                        next.path
                    ),
                );
            }
        }
    }
}

/// OKF103: footnote references without a matching `sources[].id` (SPEC §4.2, §5.1).
fn check_footnotes(file: &ParsedFile, doc: &ConceptDoc, out: &mut Vec<Diagnostic>) {
    let Some(md) = &file.markdown else { return };
    let ids: BTreeSet<&str> = doc.frontmatter.source_ids().collect();
    for footnote in &md.footnote_refs {
        if !ids.contains(footnote.label.as_str()) {
            out.push(Diagnostic::new(
                &file.path,
                Some(footnote.line),
                RuleCode::Okf103,
                format!(
                    "footnote [^{}] has no matching `sources[].id` in frontmatter",
                    footnote.label
                ),
            ));
        }
    }
}

/// OBS201: Obsidian wikilinks in a concept body, with a rewrite when it is unambiguous (SPEC §6.1).
fn check_wikilinks(snapshot: &BundleSnapshot, file: &ParsedFile, out: &mut Vec<Diagnostic>) {
    let Some(md) = &file.markdown else { return };
    for span in &md.wikilinks {
        let fix = (!span.embed)
            .then(|| snapshot.wikilink_replacement(&file.path, span))
            .flatten()
            .map(|replacement| FixEdit {
                byte_range: span.byte_range.clone(),
                replacement,
            });
        let detail = match (&fix, snapshot.resolve_wikilink(&span.target)) {
            (Some(fix), _) => format!("`okf lint --fix` rewrites it to {}", fix.replacement),
            (None, WikilinkResolution::Ambiguous(paths)) => format!(
                "it matches several files ({}); rewrite it as a Markdown link by hand",
                paths
                    .iter()
                    .map(|p| format!("`{p}`"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            (None, WikilinkResolution::NotFound) => {
                "it matches no file in the bundle; rewrite it as a Markdown link by hand".into()
            }
            (None, WikilinkResolution::Exact(path)) => format!(
                "embeds are not rewritten automatically; link `{path}` with a Markdown link or image"
            ),
        };
        out.push(
            Diagnostic::new(
                &file.path,
                Some(span.line),
                RuleCode::Obs201,
                format!(
                    "Obsidian wikilink {} is not a link in OKF (SPEC §6.1); {detail}",
                    span.raw
                ),
            )
            .with_fix(fix),
        );
    }
}

/// OKF106: paths or directories that differ only by case collide on macOS and Windows (SPEC §6).
/// A directory clash is reported once, on the first file under each spelling.
fn check_case_collisions(snapshot: &BundleSnapshot, out: &mut Vec<Diagnostic>) {
    for collision in case_collisions(snapshot.files().keys().chain(snapshot.assets())) {
        let file_level = collision.is_file_level();
        for (spelling, path) in &collision.variants {
            let others = collision
                .variants
                .iter()
                .filter(|(other, _)| other != spelling)
                .map(|(other, first)| {
                    if file_level {
                        format!("`{other}`")
                    } else {
                        format!("`{other}/` (`{first}`)")
                    }
                })
                .collect::<Vec<_>>()
                .join(", ");
            let subject = if file_level {
                "path".to_owned()
            } else {
                format!("directory `{spelling}/`")
            };
            out.push(Diagnostic::new(
                path,
                None,
                RuleCode::Okf106,
                format!("{subject} differs only by case from {others}; they collide on case-insensitive file systems (SPEC §6)"),
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::looks_like_bundle_path;

    #[test]
    fn source_resources_are_checked_only_when_path_shaped() {
        for path in ["/a/b.md", "./x", "../y.sql", "notes/z.md", "Z.MD#part"] {
            assert!(looks_like_bundle_path(path), "{path}");
        }
        for prose in [
            "all queries in BigQuery project X",
            "https://example.com/q",
            "dashboards owned by team-a",
        ] {
            assert!(!looks_like_bundle_path(prose), "{prose}");
        }
    }
}
