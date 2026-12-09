//! End-to-end tests for `okf ls`, `okf grep`, and `okf read` over a mixed-lifecycle vault.

use std::time::{Duration, Instant};

use camino::Utf8Path;
use okf_core::{BundleRelPath, Freshness, Now, StaleMode, TrustTier, VisibilityPolicy};
use okf_search::{
    GrepLineKind, GrepReport, GrepRequest, ListRequest, ReadRequest, SearchError, SkipReason,
    grep_bundle, list_concepts, read_concept, render_grep_compact,
};
use okf_store::BundleReader;
use tempfile::TempDir;

const FRESH: &str = "\
---
type: Runbook
title: Token Rotation
tags: [auth, security]
stale_after: \"2027-02-01\"
verified:
  - { by: \"human:alice\", at: \"2026-12-01\" }
---
# Token Rotation

Intro line.
Rotate the signing key with `vault write transit/keys/jwt/rotate`.
Verify active sessions against the secondary public key.

## Steps

1. Announce the window.
2. Rotate the SIGNING KEY.

## Rollback steps

Restore the previous key.
";

const STALE: &str = "\
---
type: Runbook
title: Legacy OAuth
tags: [auth]
stale_after: \"2026-08-01\"
---
Old signing key procedure.
";

const DEPRECATED: &str = "\
---
type: Runbook
status: deprecated
superseded_by: token-rotation.md
---
Rotate the signing key by hand.
";

const DRAFT: &str = "\
---
type: Runbook
status: draft
---
Proposed signing key automation.
";

const UNRELATED_STALE: &str = "\
---
type: Note
stale_after: \"2026-01-01\"
---
Gardening tips.
";

const REGEX_LITERALS: &str = "\
---
type: Note
title: Literals
tags: [misc]
---
value a+b[0] here
aab0 should not match a fixed string
";

#[expect(
    clippy::unwrap_used,
    reason = "test helper; a failure is a test failure"
)]
fn now() -> Now {
    Now::parse_rfc3339("2026-12-09T00:00:00Z").unwrap()
}

#[expect(
    clippy::disallowed_methods,
    clippy::unwrap_used,
    reason = "test helper writing fixture files into a TempDir"
)]
fn write(root: &Utf8Path, rel: &str, text: &str) {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

struct Vault {
    _dir: TempDir,
    reader: BundleReader,
}

#[expect(
    clippy::unwrap_used,
    reason = "test helper; a failure is a test failure"
)]
fn vault(files: &[(&str, &str)]) -> Vault {
    let dir = TempDir::new().unwrap();
    let root = Utf8Path::from_path(dir.path()).unwrap();
    write(
        root,
        "index.md",
        "---\nokf_version: \"0.3\"\n---\n# Index\nsigning key\n",
    );
    write(
        root,
        "log.md",
        "# Log\n\n## 2026-12-01\n\nsigning key rotated\n",
    );
    for (rel, text) in files {
        write(root, rel, text);
    }
    let reader = BundleReader::open(root).unwrap();
    Vault { _dir: dir, reader }
}

fn mixed_vault() -> Vault {
    vault(&[
        ("projects/auth/token-rotation.md", FRESH),
        ("projects/auth/legacy-oauth.md", STALE),
        ("projects/auth/old-rotation.md", DEPRECATED),
        ("projects/auth/draft-rotation.md", DRAFT),
        ("projects/misc/gardening.md", UNRELATED_STALE),
        ("projects/misc/literals.md", REGEX_LITERALS),
        (
            "notes/plain.md",
            "No frontmatter, but the signing key is here.\n",
        ),
    ])
}

#[expect(
    clippy::unwrap_used,
    reason = "test helper; a failure is a test failure"
)]
fn grep(vault: &Vault, req: &GrepRequest) -> GrepReport {
    grep_bundle(&vault.reader, now(), req).unwrap()
}

fn paths<'a>(items: impl IntoIterator<Item = &'a BundleRelPath>) -> Vec<&'a str> {
    items.into_iter().map(BundleRelPath::as_str).collect()
}

