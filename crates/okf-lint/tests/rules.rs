//! Rule-by-rule tests over in-memory bundles.

use std::collections::BTreeSet;

use okf_core::{BundleRelPath, BundleSnapshot, Now, parse_file};
use okf_lint::{Diagnostic, LintOptions, LintReport, RuleCode, Severity, check_bundle};

#[expect(clippy::unwrap_used, reason = "helper for fixed, valid test literals")]
fn p(s: &str) -> BundleRelPath {
    BundleRelPath::new(s).unwrap()
}

#[expect(clippy::unwrap_used, reason = "helper for fixed, valid test literals")]
fn now() -> Now {
    Now::parse_rfc3339("2026-12-09T09:00:00Z").unwrap()
}

fn snapshot(files: &[(&str, &str)], assets: &[&str]) -> BundleSnapshot {
    let mut snap = BundleSnapshot::new();
    for (path, raw) in files {
        snap.insert_file(parse_file(&p(path), raw));
    }
    for asset in assets {
        snap.insert_asset(p(asset));
    }
    snap
}

fn lint(files: &[(&str, &str)], assets: &[&str]) -> LintReport {
    check_bundle(&snapshot(files, assets), now(), &LintOptions::default())
}

fn with_code(report: &LintReport, code: RuleCode) -> Vec<&Diagnostic> {
    report
        .diagnostics
        .iter()
        .filter(|d| d.code == code)
        .collect()
}

fn codes(report: &LintReport) -> Vec<(String, RuleCode)> {
    report
        .diagnostics
        .iter()
        .map(|d| (d.path.to_string(), d.code))
        .collect()
}

fn assert_clean(report: &LintReport) {
    assert!(report.diagnostics.is_empty(), "{:#?}", report.diagnostics);
}

const ROOT_INDEX: &str = "---\nokf_version: \"0.3\"\ntitle: KB\n---\n# KB\n\n- [Revenue](metrics/revenue.md)\n- [Log](log.md)\n";

fn valid_bundle() -> Vec<(&'static str, &'static str)> {
    vec![
        ("index.md", ROOT_INDEX),
        (
            "metrics/index.md",
            "# Metrics\n\n- [Revenue](revenue.md)\n- [Old revenue](old-revenue.md)\n",
        ),
        (
            "log.md",
            "# Log\n\n## 2026-12-08\n\n- Added revenue.\n\n## 2026-11-30\n\n- Added orders.\n\n## 2026-01-02\n\n- Initialized.\n",
        ),
        (
            "metrics/revenue.md",
            "---\ntype: Metric\ntitle: Revenue\nsources:\n  - id: s1\n    resource: https://example.com/q/1\n  - id: scope\n    resource: all queries in BigQuery project X\nstale_after: 2027-06-01\ngenerated:\n  by: agent/1.0\n  at: 2026-12-01T10:00:00Z\nverified:\n  - by: human:alice\n    at: 2026-12-02\n---\n# Revenue\n\nRevenue is gross bookings.[^s1] Scope is broad.[^scope]\nSee [orders](../tables/orders.md#columns) and ![chart](../img/chart.png).\n\n[^s1]: Query one.\n[^scope]: Every query.\n",
        ),
        (
            "metrics/old-revenue.md",
            "---\ntype: Metric\nstatus: deprecated\nsuperseded_by: /metrics/revenue.md\n---\n# Old revenue\n",
        ),
        (
            "tables/orders.md",
            "---\ntype: Table\nresource: bigquery://p.d.orders\n---\n# Orders\n\n## Columns\n",
        ),
        (
            "computations/daily.md",
            "---\ntype: Attested Computation\nruntime: bigquery\ncomputation: ../sql/daily.sql\nparameters:\n  - name: day\n    type: date\nexecutor:\n  resource: /tools/run.sh\nattester:\n  resource: /checks/check.py\n---\n# Daily\n",
        ),
        (
            "computations/inline.md",
            "---\ntype: Attested Computation\nruntime: duckdb\nattester:\n  resource: /checks/check.py\n---\n# Inline\n\n## Computation\n\n```sql\nselect 1\n```\n",
        ),
    ]
}

const VALID_ASSETS: &[&str] = &[
    "img/chart.png",
    "sql/daily.sql",
    "tools/run.sh",
    "checks/check.py",
];

