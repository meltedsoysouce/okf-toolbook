//! Comprehensive integration tests for `okf-store`: discovery, security boundaries,
//! `BundleReader`, and atomic `BundleWriter` mutations.

use std::collections::BTreeMap;
use std::error::Error;
use std::fs;

use camino::{Utf8Path, Utf8PathBuf};
use okf_core::author::TtlDuration;
use okf_core::{
    Attestability, AttestabilityGap, BundleEntry, BundleRelPath, LifecycleStatus, Now,
    OkfTimestamp, split_frontmatter,
};
use okf_store::{
    BundleReader, BundleWriter, CONFIG_FILE_NAME, CreateConceptRequest, InitBundleRequest,
    StoreError, VaultConfig, discover_bundle_root, normalize_concept_rel_input,
    normalize_os_rel_input,
};
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn Error>>;

fn utf8_tempdir() -> Result<(TempDir, Utf8PathBuf), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let path = Utf8PathBuf::from_path_buf(dir.path().to_path_buf())
        .map_err(|_| "tempdir path was not UTF-8")?;
    Ok((dir, path))
}

fn fixed_now() -> Result<Now, Box<dyn Error>> {
    Ok(Now::parse_rfc3339("2026-12-09T07:48:00+09:00")?)
}

#[test]
fn discovers_bundle_root_via_config_or_root_index_skipping_subdir_index() -> TestResult {
    // 1. Discovery via `.okf.toml`
    let (_tmp1, root1) = utf8_tempdir()?;
    fs::write(root1.join(CONFIG_FILE_NAME), "auto_update_index = true\n")?;
    let nested1 = root1.join("projects/okf/sub");
    fs::create_dir_all(&nested1)?;
    assert_eq!(discover_bundle_root(&nested1)?, root1);

    // 2. Discovery via root `index.md` (`okf_version: "0.3"`), skipping subdir `index.md`
    let (_tmp2, root2) = utf8_tempdir()?;
    fs::write(
        root2.join("index.md"),
        "---\nokf_version: \"0.3\"\ntitle: Sample Vault\n---\n\n# Contents\n",
    )?;
    let sub2 = root2.join("metrics");
    let deep2 = sub2.join("revenue");
    fs::create_dir_all(&deep2)?;
    // Subdirectory `index.md` has no `okf_version` and must not hijack bundle root discovery.
    fs::write(sub2.join("index.md"), "# Metrics\n\n* [ARR](arr.md)\n")?;
    let leaf_file = deep2.join("arr.md");
    fs::write(&leaf_file, "---\ntype: Metric\n---\n")?;

    assert_eq!(discover_bundle_root(&deep2)?, root2);
    assert_eq!(discover_bundle_root(&leaf_file)?, root2);

    // 3. Uninitialized directory fails `discover_bundle_root`, while `BundleReader::open` succeeds
    let (_tmp3, empty_root) = utf8_tempdir()?;
    assert!(matches!(
        discover_bundle_root(&empty_root),
        Err(StoreError::BundleNotFound { .. })
    ));
    let explicit_reader = BundleReader::open(&empty_root)?;
    assert_eq!(explicit_reader.root(), empty_root.as_path());
    assert_eq!(explicit_reader.config(), &VaultConfig::default());
    let loaded = explicit_reader.load_bundle()?;
    assert!(loaded.snapshot.files().is_empty());
    assert!(loaded.snapshot.assets().is_empty());
    Ok(())
}

