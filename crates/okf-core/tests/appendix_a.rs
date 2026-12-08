//! SPEC.md Appendix A (`bundles/finance/`) evaluated at 2026-06-27T00:00:00Z.
//! Expected results are the table at the end of Appendix A.

use okf_core::bundle::ComputationSource;
use okf_core::{
    Attestability, BundleEntry, BundleRelPath, BundleSnapshot, Freshness, Now, OkfTimestamp,
    ResolvedRef, StaleMode, TrustTier, VisibilityPolicy, VisibilityVerdict, evaluate_visibility,
    parse_file,
};

const FILES: [(&str, &str); 4] = [
    ("index.md", include_str!("fixtures/appendix_a/index.md")),
    (
        "metrics/income-statement.md",
        include_str!("fixtures/appendix_a/metrics/income-statement.md"),
    ),
    (
        "computations/revenue.md",
        include_str!("fixtures/appendix_a/computations/revenue.md"),
    ),
    (
        "computations/profit.md",
        include_str!("fixtures/appendix_a/computations/profit.md"),
    ),
];

const ASSETS: [&str; 4] = [
    "references/skills/run-on-bq.md",
    "references/skills/run-dbt.md",
    "references/attesters/sql-equality.py",
    "references/attesters/dbt-binding.py",
];

#[expect(clippy::unwrap_used, reason = "helper for fixed, valid test literals")]
fn p(s: &str) -> BundleRelPath {
    BundleRelPath::new(s).unwrap()
}

#[expect(clippy::unwrap_used, reason = "helper for fixed, valid test literals")]
fn now() -> Now {
    Now::parse_rfc3339("2026-06-27T00:00:00Z").unwrap()
}

fn bundle() -> BundleSnapshot {
    let mut snap = BundleSnapshot::new();
    for (path, raw) in FILES {
        snap.insert_file(parse_file(&p(path), raw));
    }
    for asset in ASSETS {
        let path = p(asset);
        if path.is_markdown() {
            snap.insert_file(parse_file(&path, "# Run instructions\n"));
        } else {
            snap.insert_asset(path);
        }
    }
    snap
}

#[expect(clippy::unwrap_used, reason = "helper for fixed, valid test literals")]
fn ts(raw: &str) -> OkfTimestamp {
    OkfTimestamp::parse(raw).unwrap()
}

#[test]
fn every_file_parses_without_issues() {
    let snap = bundle();
    for (path, file) in snap.files() {
        assert!(file.issues.is_empty(), "{path}: {:?}", file.issues);
    }
    assert_eq!(snap.concepts().count(), 3);
}

#[test]
fn root_index_is_bundle_metadata_not_a_concept() {
    let snap = bundle();
    let root = snap.file(&p("index.md")).unwrap();
    assert!(matches!(root.entry, BundleEntry::RootIndex(_)));
    let meta = snap.root_meta().unwrap();
    assert_eq!(meta.okf_version.as_deref(), Some("0.3"));
    assert_eq!(meta.title.as_deref(), Some("Acme finance"));
    assert_eq!(meta.license.as_deref(), Some("CC-BY-4.0"));
    let links = &root.markdown.as_ref().unwrap().links;
    assert_eq!(links.len(), 3);
    assert!(links.iter().all(|link| snap.ref_exists(&link.resolved)));
}

#[test]
fn appendix_a_table() {
    let snap = bundle();
    // (concept, trust tier, freshness, attestable) — SPEC Appendix A table.
    let expected = [
        (
            "metrics/income-statement.md",
            TrustTier::HumanReviewed,
            Freshness::Fresh {
                until: ts("2026-12-31T00:00:00Z"),
            },
            false,
        ),
        (
            "computations/revenue.md",
            TrustTier::HumanReviewed,
            Freshness::Fresh {
                until: ts("2026-12-31T00:00:00Z"),
            },
            true,
        ),
        (
            "computations/profit.md",
            TrustTier::MachineConfirmed,
            Freshness::Stale {
                since: ts("2026-06-15T00:00:00Z"),
            },
            true,
        ),
    ];
    for (path, trust, freshness, attestable) in expected {
        let path = p(path);
        let fm = &snap.concept(&path).unwrap().frontmatter;
        assert_eq!(fm.trust_tier(), trust, "{path} trust");
        assert_eq!(fm.freshness(now()), freshness, "{path} freshness");
        assert_eq!(snap.is_attestable(&path), attestable, "{path} attestable");
    }
    assert_eq!(
        snap.attestability(&p("computations/revenue.md")),
        Attestability::Attestable {
            source: ComputationSource::Inline
        }
    );
    assert_eq!(
        snap.attestability(&p("metrics/income-statement.md")),
        Attestability::NotAComputation
    );
}