#[test]
fn valid_bundle_is_clean() {
    let report = lint(&valid_bundle(), VALID_ASSETS);
    assert_clean(&report);
    assert_eq!(report.summary, okf_lint::LintSummary::default());
    assert!(!report.should_fail(&LintOptions {
        strict: true,
        fail_on_stale: true,
        ..LintOptions::default()
    }));
}

#[test]
fn okf001_yaml_problems() {
    let report = lint(
        &[
            ("dup.md", "---\ntype: A\ntype: B\n---\n"),
            ("syntax.md", "---\ntype: [unclosed\n---\n"),
            ("unterminated.md", "---\ntype: A\n"),
            ("list.md", "---\n- a\n- b\n---\n"),
            ("tag.md", "---\ntype: !custom A\n---\n"),
            ("shape.md", "---\ntype: A\ntitle:\n  nested: 1\n---\n"),
        ],
        &[],
    );
    let okf001: BTreeSet<String> = with_code(&report, RuleCode::Okf001)
        .iter()
        .map(|d| d.path.to_string())
        .collect();
    assert_eq!(
        okf001,
        [
            "dup.md",
            "list.md",
            "shape.md",
            "syntax.md",
            "tag.md",
            "unterminated.md"
        ]
        .into_iter()
        .map(String::from)
        .collect()
    );
    assert!(
        with_code(&report, RuleCode::Okf001)
            .iter()
            .all(|d| d.severity == Severity::Error)
    );
    let shape = with_code(&report, RuleCode::Okf001)
        .into_iter()
        .find(|d| d.path == p("shape.md"))
        .unwrap();
    assert_eq!(shape.field.as_deref(), Some("title"));
    assert_eq!(shape.line, Some(4));
    // Broken YAML is reported once as OKF001, not again as an unmanaged file.
    let okf105: Vec<_> = with_code(&report, RuleCode::Okf105);
    assert!(
        okf105
            .iter()
            .all(|d| !matches!(d.path.as_str(), "syntax.md" | "list.md" | "unterminated.md")),
        "{okf105:#?}"
    );
}

#[test]
fn okf002_reserved_files() {
    let report = lint(
        &[
            ("index.md", ROOT_INDEX),
            ("sub/index.md", "---\ntitle: nope\n---\n# Sub\n"),
            ("log.md", "---\ntitle: log\n---\n# Log\n\n## yesterday\n"),
        ],
        &[],
    );
    let lines: Vec<_> = with_code(&report, RuleCode::Okf002)
        .iter()
        .map(|d| (d.path.to_string(), d.line))
        .collect();
    assert_eq!(
        lines,
        vec![
            ("log.md".to_owned(), Some(1)),
            ("log.md".to_owned(), Some(6)),
            ("sub/index.md".to_owned(), Some(1)),
        ]
    );
}

#[test]
fn okf002_log_dates_must_be_newest_first() {
    let report = lint(
        &[(
            "log.md",
            "# Log\n\n## 2026-12-01\n\n## 2026-11-01\n\n## 2026-11-15\n\n## 2026-11-01\n\n## 2025-01-01\n",
        )],
        &[],
    );
    let okf002 = with_code(&report, RuleCode::Okf002);
    assert_eq!(okf002.len(), 1, "{okf002:#?}");
    assert_eq!(okf002[0].line, Some(7));
    assert!(okf002[0].message.contains("2026-11-15"));
    assert!(okf002[0].message.contains("2026-11-01"));
}

#[test]
fn okf003_invalid_timestamps() {
    let report = lint(
        &[(
            "a.md",
            "---\ntype: A\nstale_after: next week\nverified:\n  - by: human:a\n    at: 2026-12-01T10:00:00\n---\n",
        )],
        &[],
    );
    let fields: Vec<_> = with_code(&report, RuleCode::Okf003)
        .iter()
        .map(|d| d.field.clone().unwrap())
        .collect();
    assert_eq!(fields, vec!["stale_after", "verified[0].at"]);
    // A malformed deadline is OKF003, not OKF101.
    assert_eq!(
        with_code(&report, RuleCode::Okf101),
        Vec::<&Diagnostic>::new()
    );
}