#[test]
fn excludes_dot_directories_and_tracks_ignore_globs() -> TestResult {
    let (_tmp, root) = utf8_tempdir()?;
    fs::write(
        root.join(CONFIG_FILE_NAME),
        "ignore_globs = [\"daily/**\", \"templates/**\"]\n",
    )?;

    // Dot directories and dot files must be completely excluded from the bundle.
    fs::create_dir_all(root.join(".obsidian"))?;
    fs::write(root.join(".obsidian/workspace.json"), "{\"main\":{}}")?;
    fs::create_dir_all(root.join(".trash"))?;
    fs::write(
        root.join(".trash/old.md"),
        "---\ntype: Runbook\n---\n# Trash\n",
    )?;
    fs::create_dir_all(root.join(".git"))?;
    fs::write(root.join(".git/HEAD"), "ref: refs/heads/main\n")?;
    fs::write(root.join(".hidden-note.md"), "---\ntype: Note\n---\n")?;

    // Normal bundle files + ignored paths + asset.
    fs::create_dir_all(root.join("notes"))?;
    fs::write(
        root.join("notes/auth.md"),
        "---\ntype: Runbook\n---\n# Auth\n",
    )?;
    fs::create_dir_all(root.join("daily"))?;
    fs::write(root.join("daily/2026-12-09.md"), "# Daily scratch\n")?;
    fs::create_dir_all(root.join("templates"))?;
    fs::write(root.join("templates/base.md"), "---\ntype: Template\n---\n")?;
    fs::create_dir_all(root.join("assets"))?;
    fs::write(root.join("assets/arch.svg"), "<svg/>")?;

    let reader = BundleReader::discover(&root.join("notes"))?;
    let loaded = reader.load_bundle()?;

    let md_paths: Vec<&str> = loaded
        .snapshot
        .files()
        .keys()
        .map(BundleRelPath::as_str)
        .collect();
    assert_eq!(
        md_paths,
        vec!["daily/2026-12-09.md", "notes/auth.md", "templates/base.md",]
    );

    let asset_paths: Vec<&str> = loaded
        .snapshot
        .assets()
        .iter()
        .map(BundleRelPath::as_str)
        .collect();
    assert_eq!(asset_paths, vec!["assets/arch.svg"]);

    let ignored: Vec<&str> = loaded
        .ignored_paths
        .iter()
        .map(BundleRelPath::as_str)
        .collect();
    assert_eq!(ignored, vec!["daily/2026-12-09.md", "templates/base.md"]);

    let scanned = reader.scan_frontmatters()?;
    let scanned_paths: Vec<&str> = scanned.iter().map(|r| r.path.as_str()).collect();
    assert_eq!(
        scanned_paths,
        vec!["daily/2026-12-09.md", "notes/auth.md", "templates/base.md",]
    );
    assert!(scanned.iter().all(|r| r.parsed.markdown.is_none()));

    // Direct reads and writes to dot-paths are blocked even if constructed via `BundleRelPath::new`.
    let hidden = BundleRelPath::new(".obsidian/workspace.json")?;
    assert!(matches!(
        reader.read_text(&hidden),
        Err(StoreError::HiddenPath { .. })
    ));
    let writer = BundleWriter::open(&root)?;
    assert!(matches!(
        writer.write_atomic(&BundleRelPath::new(".trash/sneaky.md")?, "nope"),
        Err(StoreError::HiddenPath { .. })
    ));
    Ok(())
}