#[expect(
    clippy::unwrap_used,
    reason = "test helper; a failure is a test failure"
)]
fn rel(raw: &str) -> BundleRelPath {
    BundleRelPath::new(raw).unwrap()
}

#[test]
fn default_grep_returns_only_fresh_and_reports_matching_gated_concepts() {
    let v = mixed_vault();
    let report = grep(
        &v,
        &GrepRequest {
            pattern: "signing key".into(),
            ..GrepRequest::default()
        },
    );

    assert_eq!(
        paths(report.matches.iter().map(|m| &m.path)),
        ["projects/auth/token-rotation.md"]
    );
    let hit = &report.matches[0];
    assert_eq!(hit.title, "Token Rotation");
    assert_eq!(hit.trust_tier, TrustTier::HumanReviewed);
    assert!(!hit.stale_warning);
    // Line 12 on disk: 8 frontmatter lines, heading, blank, intro, then the match.
    assert_eq!(hit.lines.len(), 1);
    assert_eq!(hit.lines[0].line_number, 12);
    assert_eq!(hit.lines[0].kind, GrepLineKind::Match);
    assert_eq!(
        hit.lines[0].text,
        "Rotate the signing key with `vault write transit/keys/jwt/rotate`."
    );

    // Gardening is stale but does not match, so it is not reported.
    assert_eq!(
        paths(report.skipped.iter().map(|s| &s.path)),
        [
            "projects/auth/draft-rotation.md",
            "projects/auth/legacy-oauth.md",
            "projects/auth/old-rotation.md",
        ]
    );
    let deprecated = &report.skipped[2];
    assert_eq!(deprecated.reason, SkipReason::Deprecated);
    assert_eq!(
        deprecated.redirect_to.as_ref().map(BundleRelPath::as_str),
        Some("projects/auth/token-rotation.md")
    );
    assert!(matches!(
        report.skipped[1].reason,
        SkipReason::Stale {
            freshness: Freshness::Stale { .. }
        }
    ));
    assert_eq!(report.skipped[0].reason, SkipReason::Draft);
    assert_eq!(report.skipped_counts.stale, 1);
    assert_eq!(report.skipped_counts.deprecated, 1);
    assert_eq!(report.skipped_counts.draft, 1);

    let text = render_grep_compact(&report);
    assert_eq!(
        text,
        "\
projects/auth/token-rotation.md [type=\"Runbook\" | trust=human-reviewed | fresh_until=2027-02-01]
  12: Rotate the signing key with `vault write transit/keys/jwt/rotate`.
---
skipped: 1 stale, 1 deprecated, 1 draft concepts matched pattern (pass --stale=warn, --include-deprecated, or --include-draft to inspect)
  draft: projects/auth/draft-rotation.md
  stale since 2026-08-01: projects/auth/legacy-oauth.md
  deprecated: projects/auth/old-rotation.md
redirect: projects/auth/old-rotation.md -> projects/auth/token-rotation.md
"
    );
}

#[test]
fn stale_warn_includes_stale_concept_with_warning() {
    let v = mixed_vault();
    let report = grep(
        &v,
        &GrepRequest {
            pattern: "signing key".into(),
            policy: VisibilityPolicy {
                stale: StaleMode::Warn,
                ..VisibilityPolicy::default()
            },
            ..GrepRequest::default()
        },
    );
    assert_eq!(
        paths(report.matches.iter().map(|m| &m.path)),
        [
            "projects/auth/legacy-oauth.md",
            "projects/auth/token-rotation.md"
        ]
    );
    let stale = &report.matches[0];
    assert!(stale.stale_warning);
    assert_eq!(stale.lines[0].line_number, 7);
    assert_eq!(report.skipped_counts.stale, 0);
    assert!(render_grep_compact(&report).contains(
        "projects/auth/legacy-oauth.md [type=\"Runbook\" | trust=unverified | STALE since 2026-08-01]"
    ));
}