#[test]
fn okf004_missing_family_keys() {
    let report = lint(
        &[(
            "a.md",
            "---\ntype: A\nsources:\n  - id: s1\ngenerated:\n  at: 2026-12-01\nverified:\n  - by: human:a\nparameters:\n  - name: x\n---\n",
        )],
        &[],
    );
    let okf004 = with_code(&report, RuleCode::Okf004);
    assert_eq!(okf004.len(), 4, "{okf004:#?}");
    assert!(okf004.iter().all(|d| d.severity == Severity::Error));
}

#[test]
fn okf005_escaping_links_and_path_fields() {
    let report = lint(
        &[
            (
                "a/b.md",
                "---\ntype: A\nresource: ../../outside\nsources:\n  - resource: ../../../secrets.md\n  - resource: all queries in BigQuery project X\nstatus: deprecated\nsuperseded_by: ../../elsewhere.md\nexecutor:\n  resource: ../../run.sh\nattester:\n  resource: ../../check.py\ncomputation: ../../q.sql\n---\n[up](../../x.md) ![img](../../i.png)\n",
            ),
            ("index.md", "# KB\n\n[out](../x.md)\n"),
        ],
        &[],
    );
    let okf005: Vec<_> = with_code(&report, RuleCode::Okf005)
        .iter()
        .map(|d| (d.path.to_string(), d.field.clone()))
        .collect();
    assert_eq!(
        okf005,
        vec![
            ("a/b.md".to_owned(), Some("resource".to_owned())),
            ("a/b.md".to_owned(), Some("sources[0].resource".to_owned())),
            ("a/b.md".to_owned(), Some("superseded_by".to_owned())),
            ("a/b.md".to_owned(), Some("executor.resource".to_owned())),
            ("a/b.md".to_owned(), Some("attester.resource".to_owned())),
            ("a/b.md".to_owned(), Some("computation".to_owned())),
            ("a/b.md".to_owned(), None),
            ("a/b.md".to_owned(), None),
            ("index.md".to_owned(), None),
        ]
    );
    // Escaping values are not also reported as missing (OKF104) or as a broken successor (OKF102 target).
    assert_eq!(
        with_code(&report, RuleCode::Okf104),
        Vec::<&Diagnostic>::new()
    );
    assert_eq!(
        with_code(&report, RuleCode::Okf102),
        Vec::<&Diagnostic>::new()
    );
}

#[test]
fn okf005_ignores_prose_scope_descriptors() {
    let report = lint(
        &[(
            "a.md",
            "---\ntype: A\nsources:\n  - resource: all queries in BigQuery project X\n  - resource: \"every dashboard under ../ team folders\"\n---\n",
        )],
        &[],
    );
    assert_clean(&report);
}

#[test]
fn okf006_attested_computation_gaps() {
    let report = lint(
        &[
            (
                "no-runtime.md",
                "---\ntype: Attested Computation\nattester:\n  resource: /c.py\n---\n## Computation\n\n```sql\nselect 1\n```\n",
            ),
            (
                "no-computation.md",
                "---\ntype: Attested Computation\nruntime: bigquery\nattester:\n  resource: /c.py\n---\n## Computation\n\nProse only.\n",
            ),
            (
                "missing-file.md",
                "---\ntype: Attested Computation\nruntime: bigquery\ncomputation: sql/nope.sql\nattester:\n  resource: /c.py\n---\n",
            ),
            (
                "escaping-file.md",
                "---\ntype: Attested Computation\nruntime: bigquery\ncomputation: ../../q.sql\nattester:\n  resource: /c.py\n---\n",
            ),
        ],
        &["c.py"],
    );
    let okf006: Vec<_> = with_code(&report, RuleCode::Okf006)
        .iter()
        .map(|d| (d.path.to_string(), d.field.clone().unwrap(), d.line))
        .collect();
    assert_eq!(
        okf006,
        vec![
            (
                "missing-file.md".to_owned(),
                "computation".to_owned(),
                Some(4)
            ),
            (
                "no-computation.md".to_owned(),
                "computation".to_owned(),
                Some(2)
            ),
            // Reported once even though both the parser and attestability flag it.
            ("no-runtime.md".to_owned(), "runtime".to_owned(), Some(2)),
        ]
    );
    // A missing computation file is OKF006's job, not OKF104's; escaping is OKF005's.
    assert_eq!(
        with_code(&report, RuleCode::Okf104),
        Vec::<&Diagnostic>::new()
    );
    assert_eq!(
        codes(&report)
            .iter()
            .filter(|(path, _)| path == "escaping-file.md")
            .count(),
        1
    );
    assert_eq!(
        with_code(&report, RuleCode::Okf005)[0].path,
        p("escaping-file.md")
    );
}