#[cfg(unix)]
#[test]
fn blocks_escaping_symlinks_on_read_scan_load_and_write() -> TestResult {
    use std::os::unix::fs::symlink;

    let (_outside_tmp, outside_dir) = utf8_tempdir()?;
    let outside_secret = outside_dir.join("secret.md");
    fs::write(&outside_secret, "---\ntype: Secret\n---\nTop secret\n")?;
    let outside_subdir = outside_dir.join("ext-sub");
    fs::create_dir_all(&outside_subdir)?;
    fs::write(outside_subdir.join("leak.md"), "# Leak\n")?;

    // Case A: file symlink pointing outside bundle
    let (_tmp1, root1) = utf8_tempdir()?;
    fs::write(root1.join("valid.md"), "---\ntype: Note\n---\n# Valid\n")?;
    symlink(
        outside_secret.as_std_path(),
        root1.join("escape.md").as_std_path(),
    )?;

    let reader1 = BundleReader::open(&root1)?;
    let writer1 = BundleWriter::open(&root1)?;
    let escape_rel = BundleRelPath::new("escape.md")?;

    assert!(matches!(
        reader1.read_text(&escape_rel),
        Err(StoreError::SymlinkEscapesBundle { .. })
    ));
    assert!(matches!(
        reader1.load_bundle(),
        Err(StoreError::SymlinkEscapesBundle { .. })
    ));
    assert!(matches!(
        reader1.scan_frontmatters(),
        Err(StoreError::SymlinkEscapesBundle { .. })
    ));
    assert!(matches!(
        writer1.write_atomic(&escape_rel, "overwrite attempt"),
        Err(StoreError::SymlinkEscapesBundle { .. })
    ));
    assert_eq!(
        fs::read_to_string(&outside_secret)?,
        "---\ntype: Secret\n---\nTop secret\n"
    );

    // Case B: directory symlink pointing outside bundle (blocks reading & creating nested files)
    let (_tmp2, root2) = utf8_tempdir()?;
    symlink(
        outside_subdir.as_std_path(),
        root2.join("portal").as_std_path(),
    )?;

    let reader2 = BundleReader::open(&root2)?;
    let writer2 = BundleWriter::open(&root2)?;
    assert!(matches!(
        reader2.read_text(&BundleRelPath::new("portal/leak.md")?),
        Err(StoreError::SymlinkEscapesBundle { .. })
    ));
    assert!(matches!(
        reader2.scan_frontmatters(),
        Err(StoreError::SymlinkEscapesBundle { .. })
    ));
    assert!(matches!(
        writer2.write_atomic(&BundleRelPath::new("portal/nested/new.md")?, "escape write"),
        Err(StoreError::SymlinkEscapesBundle { .. })
    ));
    assert!(!outside_subdir.join("nested").exists());

    // Case C: dangling symlink pointing to a non-existent file outside bundle
    let (_tmp3, root3) = utf8_tempdir()?;
    let dangling_target = outside_dir.join("does-not-exist-yet.md");
    symlink(
        dangling_target.as_std_path(),
        root3.join("dangling.md").as_std_path(),
    )?;
    let reader3 = BundleReader::open(&root3)?;
    let writer3 = BundleWriter::open(&root3)?;
    let dangling_rel = BundleRelPath::new("dangling.md")?;
    assert!(matches!(
        reader3.read_text(&dangling_rel),
        Err(StoreError::SymlinkEscapesBundle { .. })
    ));
    assert!(matches!(
        reader3.load_bundle(),
        Err(StoreError::SymlinkEscapesBundle { .. })
    ));
    assert!(matches!(
        writer3.write_atomic(&dangling_rel, "blocked"),
        Err(StoreError::SymlinkEscapesBundle { .. })
    ));
    assert!(!dangling_target.exists());

    // Case D: in-bundle directory symlink cycle is caught cleanly without hanging
    let (_tmp4, root4) = utf8_tempdir()?;
    fs::create_dir_all(root4.join("sub"))?;
    symlink(
        Utf8Path::new("..").as_std_path(),
        root4.join("sub/cycle").as_std_path(),
    )?;
    let reader4 = BundleReader::open(&root4)?;
    assert!(matches!(
        reader4.load_bundle(),
        Err(StoreError::SymlinkLoop { .. })
    ));
    Ok(())
}