#[test]
fn fixed_strings_case_insensitive_and_context() {
    let v = mixed_vault();

    let literal = grep(
        &v,
        &GrepRequest {
            pattern: "a+b[0]".into(),
            fixed_strings: true,
            ..GrepRequest::default()
        },
    );
    assert_eq!(literal.matches.len(), 1);
    assert_eq!(literal.matches[0].lines.len(), 1);
    assert_eq!(literal.matches[0].lines[0].text, "value a+b[0] here");
    assert_eq!(literal.matches[0].lines[0].line_number, 6);

    let as_regex = grep(
        &v,
        &GrepRequest {
            pattern: "a+b[0]".into(),
            ..GrepRequest::default()
        },
    );
    assert_eq!(
        as_regex.matches[0].lines[0].text,
        "aab0 should not match a fixed string"
    );

    let sensitive = grep(
        &v,
        &GrepRequest {
            pattern: "SIGNING KEY".into(),
            ..GrepRequest::default()
        },
    );
    assert_eq!(sensitive.matches[0].lines.len(), 1);
    assert_eq!(sensitive.matches[0].lines[0].line_number, 18);

    let insensitive = grep(
        &v,
        &GrepRequest {
            pattern: "SIGNING KEY".into(),
            case_insensitive: true,
            ..GrepRequest::default()
        },
    );
    let lines: Vec<u64> = insensitive.matches[0]
        .lines
        .iter()
        .map(|l| l.line_number)
        .collect();
    assert_eq!(lines, [12, 18]);

    let context = grep(
        &v,
        &GrepRequest {
            pattern: "signing key".into(),
            before_context: 1,
            after_context: 2,
            ..GrepRequest::default()
        },
    );
    let got: Vec<(u64, GrepLineKind)> = context.matches[0]
        .lines
        .iter()
        .map(|l| (l.line_number, l.kind))
        .collect();
    assert_eq!(
        got,
        [
            (11, GrepLineKind::Context),
            (12, GrepLineKind::Match),
            (13, GrepLineKind::Context),
            (14, GrepLineKind::Context),
        ]
    );
    assert!(render_grep_compact(&context).contains(
        "  11- Intro line.\n  12: Rotate the signing key with `vault write transit/keys/jwt/rotate`.\n  13- Verify"
    ));
}

#[test]
fn frontmatter_search_glob_and_caps() {
    let v = mixed_vault();

    let body_only = grep(
        &v,
        &GrepRequest {
            pattern: "^title: Token".into(),
            ..GrepRequest::default()
        },
    );
    assert_eq!(body_only.matches.len(), 0);
    let with_fm = grep(
        &v,
        &GrepRequest {
            pattern: "^title: Token".into(),
            search_frontmatter: true,
            ..GrepRequest::default()
        },
    );
    assert_eq!(with_fm.matches[0].lines[0].line_number, 3);

    let globbed = grep(
        &v,
        &GrepRequest {
            pattern: "signing key".into(),
            case_insensitive: true,
            path_glob: Some("projects/misc/**".into()),
            ..GrepRequest::default()
        },
    );
    assert!(globbed.matches.is_empty() && globbed.skipped.is_empty());

    let capped = grep(
        &v,
        &GrepRequest {
            pattern: "key".into(),
            max_matches_per_file: Some(1),
            after_context: 1,
            ..GrepRequest::default()
        },
    );
    let file = &capped.matches[0];
    assert!(file.truncated);
    assert_eq!(file.match_count, 3);
    let kinds: Vec<(u64, GrepLineKind)> =
        file.lines.iter().map(|l| (l.line_number, l.kind)).collect();
    // Line 13 is the second match, so it is cut rather than shown as context.
    assert_eq!(kinds, [(12, GrepLineKind::Match)]);
    assert!(render_grep_compact(&capped).contains("  ... 2 more matches not shown\n"));

    let bad = grep_bundle(
        &v.reader,
        now(),
        &GrepRequest {
            pattern: "(".into(),
            ..GrepRequest::default()
        },
    );
    assert!(matches!(bad, Err(SearchError::InvalidPattern { .. })));
}