#[test]
fn okf101_stale_concepts() {
    let files = [
        ("stale.md", "---\ntype: A\nstale_after: 2026-12-01\n---\n"),
        (
            "exact.md",
            "---\ntype: A\nstale_after: 2026-12-09T09:00:00Z\n---\n",
        ),
        ("fresh.md", "---\ntype: A\nstale_after: 2026-12-10\n---\n"),
        ("none.md", "---\ntype: A\n---\n"),
    ];
    let report = lint(&files, &[]);
    let stale: Vec<_> = with_code(&report, RuleCode::Okf101)
        .iter()
        .map(|d| (d.path.to_string(), d.line))
        .collect();
    assert_eq!(
        stale,
        vec![
            ("exact.md".to_owned(), Some(3)),
            ("stale.md".to_owned(), Some(3)),
        ]
    );
    assert_eq!(report.summary.stale_count, 2);
    assert_eq!(report.summary.warning_count, 2);
    assert!(
        with_code(&report, RuleCode::Okf101)[1]
            .message
            .contains("2026-12-01")
    );
}

#[test]
fn okf102_supersession_hygiene() {
    let report = lint(
        &[
            ("current.md", "---\ntype: A\n---\n"),
            ("no-successor.md", "---\ntype: A\nstatus: deprecated\n---\n"),
            (
                "not-deprecated.md",
                "---\ntype: A\nstatus: stable\nsuperseded_by: current.md\n---\n",
            ),
            (
                "missing.md",
                "---\ntype: A\nstatus: deprecated\nsuperseded_by: gone.md\n---\n",
            ),
            (
                "to-asset.md",
                "---\ntype: A\nstatus: deprecated\nsuperseded_by: /pic.png\n---\n",
            ),
            (
                "to-unmanaged.md",
                "---\ntype: A\nstatus: deprecated\nsuperseded_by: README.md\n---\n",
            ),
            ("README.md", "# Readme\n"),
            (
                "chain.md",
                "---\ntype: A\nstatus: deprecated\nsuperseded_by: no-successor.md\n---\n",
            ),
            (
                "cycle-a.md",
                "---\ntype: A\nstatus: deprecated\nsuperseded_by: cycle-b.md\n---\n",
            ),
            (
                "cycle-b.md",
                "---\ntype: A\nstatus: deprecated\nsuperseded_by: cycle-a\n---\n",
            ),
            (
                "self.md",
                "---\ntype: A\nstatus: deprecated\nsuperseded_by: self.md\n---\n",
            ),
            (
                "ok.md",
                "---\ntype: A\nstatus: deprecated\nsuperseded_by: current\n---\n",
            ),
        ],
        &["pic.png"],
    );
    let found: Vec<_> = with_code(&report, RuleCode::Okf102)
        .iter()
        .map(|d| (d.path.to_string(), d.message.clone()))
        .collect();
    let paths: Vec<&str> = found.iter().map(|(path, _)| path.as_str()).collect();
    assert_eq!(
        paths,
        vec![
            "chain.md",
            "cycle-a.md",
            "cycle-b.md",
            "missing.md",
            "no-successor.md",
            "not-deprecated.md",
            "self.md",
            "to-asset.md",
            "to-unmanaged.md",
        ],
        "{found:#?}"
    );
    let message = |path: &str| {
        found
            .iter()
            .find(|(p, _)| p == path)
            .map(|(_, m)| m.clone())
            .unwrap()
    };
    assert!(message("chain.md").contains("itself deprecated"));
    assert!(message("cycle-a.md").contains("cycle"));
    assert!(message("cycle-b.md").contains("cycle"));
    assert!(message("self.md").contains("cycle"));
    assert!(message("missing.md").contains("`gone.md`"));
    assert!(message("no-successor.md").contains("without `superseded_by`"));
    assert!(message("not-deprecated.md").contains("`stable`"));
    assert!(message("to-asset.md").contains("not a concept"));
    assert!(message("to-unmanaged.md").contains("not a concept"));
}