#[test]
fn idempotent_init_bundle_preserves_existing_root_frontmatter_byte_for_byte() -> TestResult {
    let (_tmp, root) = utf8_tempdir()?;
    let writer = BundleWriter::open(&root)?;
    let now = fixed_now()?;

    let first = writer.init_bundle(
        &InitBundleRequest {
            title: Some("OKF Engineering Vault".into()),
            description: Some("Team runbooks and metrics.".into()),
            license: Some("MIT".into()),
            write_config: true,
            overwrite_config: false,
            config: VaultConfig {
                default_actor: Some("human:melted".into()),
                ..VaultConfig::default()
            },
        },
        now,
    )?;
    assert!(first.created_index);
    assert!(first.created_log);
    assert!(first.wrote_config);

    // Replace `index.md` with custom formatting, comments, CRLF, and `x-*` extension keys
    // to prove `init_bundle` never clobbers an existing root `index.md`.
    let custom_index = "---\r\nokf_version: \"0.3\"   # pinned\r\ntitle:   Custom Spacing\r\nx-org-team: [platform,  security]\r\n---\r\n\r\n# Custom Body\r\n";
    fs::write(root.join("index.md"), custom_index)?;
    let initial_log = fs::read_to_string(root.join("log.md"))?;
    let initial_cfg = fs::read_to_string(root.join(CONFIG_FILE_NAME))?;

    let second = writer.init_bundle(
        &InitBundleRequest {
            title: Some("Attempted Clobber".into()),
            write_config: true,
            overwrite_config: false,
            ..InitBundleRequest::default()
        },
        now,
    )?;
    assert!(!second.created_index);
    assert!(!second.created_log);
    assert!(!second.wrote_config);

    assert_eq!(fs::read_to_string(root.join("index.md"))?, custom_index);
    assert_eq!(fs::read_to_string(root.join("log.md"))?, initial_log);
    assert_eq!(
        fs::read_to_string(root.join(CONFIG_FILE_NAME))?,
        initial_cfg
    );
    Ok(())
}