#[test]
fn end_anchored_pattern_matches_crlf_lines() {
    let v = vault(&[(
        "windows.md",
        "---\r\ntype: Note\r\n---\r\nSigned the contract\r\ncontract renewal pending\r\n",
    )]);
    let report = grep(
        &v,
        &GrepRequest {
            pattern: "contract$".into(),
            ..GrepRequest::default()
        },
    );
    assert_eq!(
        paths(report.matches.iter().map(|m| &m.path)),
        ["windows.md"]
    );
    let lines = &report.matches[0].lines;
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0].line_number, 4);
    assert_eq!(lines[0].text, "Signed the contract");
}

#[test]
fn list_concepts_progressive_disclosure() {
    let v = mixed_vault();
    let all = list_concepts(&v.reader, now(), &ListRequest::default()).unwrap();
    assert_eq!(
        paths(all.items.iter().map(|i| &i.path)),
        [
            "projects/auth/token-rotation.md",
            "projects/misc/literals.md"
        ]
    );
    assert_eq!(all.skipped.stale, 2);
    assert_eq!(all.skipped.deprecated, 1);
    assert_eq!(all.skipped.draft, 1);

    let by_type = list_concepts(
        &v.reader,
        now(),
        &ListRequest {
            policy: VisibilityPolicy {
                types: vec!["runbook".into()],
                ..VisibilityPolicy::default()
            },
            ..ListRequest::default()
        },
    )
    .unwrap();
    assert_eq!(by_type.items.len(), 1);
    assert_eq!(
        by_type.skipped.stale, 1,
        "the stale Note is filtered by type"
    );

    let by_tag = list_concepts(
        &v.reader,
        now(),
        &ListRequest {
            policy: VisibilityPolicy {
                tags: vec!["MISC".into()],
                ..VisibilityPolicy::default()
            },
            ..ListRequest::default()
        },
    )
    .unwrap();
    assert_eq!(
        paths(by_tag.items.iter().map(|i| &i.path)),
        ["projects/misc/literals.md"]
    );
    let literals = &by_tag.items[0];
    assert_eq!(literals.id.as_str(), "projects/misc/literals");
    assert_eq!(literals.effective_title, "Literals");

    let trusted = list_concepts(
        &v.reader,
        now(),
        &ListRequest {
            policy: VisibilityPolicy {
                min_trust: Some(TrustTier::HumanReviewed),
                stale: StaleMode::Include,
                ..VisibilityPolicy::default()
            },
            ..ListRequest::default()
        },
    )
    .unwrap();
    assert_eq!(
        paths(trusted.items.iter().map(|i| &i.path)),
        ["projects/auth/token-rotation.md"]
    );

    let folder = list_concepts(
        &v.reader,
        now(),
        &ListRequest {
            folder: Some("projects\\misc\\".into()),
            policy: VisibilityPolicy {
                stale: StaleMode::Warn,
                ..VisibilityPolicy::default()
            },
        },
    )
    .unwrap();
    assert_eq!(
        paths(folder.items.iter().map(|i| &i.path)),
        ["projects/misc/gardening.md", "projects/misc/literals.md"]
    );
    let gardening = &folder.items[0];
    assert!(gardening.stale_warning);
    assert_eq!(gardening.title, None);
    assert_eq!(gardening.effective_title, "gardening");
}

fn read(v: &Vault, req: &ReadRequest) -> Result<okf_search::ReadReport, SearchError> {
    read_concept(&v.reader, now(), req)
}