#[test]
fn okf103_footnotes_need_sources() {
    let report = lint(
        &[(
            "a.md",
            "---\ntype: A\nsources:\n  - id: s1\n    resource: https://x\n---\nKnown.[^s1] Unknown.[^s2] Code `[^s3]`.\n\n[^s1]: one\n[^s2]: two\n",
        )],
        &[],
    );
    let okf103 = with_code(&report, RuleCode::Okf103);
    assert_eq!(okf103.len(), 1, "{okf103:#?}");
    assert_eq!(okf103[0].line, Some(7));
    assert!(okf103[0].message.contains("[^s2]"));
}

#[test]
fn okf104_broken_in_bundle_targets() {
    let report = lint(
        &[
            (
                "a/b.md",
                "---\ntype: A\nresource: /not/checked\nsources:\n  - resource: /docs/missing.md\n  - resource: ./here.md\n  - resource: notes about missing things\ncomputation: q.sql\nexecutor:\n  resource: /tools/run.sh\nattester:\n  resource: check.py\n---\n[ok](../c.md) [dir](../c/) [missing](missing.md#x) [frag](#top) [web](https://x.y)\n![gone](gone.png)\n",
            ),
            ("c.md", "---\ntype: A\n---\n"),
            ("c/d.md", "---\ntype: A\n---\n"),
            ("index.md", "# KB\n\n[nothing](nothing.md)\n"),
            ("notes/x.md", "# unmanaged\n\n[broken](nope.md)\n"),
        ],
        &["a/here.md.bak"],
    );
    let okf104: Vec<_> = with_code(&report, RuleCode::Okf104)
        .iter()
        .map(|d| (d.path.to_string(), d.field.clone(), d.line))
        .collect();
    assert_eq!(
        okf104,
        vec![
            (
                "a/b.md".to_owned(),
                Some("sources[0].resource".to_owned()),
                Some(5)
            ),
            (
                "a/b.md".to_owned(),
                Some("sources[1].resource".to_owned()),
                Some(6)
            ),
            ("a/b.md".to_owned(), Some("computation".to_owned()), Some(8)),
            (
                "a/b.md".to_owned(),
                Some("executor.resource".to_owned()),
                Some(10)
            ),
            (
                "a/b.md".to_owned(),
                Some("attester.resource".to_owned()),
                Some(12)
            ),
            ("a/b.md".to_owned(), None, Some(14)),
            ("a/b.md".to_owned(), None, Some(15)),
            ("index.md".to_owned(), None, Some(3)),
        ]
    );
    // Unmanaged notes are not OKF documents; their links are not linted.
    assert!(okf104.iter().all(|(path, _, _)| path != "notes/x.md"));
}

#[test]
fn okf104_unencoded_whitespace_in_bundle_references() {
    let report = lint(
        &[
            (
                "a.md",
                "---\ntype: A\nresource: https://example.com/a b\nsources:\n  - resource: all queries in BigQuery project X\n  - resource: my concept.md\n  - resource: my%20concept.md\nexecutor:\n  resource: run me.sh\n---\n[ok](my%20concept.md) [bad](<my concept.md>) [ext](<https://x.test/a b>)\n",
            ),
            ("my concept.md", "---\ntype: A\n---\n"),
            ("run me.sh", "echo\n"),
        ],
        &[],
    );
    let okf104: Vec<_> = with_code(&report, RuleCode::Okf104)
        .iter()
        .map(|d| (d.field.clone(), d.message.contains("unencoded whitespace")))
        .collect();
    assert_eq!(
        okf104,
        vec![
            (Some("sources[1].resource".to_owned()), true),
            (Some("executor.resource".to_owned()), true),
            (None, true),
        ]
    );
}