#[test]
fn create_concept_handles_windows_paths_case_collisions_ttls_computation_index_and_log()
-> TestResult {
    let (_tmp, root) = utf8_tempdir()?;

    // Seed a custom root `index.md` with extension frontmatter to verify root index updates
    // preserve frontmatter byte-for-byte.
    let custom_fm = "---\nokf_version: \"0.3\"  # keep exact bytes\ntitle: \"Core Vault\"\nx-vault-id: 42\n---\n";
    fs::write(root.join("index.md"), format!("{custom_fm}\n# Old\n"))?;

    let mut type_ttls = BTreeMap::new();
    type_ttls.insert("Runbook".to_owned(), "90d".to_owned());
    let cfg = VaultConfig {
        default_actor: Some("human:ops".into()),
        default_ttl: Some("365d".into()),
        type_ttls,
        ignore_globs: vec!["daily/**".into()],
        auto_update_index: true,
        auto_update_log: true,
    };
    fs::write(root.join(CONFIG_FILE_NAME), cfg.to_toml_string()?)?;

    let writer = BundleWriter::open(&root)?;
    let now = fixed_now()?; // 2026-12-09T07:48:00+09:00 == 2026-12-08T22:48:00Z

    // 1. Windows backslash input without `.md` extension -> `Notes/Auth.md`
    let win_target = normalize_os_rel_input("Notes\\Auth")?;
    assert_eq!(win_target.as_str(), "Notes/Auth");

    let mut req1 = CreateConceptRequest::new(win_target, "runbook"); // lowercase tests case-insensitive `type_ttls`
    req1.title = Some("JWT Key Rotation".into());
    req1.description = Some("Rotate transit keys safely.".into());
    req1.tags = vec!["security".into(), "auth".into()];

    let created1 = writer.create_concept(&req1, now)?;
    assert_eq!(created1.path.as_str(), "Notes/Auth.md");
    assert_eq!(created1.concept_id.as_str(), "Notes/Auth");
    assert_eq!(created1.generated_by, "human:ops");
    // 2026-12-08T22:48:00Z + 90d = 2027-03-08T22:48:00Z
    assert_eq!(
        created1.stale_after,
        Some(OkfTimestamp::parse("2027-03-08T22:48:00Z")?)
    );
    assert_eq!(
        created1.updated_index.as_ref().map(BundleRelPath::as_str),
        Some("Notes/index.md")
    );
    assert_eq!(
        created1.updated_log.as_ref().map(BundleRelPath::as_str),
        Some("log.md")
    );

    // Subdirectory `Notes/index.md` has NO frontmatter and lists `Auth.md`.
    let subdir_index = fs::read_to_string(root.join("Notes/index.md"))?;
    assert!(split_frontmatter(&subdir_index).frontmatter.is_none());
    assert!(subdir_index.contains("* [JWT Key Rotation](Auth.md) - Rotate transit keys safely."));

    // 2. Exact duplicate fails with `AlreadyExists` when `overwrite == false`.
    assert!(matches!(
        writer.create_concept(&req1, now),
        Err(StoreError::AlreadyExists { path }) if path.as_str() == "Notes/Auth.md"
    ));

    // 3. Cross-OS case collision (`Notes/Auth.md` vs `notes/auth.md`) fails even if `overwrite == true`!
    let colliding_target = normalize_concept_rel_input("notes\\auth")?;
    let mut collision_req = CreateConceptRequest::new(colliding_target, "Runbook");
    collision_req.overwrite = true;
    assert!(matches!(
        writer.create_concept(&collision_req, now),
        Err(StoreError::CaseCollision { existing, requested })
            if existing.as_str() == "Notes/Auth.md" && requested.as_str() == "notes/auth.md"
    ));

    // 4. `Attested Computation` at bundle root updates root `index.md` while preserving custom frontmatter byte-for-byte!
    let missing_runtime_req = CreateConceptRequest::new(
        normalize_os_rel_input("revenue_calc")?,
        "Attested Computation",
    );
    assert!(writer.create_concept(&missing_runtime_req, now).is_err());
    assert!(!root.join("revenue_calc.md").exists());

    let mut comp_req = CreateConceptRequest::new(
        normalize_os_rel_input("revenue_calc")?,
        "Attested Computation",
    );
    comp_req.title = Some("Recognized Revenue".into());
    comp_req.runtime = Some("bigquery".into());
    comp_req.computation_language = Some("sql".into());
    comp_req.ttl = Some(TtlDuration::parse("14d")?);
    comp_req.actor = Some("antigravity/1.0".into());
    comp_req.status = Some(LifecycleStatus::Draft);

    let created_comp = writer.create_concept(&comp_req, now)?;
    assert_eq!(created_comp.path.as_str(), "revenue_calc.md");
    assert_eq!(created_comp.generated_by, "antigravity/1.0");
    assert_eq!(
        created_comp.stale_after,
        Some(OkfTimestamp::parse("2026-12-22T22:48:00Z")?)
    );

    let root_index_after = fs::read_to_string(root.join("index.md"))?;
    assert!(
        root_index_after.starts_with(custom_fm),
        "root frontmatter was altered: {root_index_after:?}"
    );
    assert!(root_index_after.contains("* [Recognized Revenue](revenue_calc.md)"));

    // Verify root `log.md` recorded both creations newest-first under the UTC date of `now` (`2026-12-08`).
    let log_after = fs::read_to_string(root.join("log.md"))?;
    assert!(log_after.contains("## 2026-12-08"));
    let pos_comp = log_after
        .find("[Recognized Revenue](revenue_calc.md)")
        .ok_or("missing revenue_calc entry in log.md")?;
    let pos_auth = log_after
        .find("[JWT Key Rotation](Notes/Auth.md)")
        .ok_or("missing Notes/Auth entry in log.md")?;
    assert!(
        pos_comp < pos_auth,
        "newest entry should appear first in log.md"
    );

    // Verify loaded bundle parses all generated files cleanly with zero parse issues!
    let loaded = writer.reader().load_bundle()?;
    for (path, parsed) in loaded.snapshot.files() {
        assert!(
            parsed.issues.is_empty(),
            "unexpected parse issues in {path}: {:?}",
            parsed.issues
        );
    }
    // Attested Computation scaffold has `runtime` and inline `# Computation` block, so only `attester` is missing.
    assert_eq!(
        loaded.snapshot.attestability(&created_comp.path),
        Attestability::NotAttestable {
            gaps: vec![AttestabilityGap::MissingAttester]
        }
    );
    let parsed_comp = loaded
        .snapshot
        .file(&created_comp.path)
        .ok_or("missing created computation in snapshot")?;
    assert!(matches!(
        &parsed_comp.entry,
        BundleEntry::Concept(doc) if doc.frontmatter.status == LifecycleStatus::Draft
    ));
    Ok(())
}