#[test]
fn read_resolves_ids_and_windows_paths() {
    let v = mixed_vault();
    let by_id = read(
        &v,
        &ReadRequest {
            target: "projects/auth/token-rotation".into(),
            ..ReadRequest::default()
        },
    )
    .unwrap();
    assert_eq!(by_id.path.as_str(), "projects/auth/token-rotation.md");
    assert_eq!(by_id.start_line, 9);
    assert!(by_id.content.starts_with("# Token Rotation\n"));
    assert_eq!(by_id.warnings.len(), 0);

    let windows = read(
        &v,
        &ReadRequest {
            target: "projects\\auth\\token-rotation.md".into(),
            include_frontmatter: true,
            ..ReadRequest::default()
        },
    )
    .unwrap();
    assert_eq!(windows.path, by_id.path);
    assert_eq!(windows.start_line, 1);
    assert!(windows.content.starts_with("---\ntype: Runbook\n"));

    let missing = read(
        &v,
        &ReadRequest {
            target: "projects/nope".into(),
            ..ReadRequest::default()
        },
    );
    assert!(matches!(missing, Err(SearchError::NotFound { .. })));

    let index = read(
        &v,
        &ReadRequest {
            target: "index".into(),
            ..ReadRequest::default()
        },
    );
    assert!(matches!(index, Err(SearchError::NotAConcept { .. })));
    let raw_index = read(
        &v,
        &ReadRequest {
            target: "index.md".into(),
            allow_raw_markdown: true,
            ..ReadRequest::default()
        },
    )
    .unwrap();
    assert!(raw_index.id.is_none());
    assert!(raw_index.content.contains("# Index"));
}

#[test]
fn read_extracts_sections() {
    let v = mixed_vault();
    let section = |query: &str| {
        read(
            &v,
            &ReadRequest {
                target: "projects/auth/token-rotation".into(),
                section: Some(query.into()),
                ..ReadRequest::default()
            },
        )
    };

    let steps = section("steps").unwrap();
    assert_eq!(steps.section.as_deref(), Some("Steps"));
    assert_eq!(steps.start_line, 15);
    assert_eq!(
        steps.content,
        "## Steps\n\n1. Announce the window.\n2. Rotate the SIGNING KEY.\n\n"
    );
    assert_eq!(section("## Steps").unwrap().content, steps.content);

    let rollback = section("rollback").unwrap();
    assert_eq!(rollback.section.as_deref(), Some("Rollback steps"));
    assert_eq!(rollback.start_line, 20);

    assert!(matches!(
        section("missing"),
        Err(SearchError::SectionNotFound { .. })
    ));
    let ambiguous = section("o").unwrap_err();
    assert!(matches!(ambiguous, SearchError::AmbiguousSection { .. }));
    assert_eq!(
        ambiguous.to_string(),
        "section `o` is ambiguous in `projects/auth/token-rotation.md`; candidates: Token Rotation, Rollback steps"
    );
}

const CHAIN_A: &str = "---\ntype: Note\nstatus: deprecated\nsuperseded_by: b.md\n---\nA\n";
const CHAIN_B: &str = "---\ntype: Note\nstatus: deprecated\nsuperseded_by: /chain/c.md\n---\nB\n";
const CHAIN_C: &str = "---\ntype: Note\ntitle: C\n---\nC\n";
const CYCLE_X: &str = "---\ntype: Note\nstatus: deprecated\nsuperseded_by: y.md\n---\nX\n";
const CYCLE_Y: &str = "---\ntype: Note\nstatus: deprecated\nsuperseded_by: x.md\n---\nY\n";

#[test]
fn read_follows_superseded_chain_with_cycle_guard() {
    let v = vault(&[
        ("chain/a.md", CHAIN_A),
        ("chain/b.md", CHAIN_B),
        ("chain/c.md", CHAIN_C),
        ("cycle/x.md", CYCLE_X),
        ("cycle/y.md", CYCLE_Y),
    ]);

    let followed = read(
        &v,
        &ReadRequest {
            target: "chain/a".into(),
            follow_superseded: true,
            require_fresh: true,
            ..ReadRequest::default()
        },
    )
    .unwrap();
    assert_eq!(followed.path.as_str(), "chain/c.md");
    assert_eq!(
        followed.redirected_from,
        [rel("chain/a.md"), rel("chain/b.md")]
    );
    assert_eq!(followed.content, "C\n");
    assert_eq!(
        followed.warnings,
        [
            "redirected: chain/a.md (deprecated) -> chain/b.md",
            "redirected: chain/b.md (deprecated) -> chain/c.md",
        ]
    );

    let not_followed = read(
        &v,
        &ReadRequest {
            target: "chain/a".into(),
            ..ReadRequest::default()
        },
    )
    .unwrap();
    assert_eq!(not_followed.path.as_str(), "chain/a.md");
    assert_eq!(
        not_followed.warnings,
        ["DEPRECATED: superseded by chain/b.md"]
    );

    let cycle = read(
        &v,
        &ReadRequest {
            target: "cycle/x".into(),
            follow_superseded: true,
            ..ReadRequest::default()
        },
    )
    .unwrap();
    assert_eq!(cycle.path.as_str(), "cycle/y.md");
    assert_eq!(cycle.redirected_from, [rel("cycle/x.md")]);
    assert!(
        cycle
            .warnings
            .iter()
            .any(|w| w == "superseded_by cycle: cycle/y.md -> cycle/x.md; showing cycle/y.md")
    );
    assert!(cycle.warnings.iter().any(|w| w.starts_with("DEPRECATED")));
}