#[test]
fn okf105_unmanaged_markdown_and_ignored_paths() {
    let files = [
        ("README.md", "# Readme\n"),
        ("daily/2026-12-09.md", "Today.\n"),
        ("untyped.md", "---\ntitle: No type\n---\n"),
        ("empty-type.md", "---\ntype: \"\"\n---\n"),
        ("index.md", "# KB\n"),
        ("sub/index.md", "# Sub\n"),
        ("log.md", "# Log\n"),
    ];
    let snap = snapshot(&files, &[]);
    let report = check_bundle(&snap, now(), &LintOptions::default());
    let okf105: Vec<_> = with_code(&report, RuleCode::Okf105)
        .iter()
        .map(|d| d.path.to_string())
        .collect();
    assert_eq!(
        okf105,
        vec![
            "README.md",
            "daily/2026-12-09.md",
            "empty-type.md",
            "untyped.md"
        ]
    );

    let options = LintOptions {
        ignored_paths: [p("daily/2026-12-09.md")].into_iter().collect(),
        ..LintOptions::default()
    };
    let report = check_bundle(&snap, now(), &options);
    let okf105: Vec<_> = with_code(&report, RuleCode::Okf105)
        .iter()
        .map(|d| d.path.to_string())
        .collect();
    assert_eq!(okf105, vec!["README.md", "empty-type.md", "untyped.md"]);
}

#[test]
fn okf106_case_collisions() {
    let report = lint(
        &[
            ("Notes/Alpha.md", "---\ntype: A\n---\n"),
            ("notes/alpha.md", "---\ntype: A\n---\n"),
            ("other.md", "---\ntype: A\n---\n"),
        ],
        &["img/Pic.PNG", "img/pic.png"],
    );
    let okf106: Vec<_> = with_code(&report, RuleCode::Okf106)
        .iter()
        .map(|d| d.path.to_string())
        .collect();
    assert_eq!(
        okf106,
        vec![
            "Notes/Alpha.md",
            "img/Pic.PNG",
            "img/pic.png",
            "notes/alpha.md"
        ]
    );
    assert!(
        with_code(&report, RuleCode::Okf106)[0]
            .message
            .contains("`notes/alpha.md`")
    );
}

#[test]
fn okf106_directory_segments_that_differ_only_by_case() {
    let report = lint(
        &[
            ("Notes/a.md", "---\ntype: A\n---\n"),
            ("Notes/c.md", "---\ntype: A\n---\n"),
            ("notes/b.md", "---\ntype: A\n---\n"),
            ("notes2/d.md", "---\ntype: A\n---\n"),
        ],
        &[],
    );
    let okf106 = with_code(&report, RuleCode::Okf106);
    let paths: Vec<_> = okf106.iter().map(|d| d.path.to_string()).collect();
    assert_eq!(paths, vec!["Notes/a.md", "notes/b.md"]);
    assert!(okf106[0].message.contains("directory `Notes/`"));
    assert!(okf106[0].message.contains("`notes/` (`notes/b.md`)"));
}

#[test]
fn obs201_unambiguous_wikilinks_are_fixable_losslessly() {
    let raw = "---\ntype: Metric\ntitle:   \"Odd  spacing\"   # keep me\ntags: [a,   b]\n---\n# Revenue\n\nSee [[Orders]] and [[Orders#Columns|the columns]].\n";
    let files = [
        ("metrics/revenue.md", raw),
        ("tables/Orders.md", "---\ntype: Table\n---\n# Orders\n"),
    ];
    let report = lint(&files, &[]);
    let obs201 = with_code(&report, RuleCode::Obs201);
    assert_eq!(obs201.len(), 2, "{obs201:#?}");
    assert!(obs201.iter().all(|d| d.fix.is_some() && d.line == Some(8)));
    assert_eq!(report.summary.fixable_count, 2);

    let path = p("metrics/revenue.md");
    let plan = report.fix_plan();
    assert_eq!(plan.len(), 1);
    assert_eq!(plan[&path].len(), 2);

    let fixed = report.apply_fixes_for_file(&path, raw).unwrap().unwrap();
    let (front, _) = raw.split_at(raw.find("# Revenue").unwrap());
    assert!(
        fixed.starts_with(front),
        "frontmatter must be kept verbatim:\n{fixed}"
    );
    assert!(
        fixed.ends_with(
            "See [Orders](../tables/Orders.md) and [the columns](../tables/Orders.md#Columns).\n"
        ),
        "{fixed}"
    );
    assert_eq!(
        report
            .apply_fixes_for_file(&p("tables/Orders.md"), "x")
            .unwrap(),
        None
    );

    // The fixed file lints clean.
    let refixed = lint(&[("metrics/revenue.md", &fixed), files[1]], &[]);
    assert_clean(&refixed);
}