#[test]
fn apply_replacements_rewrites_losslessly_and_aborts_cleanly_on_invalid_plan() -> TestResult {
    let (_tmp, root) = utf8_tempdir()?;
    let writer = BundleWriter::open(&root)?;

    let target_rel = BundleRelPath::new("notes/Target Note.md")?;
    let source_rel = BundleRelPath::new("guides/howto.md")?;

    let raw_target = "---\ntype: Concept\ntitle: Target\n---\n# Target\n";
    let raw_source = "---\ntype:   Guide   # preserve unusual spacing!\ntitle: \"[[not a body link]]\"\n---\nRead [[Target Note#Target|the target]] and `[[Target Note]]`.\n";

    writer.write_atomic(&target_rel, raw_target)?;
    writer.write_atomic(&source_rel, raw_source)?;

    let loaded = writer.reader().load_bundle()?;
    let source_parsed = loaded
        .snapshot
        .file(&source_rel)
        .ok_or("missing source file")?;
    let wikilinks = &source_parsed
        .markdown
        .as_ref()
        .ok_or("missing markdown analysis")?
        .wikilinks;
    assert_eq!(wikilinks.len(), 1);

    let replacement = loaded
        .snapshot
        .wikilink_replacement(&source_rel, &wikilinks[0])
        .ok_or("expected wikilink replacement")?;
    assert_eq!(
        replacement,
        "[the target](../notes/Target%20Note.md#Target)"
    );

    // First test all-or-nothing validation: an invalid edit in a second file aborts before writing `source_rel`.
    let mut bad_plan = BTreeMap::new();
    bad_plan.insert(
        source_rel.clone(),
        vec![(wikilinks[0].byte_range.clone(), replacement.clone())],
    );
    bad_plan.insert(
        target_rel.clone(),
        vec![(0..9999, "out of bounds".to_owned())],
    );
    assert!(
        writer
            .apply_replacements(&loaded.raw_markdown, &bad_plan)
            .is_err()
    );
    assert_eq!(writer.reader().read_text(&source_rel)?, raw_source);

    // Now apply the valid plan and verify frontmatter is preserved byte-for-byte.
    let mut good_plan = BTreeMap::new();
    good_plan.insert(
        source_rel.clone(),
        vec![(wikilinks[0].byte_range.clone(), replacement)],
    );
    let modified = writer.apply_replacements(&loaded.raw_markdown, &good_plan)?;
    assert_eq!(modified, vec![source_rel.clone()]);

    let updated_source = writer.reader().read_text(&source_rel)?;
    assert_eq!(
        split_frontmatter(&updated_source).raw_block,
        split_frontmatter(raw_source).raw_block
    );
    assert!(
        updated_source.ends_with(
            "Read [the target](../notes/Target%20Note.md#Target) and `[[Target Note]]`.\n"
        )
    );
    Ok(())
}

#[test]
fn apply_replacements_aborts_on_external_edit_without_touching_any_file() -> TestResult {
    let (_tmp, root) = utf8_tempdir()?;
    let writer = BundleWriter::open(&root)?;
    let a = BundleRelPath::new("a.md")?;
    let b = BundleRelPath::new("b.md")?;
    writer.write_atomic(&a, "---\ntype: Note\n---\nsee [[b]]\n")?;
    writer.write_atomic(&b, "---\ntype: Note\n---\nsee [[a]]\n")?;
    let loaded = writer.reader().load_bundle()?;

    let link = "---\ntype: Note\n---\nsee ".len();
    let mut plan = BTreeMap::new();
    plan.insert(a.clone(), vec![(link..link + 5, "[b](b.md)".to_owned())]);
    plan.insert(b.clone(), vec![(link..link + 5, "[a](a.md)".to_owned())]);

    // Obsidian Sync rewrites `b.md` after the snapshot was taken.
    let synced_b = "---\ntype: Note\n---\nsynced text, then [[a]]\n";
    std::fs::write(root.join("b.md"), synced_b)?;

    match writer.apply_replacements(&loaded.raw_markdown, &plan) {
        Err(StoreError::ConcurrentModification { path }) => assert_eq!(path, b),
        other => return Err(format!("expected ConcurrentModification, got {other:?}").into()),
    }
    assert_eq!(writer.reader().read_text(&a)?, loaded.raw_markdown[&a]);
    assert_eq!(writer.reader().read_text(&b)?, synced_b);

    // A path with no snapshot bytes is never edited blind.
    let mut unsnapshotted = BTreeMap::new();
    unsnapshotted.insert(a.clone(), loaded.raw_markdown[&a].clone());
    let only_b: BTreeMap<_, _> = plan.into_iter().filter(|(path, _)| *path == b).collect();
    assert!(matches!(
        writer.apply_replacements(&unsnapshotted, &only_b),
        Err(StoreError::ConcurrentModification { .. })
    ));
    Ok(())
}

