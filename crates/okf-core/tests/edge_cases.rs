//! Edge cases through the public API: whole files in, typed results out.

use okf_core::author::{IndexEntry, apply_byte_replacements, render_or_update_index};
use okf_core::{
    BundleEntry, BundleRelPath, Freshness, Now, ParseIssueKind, ResolvedRef, TrustTier, parse_file,
    split_frontmatter,
};

#[expect(clippy::unwrap_used, reason = "helper for fixed, valid test literals")]
fn p(s: &str) -> BundleRelPath {
    BundleRelPath::new(s).unwrap()
}

#[expect(clippy::unwrap_used, reason = "helper for fixed, valid test literals")]
fn now() -> Now {
    Now::parse_rfc3339("2026-06-27T00:00:00Z").unwrap()
}

#[test]
fn regenerated_after_human_review_is_machine_confirmed() {
    let raw = "---\ntype: Metric\ngenerated: { by: agent/v2, at: \"2026-06-26T00:00:00Z\" }\nverified:\n  - { by: \"human:a\", at: \"2026-06-25T09:00:00Z\" }\n  - { by: \"process:nightly\", at: \"2026-06-26T02:00:00Z\" }\n---\n";
    let parsed = parse_file(&p("m.md"), raw);
    let fm = &parsed.concept().unwrap().frontmatter;
    assert_eq!(fm.verified.len(), 2, "history is kept");
    assert_eq!(fm.trust_tier(), TrustTier::MachineConfirmed);
}

#[test]
fn single_item_verified_and_scalar_tags() {
    let raw = "---\ntype: Metric\ntags: finance, revenue\nverified: { by: \"human:a\", at: 2026-06-25 }\n---\n";
    let fm = parse_file(&p("m.md"), raw)
        .concept()
        .unwrap()
        .frontmatter
        .clone();
    assert_eq!(fm.tags, vec!["finance, revenue".to_owned()]);
    assert_eq!(fm.trust_tier(), TrustTier::HumanReviewed);
}

#[test]
fn malformed_stale_after_is_never_fresh() {
    let raw = "---\ntype: Metric\nstale_after: \"2026-09-23T00:00:00\"\n---\n";
    let parsed = parse_file(&p("m.md"), raw);
    assert_eq!(parsed.issues[0].kind, ParseIssueKind::InvalidTimestamp);
    assert_eq!(parsed.issues[0].line, Some(3));
    let freshness = parsed.concept().unwrap().frontmatter.freshness(now());
    assert_eq!(
        freshness,
        Freshness::Malformed {
            raw: "2026-09-23T00:00:00".into()
        }
    );
}

#[test]
fn duplicate_keys_reported_with_line() {
    let raw = "---\ntype: Metric\nstatus: stable\nstatus: deprecated\n---\n";
    let parsed = parse_file(&p("m.md"), raw);
    let dup = &parsed.issues[0];
    assert_eq!(
        (dup.kind, dup.line, dup.field.as_deref()),
        (ParseIssueKind::DuplicateYamlKey, Some(4), Some("status"))
    );
}

#[test]
fn crlf_file_parses_with_correct_lines() {
    let raw = "---\r\ntype: Metric\r\n---\r\n\r\nSee [x](../x.md).[^s]\r\n\r\n[^s]: S\r\n";
    let parsed = parse_file(&p("a/m.md"), raw);
    assert!(parsed.issues.is_empty(), "{:?}", parsed.issues);
    let md = parsed.markdown.unwrap();
    assert_eq!(md.links[0].line, 5);
    assert_eq!(md.links[0].resolved.in_bundle_target(), Some(&p("x.md")));
    assert_eq!(md.footnote_refs[0].line, 5);
}

#[test]
fn escaping_links_and_paths() {
    let from = p("a/m.md");
    assert!(matches!(
        ResolvedRef::resolve(&from, "../../etc/passwd"),
        ResolvedRef::EscapesBundle { .. }
    ));
    assert!(matches!(
        ResolvedRef::resolve(&from, "/../../x.md"),
        ResolvedRef::EscapesBundle { .. }
    ));
}

#[test]
fn code_spans_are_not_footnotes_or_wikilinks() {
    let raw = "---\ntype: Note\n---\nUse `[^id]` and `[[code]]`.\n\n```md\n[^fenced] [[fenced]]\n```\n\n    [[indented]]\n";
    let md = parse_file(&p("n.md"), raw).markdown.unwrap();
    assert!(md.footnote_refs.is_empty(), "{:?}", md.footnote_refs);
    assert!(md.wikilinks.is_empty(), "{:?}", md.wikilinks);
}

#[test]
fn root_index_update_keeps_frontmatter_bytes() {
    let existing = "---\nokf_version: \"0.3\"\ntitle:    Acme  # spacing and comment kept\nx-acme-owner: team:fpa\n---\n\n# Old section\n";
    let items = [IndexEntry {
        section: "Metrics".into(),
        title: "Revenue".into(),
        target: "metrics/revenue.md".into(),
        description: Some("Recognized revenue.".into()),
    }];
    let updated = render_or_update_index(Some(existing), true, None, &items).unwrap();
    assert_eq!(
        split_frontmatter(&updated).raw_block,
        split_frontmatter(existing).raw_block
    );
    let parsed = parse_file(&p("index.md"), &updated);
    assert!(matches!(parsed.entry, BundleEntry::RootIndex(_)));
    assert_eq!(parsed.markdown.unwrap().links.len(), 1);
}

#[test]
fn byte_replacements_do_not_touch_frontmatter() {
    let raw = "---\ntype: Note\n---\n[[a]] [[b]]\n";
    let md = parse_file(&p("n.md"), raw).markdown.unwrap();
    let edits: Vec<_> = md
        .wikilinks
        .iter()
        .map(|w| (w.byte_range.clone(), format!("[{0}]({0}.md)", w.target)))
        .collect();
    let fixed = apply_byte_replacements(raw, &edits).unwrap();
    assert_eq!(fixed, "---\ntype: Note\n---\n[a](a.md) [b](b.md)\n");
}