#[test]
fn obs201_unresolvable_wikilinks_warn_without_fix() {
    let report = lint(
        &[
            (
                "note.md",
                "---\ntype: A\n---\n[[Twin]] [[Nowhere]] ![[Twin]] ![[pic.png]] `[[code]]`\n",
            ),
            ("a/Twin.md", "---\ntype: A\n---\n"),
            ("b/Twin.md", "---\ntype: A\n---\n"),
            ("plain.md", "# unmanaged [[Twin]]\n"),
        ],
        &["img/pic.png"],
    );
    let obs201 = with_code(&report, RuleCode::Obs201);
    assert_eq!(obs201.len(), 4, "{obs201:#?}");
    assert!(
        obs201
            .iter()
            .all(|d| d.path == p("note.md") && d.fix.is_none())
    );
    let messages: Vec<&str> = obs201.iter().map(|d| d.message.as_str()).collect();
    assert!(
        messages
            .iter()
            .any(|m| m.contains("several files") && m.contains("`a/Twin.md`"))
    );
    assert!(messages.iter().any(|m| m.contains("matches no file")));
    assert!(
        messages
            .iter()
            .any(|m| m.contains("embeds are not rewritten"))
    );
    assert_eq!(report.summary.fixable_count, 0);
    assert!(report.fix_plan().is_empty());
}

#[test]
fn should_fail_policies() {
    let options = |strict, fail_on_stale| LintOptions {
        strict,
        fail_on_stale,
        ..LintOptions::default()
    };

    let warning_only = lint(&[("README.md", "# Readme\n")], &[]);
    assert_eq!(warning_only.summary.warning_count, 1);
    assert!(!warning_only.should_fail(&options(false, false)));
    assert!(warning_only.should_fail(&options(true, false)));
    assert!(!warning_only.should_fail(&options(false, true)));

    let stale = lint(
        &[("a.md", "---\ntype: A\nstale_after: 2026-01-01\n---\n")],
        &[],
    );
    assert_eq!(stale.summary.stale_count, 1);
    assert!(!stale.should_fail(&options(false, false)));
    assert!(stale.should_fail(&options(false, true)));
    assert!(stale.should_fail(&options(true, false)));

    let error = lint(&[("a.md", "---\ntype: A\ntype: B\n---\n")], &[]);
    assert_eq!(error.summary.error_count, 1);
    assert!(error.should_fail(&options(false, false)));
}

#[test]
fn diagnostics_are_sorted_and_deterministic() {
    let mut files = valid_bundle();
    files.push(("z.md", "# z\n"));
    files.push((
        "a.md",
        "---\ntype: A\ntype: B\nstale_after: 2026-01-01\n---\n[[Revenue]] [x](missing.md)\n",
    ));
    let first = lint(&files, VALID_ASSETS);
    files.reverse();
    let second = lint(&files, VALID_ASSETS);
    assert_eq!(first, second);
    let mut sorted = first.diagnostics.clone();
    sorted.sort();
    assert_eq!(first.diagnostics, sorted);
    let keys: Vec<_> = first
        .diagnostics
        .iter()
        .map(|d| (d.path.to_string(), d.line, d.code))
        .collect();
    assert_eq!(
        keys,
        vec![
            ("a.md".to_owned(), Some(3), RuleCode::Okf001),
            ("a.md".to_owned(), Some(4), RuleCode::Okf101),
            ("a.md".to_owned(), Some(6), RuleCode::Okf104),
            ("a.md".to_owned(), Some(6), RuleCode::Obs201),
            ("z.md".to_owned(), Some(1), RuleCode::Okf105),
        ]
    );
}

#[test]
fn rule_codes_and_severities() {
    let printed: Vec<_> = RuleCode::ALL.iter().map(|c| c.as_str()).collect();
    assert_eq!(
        printed,
        vec![
            "OKF001", "OKF002", "OKF003", "OKF004", "OKF005", "OKF006", "OKF101", "OKF102",
            "OKF103", "OKF104", "OKF105", "OKF106", "OBS201"
        ]
    );
    for code in RuleCode::ALL {
        let expected = if code.as_str().starts_with("OKF0") {
            Severity::Error
        } else {
            Severity::Warning
        };
        assert_eq!(code.severity(), expected, "{code}");
    }
}