#[test]
fn create_concept_rejects_directory_segments_that_differ_only_by_case() -> TestResult {
    let (_tmp, root) = utf8_tempdir()?;
    let writer = BundleWriter::open(&root)?;
    writer.write_atomic(&BundleRelPath::new("Notes/a.md")?, "---\ntype: Note\n---\n")?;
    let now = fixed_now()?;

    let req = CreateConceptRequest::new(BundleRelPath::new("notes/b.md")?, "Note");
    assert!(matches!(
        writer.create_concept(&req, now),
        Err(StoreError::CaseCollision { existing, requested })
            if existing.as_str() == "Notes/a.md" && requested.as_str() == "notes/b.md"
    ));
    assert!(!root.join("notes/b.md").exists());

    let same_dir = CreateConceptRequest::new(BundleRelPath::new("Notes/b.md")?, "Note");
    assert!(writer.create_concept(&same_dir, now).is_ok());
    Ok(())
}

#[test]
fn scan_frontmatter_headers_stops_at_closing_delimiter_and_honors_folder_prefix() -> TestResult {
    let (_tmp, root) = utf8_tempdir()?;
    fs::create_dir_all(root.join("projects/misc"))?;
    fs::create_dir_all(root.join("projects/miscellany"))?;
    fs::create_dir_all(root.join("other"))?;
    // Invalid UTF-8 after the closing `---`: reading the body would fail.
    let mut crlf_concept = b"\xEF\xBB\xBF---\r\ntype: Note\r\ntitle: Inside\r\n---\r\n".to_vec();
    crlf_concept.extend_from_slice(b"body \xFF\xFE not utf-8\r\n");
    fs::write(root.join("projects/misc/inside.md"), &crlf_concept)?;
    fs::write(
        root.join("projects/misc/plain.md"),
        b"# No frontmatter\n\xFF\n",
    )?;
    fs::write(
        root.join("projects/miscellany/sibling.md"),
        "---\ntype: Note\n---\n",
    )?;
    fs::write(root.join("projects/top.md"), "---\ntype: Note\n---\n")?;
    fs::write(root.join("other/far.md"), "---\ntype: Note\n---\n")?;
    #[cfg(unix)]
    {
        let (_outside_tmp, outside) = utf8_tempdir()?;
        std::os::unix::fs::symlink(
            outside.as_std_path(),
            root.join("other/escape").as_std_path(),
        )?;
    }
    let reader = BundleReader::open(&root)?;

    let scoped = reader.scan_frontmatter_headers(Some(&BundleRelPath::new("projects/misc")?))?;
    let paths: Vec<&str> = scoped.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths, ["projects/misc/inside.md", "projects/misc/plain.md"]);
    let doc = scoped[0].concept().ok_or("inside.md should be a concept")?;
    assert_eq!(doc.frontmatter.title.as_deref(), Some("Inside"));
    assert!(scoped[0].issues.is_empty(), "{:?}", scoped[0].issues);
    assert!(scoped[0].markdown.is_none());
    assert!(scoped[1].concept().is_none());

    #[cfg(unix)]
    assert!(matches!(
        reader.scan_frontmatter_headers(None),
        Err(StoreError::SymlinkEscapesBundle { .. })
    ));
    Ok(())
}