#[test]
fn require_fresh_blocks_stale_and_deprecated() {
    let v = mixed_vault();
    let gated = |target: &str| {
        read(
            &v,
            &ReadRequest {
                target: target.into(),
                require_fresh: true,
                ..ReadRequest::default()
            },
        )
    };

    let stale = gated("projects/auth/legacy-oauth").unwrap_err();
    assert!(matches!(stale, SearchError::FreshnessGateBlocked { .. }));
    assert_eq!(
        stale.to_string(),
        "`projects/auth/legacy-oauth.md` blocked by --require-fresh: stale since 2026-08-01"
    );
    let deprecated = gated("projects/auth/old-rotation").unwrap_err();
    assert!(matches!(
        deprecated,
        SearchError::FreshnessGateBlocked { .. }
    ));
    assert_eq!(
        deprecated.to_string(),
        "`projects/auth/old-rotation.md` blocked by --require-fresh: deprecated; superseded by projects/auth/token-rotation.md"
    );
    assert!(gated("projects/auth/token-rotation").is_ok());

    let stale_warned = read(
        &v,
        &ReadRequest {
            target: "projects/auth/legacy-oauth".into(),
            ..ReadRequest::default()
        },
    )
    .unwrap();
    assert_eq!(
        stale_warned.warnings,
        ["STALE since 2026-08-01: verify before relying on this concept"]
    );
    let draft = read(
        &v,
        &ReadRequest {
            target: "projects/auth/draft-rotation".into(),
            ..ReadRequest::default()
        },
    )
    .unwrap();
    assert_eq!(draft.warnings, ["DRAFT: not yet reviewed"]);
}

#[test]
fn thousand_concepts_under_a_second() {
    let dir = TempDir::new().unwrap();
    let root = Utf8Path::from_path(dir.path()).unwrap();
    write(
        root,
        "index.md",
        "---\nokf_version: \"0.3\"\n---\n# Index\n",
    );
    for i in 0..1000 {
        let stale_after = if i % 10 == 0 {
            "2026-01-01"
        } else {
            "2027-01-01"
        };
        let needle = if i % 4 == 0 { "needle" } else { "hay" };
        let text = format!(
            "---\ntype: Note\ntitle: Note {i}\nstale_after: \"{stale_after}\"\n---\n# Note {i}\n\nline one\n{needle} {i}\nline three\n"
        );
        write(root, &format!("area{}/note-{i:04}.md", i % 7), &text);
    }
    let reader = BundleReader::open(root).unwrap();

    let start = Instant::now();
    let report = grep_bundle(
        &reader,
        now(),
        &GrepRequest {
            pattern: "needle".into(),
            ..GrepRequest::default()
        },
    )
    .unwrap();
    let listed = list_concepts(&reader, now(), &ListRequest::default()).unwrap();
    let elapsed = start.elapsed();

    // 250 files contain the needle; the 50 with i % 20 == 0 are stale.
    assert_eq!(report.matches.len(), 200);
    assert_eq!(report.skipped.len(), 50);
    assert_eq!(report.files_searched, 900);
    assert!(report.matches.iter().all(|m| m.lines[0].line_number == 9));
    assert_eq!(listed.items.len(), 900);
    assert_eq!(listed.skipped.stale, 100);
    assert!(
        elapsed < Duration::from_secs(1),
        "grep + ls over 1,000 concepts took {elapsed:?}"
    );
}