#[test]
fn table_holds_for_the_whole_stated_window() {
    // "on or after 2026-06-15 and before 2026-12-31"
    let snap = bundle();
    let profit = &snap
        .concept(&p("computations/profit.md"))
        .unwrap()
        .frontmatter;
    let revenue = &snap
        .concept(&p("computations/revenue.md"))
        .unwrap()
        .frontmatter;
    for instant in ["2026-06-15T00:00:00Z", "2026-12-30T23:59:59Z"] {
        let now = Now::parse_rfc3339(instant).unwrap();
        assert!(profit.freshness(now).needs_review(), "{instant}");
        assert!(!revenue.freshness(now).needs_review(), "{instant}");
    }
}

#[test]
fn computation_contracts_and_provenance() {
    let snap = bundle();
    let revenue_path = p("computations/revenue.md");
    let revenue_file = snap.file(&revenue_path).unwrap();
    let revenue = &revenue_file.concept().unwrap().frontmatter;
    assert_eq!(revenue.runtime.as_deref(), Some("bigquery"));
    assert_eq!(revenue.parameters.len(), 1);
    assert!(revenue.parameters[0].required);
    assert_eq!(
        revenue.executor.as_ref().unwrap().receipt,
        vec!["job_id", "executed_sql", "result"]
    );
    assert_eq!(revenue.sources.len(), 2);
    assert_eq!(revenue.sources[1].usage_count, Some(5000));
    assert!(revenue.usage_window.is_some());

    // The executor/attester path fields resolve from the bundle root to real files.
    let attester = revenue
        .attester
        .as_ref()
        .unwrap()
        .resource
        .as_deref()
        .unwrap();
    assert_eq!(
        ResolvedRef::resolve(&revenue_path, attester),
        ResolvedRef::InBundle {
            target: p("references/attesters/sql-equality.py"),
            fragment: None
        }
    );
    assert!(snap.ref_exists(&ResolvedRef::resolve(&revenue_path, attester)));

    // Every footnote reference is a sources[].id.
    let md = revenue_file.markdown.as_ref().unwrap();
    let ids: Vec<&str> = revenue.source_ids().collect();
    let refs: Vec<&str> = md.footnote_refs.iter().map(|r| r.label.as_str()).collect();
    assert_eq!(refs, vec!["rev-policy", "exec-rev-dash"]);
    assert!(refs.iter().all(|r| ids.contains(r)));
    let block = md.inline_computation_block.as_ref().unwrap();
    assert_eq!(block.info, "sql");
    assert!(block.code.starts_with("SELECT SUM(amount) AS revenue"));
}

#[test]
fn income_statement_links_resolve_to_concepts() {
    let snap = bundle();
    let file = snap.file(&p("metrics/income-statement.md")).unwrap();
    let targets: Vec<_> = file
        .markdown
        .as_ref()
        .unwrap()
        .links
        .iter()
        .filter_map(|link| link.resolved.in_bundle_target().cloned())
        .collect();
    assert_eq!(
        targets,
        vec![p("computations/revenue.md"), p("computations/profit.md")]
    );
    assert!(targets.iter().all(|t| snap.concept(t).is_some()));
}

#[test]
fn search_gate_skips_stale_profit_by_default() {
    let snap = bundle();
    let policy = VisibilityPolicy::default();
    let verdict = |path: &str| evaluate_visibility(snap.concept(&p(path)).unwrap(), now(), &policy);
    assert!(verdict("computations/revenue.md").is_included());
    assert!(verdict("metrics/income-statement.md").is_included());
    assert_eq!(
        verdict("computations/profit.md"),
        VisibilityVerdict::ExcludedStale {
            freshness: Freshness::Stale {
                since: ts("2026-06-15T00:00:00Z")
            }
        }
    );
    let warn = VisibilityPolicy {
        stale: StaleMode::Warn,
        ..VisibilityPolicy::default()
    };
    assert_eq!(
        evaluate_visibility(
            snap.concept(&p("computations/profit.md")).unwrap(),
            now(),
            &warn
        ),
        VisibilityVerdict::Include {
            stale_warning: true
        }
    );
}
