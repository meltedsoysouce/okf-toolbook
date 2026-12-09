//! End-to-end tests driving the compiled `okf` binary in a temporary bundle.

use std::error::Error;
use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use tempfile::TempDir;

type TestResult = Result<(), Box<dyn Error>>;

const NOW: &str = "2026-12-09T09:00:00Z";

struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

/// Run `okf --now NOW <args>` with `dir` as the working directory.
fn okf(dir: &Path, args: &[&str]) -> Result<Run, Box<dyn Error>> {
    let Output {
        status,
        stdout,
        stderr,
    } = Command::new(env!("CARGO_BIN_EXE_okf"))
        .arg("--now")
        .arg(NOW)
        .args(args)
        .current_dir(dir)
        .output()?;
    Ok(Run {
        code: status.code().ok_or("killed by signal")?,
        stdout: String::from_utf8(stdout)?,
        stderr: String::from_utf8(stderr)?,
    })
}

/// Like [`okf`], but fails the test unless the exit code is `expected`.
fn okf_expect(dir: &Path, args: &[&str], expected: i32) -> Result<Run, Box<dyn Error>> {
    let run = okf(dir, args)?;
    assert_eq!(
        run.code, expected,
        "okf {args:?} exited {}, expected {expected}\nstdout:\n{}\nstderr:\n{}",
        run.code, run.stdout, run.stderr
    );
    Ok(run)
}

fn json(run: &Run) -> Result<serde_json::Value, Box<dyn Error>> {
    Ok(serde_json::from_str(&run.stdout)?)
}

/// An initialized bundle with `guides/setup.md` created through `okf new`.
fn bundle_with_setup() -> Result<TempDir, Box<dyn Error>> {
    let tmp = TempDir::new()?;
    okf_expect(tmp.path(), &["init", "--title", "Demo"], 0)?;
    okf_expect(
        tmp.path(),
        &[
            "new",
            "guides/setup",
            "--type",
            "Runbook",
            "--title",
            "Setup",
            "--ttl",
            "30d",
            "--tag",
            "ops",
            "--update-index",
            "--update-log",
        ],
        0,
    )?;
    Ok(tmp)
}

fn append(path: &Path, text: &str) -> TestResult {
    let mut content = fs::read_to_string(path)?;
    content.push_str(text);
    fs::write(path, content)?;
    Ok(())
}

/// Add a stale concept and a deprecated concept superseded by `guides/setup.md`.
fn add_lifecycle_fixtures(root: &Path) -> TestResult {
    append(
        &root.join("guides/setup.md"),
        "\n# Install\nRun the installer.\n\n# Verify\nCheck the rollout.\n",
    )?;
    fs::create_dir_all(root.join("notes"))?;
    fs::write(
        root.join("notes/old.md"),
        "---\ntype: Runbook\ntitle: Old Cluster\nstale_after: \"2026-01-01T00:00:00Z\"\n---\n\n# Overview\nKubernetes cluster bootstrap steps.\n",
    )?;
    fs::write(
        root.join("notes/legacy.md"),
        "---\ntype: Runbook\ntitle: Legacy Setup\nstatus: deprecated\nsuperseded_by: ../guides/setup.md\n---\n\n# Overview\nLegacy install procedure.\n",
    )?;
    Ok(())
}

#[test]
fn init_creates_reserved_files_and_is_idempotent() -> TestResult {
    let tmp = TempDir::new()?;
    let root = tmp.path();
    okf_expect(
        root,
        &["init", "--title", "Demo", "--default-ttl", "90d"],
        0,
    )?;

    let index = fs::read_to_string(root.join("index.md"))?;
    assert!(index.contains("okf_version: \"0.3\""), "{index}");
    assert!(root.join("log.md").is_file());
    let config: toml::Table = fs::read_to_string(root.join(".okf.toml"))?.parse()?;
    assert_eq!(
        config.get("default_ttl").and_then(toml::Value::as_str),
        Some("90d")
    );

    let log = fs::read_to_string(root.join("log.md"))?;
    let rerun = okf_expect(root, &["init", "--title", "Other"], 0)?;
    assert!(rerun.stdout.contains("kept"), "{}", rerun.stdout);
    assert_eq!(fs::read_to_string(root.join("index.md"))?, index);
    assert_eq!(fs::read_to_string(root.join("log.md"))?, log);

    let json_rerun = json(&okf_expect(root, &["--json", "init"], 0)?)?;
    assert_eq!(json_rerun["created_index"], false);
    assert_eq!(json_rerun["wrote_config"], false);
    Ok(())
}

#[test]
fn init_respects_explicit_dir_and_no_config() -> TestResult {
    let tmp = TempDir::new()?;
    okf_expect(tmp.path(), &["init", "vault", "--no-config"], 0)?;
    assert!(tmp.path().join("vault/index.md").is_file());
    assert!(!tmp.path().join("vault/.okf.toml").exists());
    Ok(())
}

#[test]
fn new_concept_passes_strict_lint() -> TestResult {
    let tmp = bundle_with_setup()?;
    let root = tmp.path();
    let concept = fs::read_to_string(root.join("guides/setup.md"))?;
    assert!(concept.contains("type: Runbook"), "{concept}");
    assert!(
        concept.contains("stale_after: \"2027-01-08T09:00:00Z\""),
        "{concept}"
    );
    assert!(fs::read_to_string(root.join("guides/index.md"))?.contains("setup.md"));
    assert!(fs::read_to_string(root.join("log.md"))?.contains("guides/setup.md"));

    let lint = okf_expect(root, &["lint", "--strict"], 0)?;
    assert!(lint.stdout.contains("lint passed"), "{}", lint.stdout);

    let dup = okf_expect(root, &["new", "guides/setup", "--type", "Runbook"], 2)?;
    assert!(dup.stderr.contains("okf: error:"), "{}", dup.stderr);
    Ok(())
}

#[test]
fn new_rejects_ttl_with_stale_after() -> TestResult {
    let tmp = bundle_with_setup()?;
    okf_expect(
        tmp.path(),
        &[
            "new",
            "x",
            "--type",
            "Runbook",
            "--ttl",
            "1d",
            "--stale-after",
            "2027-01-01T00:00:00Z",
        ],
        2,
    )?;
    Ok(())
}

#[test]
fn lint_fix_rewrites_wikilinks() -> TestResult {
    let tmp = bundle_with_setup()?;
    let root = tmp.path();
    okf_expect(
        root,
        &["new", "guides/other", "--type", "Runbook", "--ttl", "30d"],
        0,
    )?;
    let other = root.join("guides/other.md");
    append(&other, "See [[setup]] for details.\n")?;

    let failing = okf_expect(root, &["lint", "--strict"], 1)?;
    assert!(failing.stdout.contains("OBS201"), "{}", failing.stdout);

    let fixed = okf_expect(root, &["lint", "--fix"], 0)?;
    assert!(fixed.stdout.contains("fixed 1 file"), "{}", fixed.stdout);
    assert!(fixed.stdout.contains("guides/other.md"), "{}", fixed.stdout);
    let rewritten = fs::read_to_string(&other)?;
    assert!(rewritten.contains("[setup](setup.md)"), "{rewritten}");
    assert!(!rewritten.contains("[[setup]]"), "{rewritten}");

    okf_expect(root, &["lint", "--strict"], 0)?;
    Ok(())
}

#[test]
fn lint_fix_json_reports_fixed_files() -> TestResult {
    let tmp = bundle_with_setup()?;
    let root = tmp.path();
    okf_expect(root, &["new", "guides/other", "--type", "Runbook"], 0)?;
    append(&root.join("guides/other.md"), "See [[setup]].\n")?;

    let report = json(&okf_expect(
        root,
        &["--json", "lint", "--fix", "--strict"],
        0,
    )?)?;
    assert_eq!(report["passed"], true);
    assert_eq!(
        report["fixed_files"],
        serde_json::json!(["guides/other.md"])
    );
    assert_eq!(report["summary"]["warning_count"], 0);
    Ok(())
}

#[test]
fn grep_gates_stale_and_deprecated_matches() -> TestResult {
    let tmp = bundle_with_setup()?;
    let root = tmp.path();
    add_lifecycle_fixtures(root)?;

    let fresh = okf_expect(root, &["grep", "rollout"], 0)?;
    assert!(fresh.stdout.contains("guides/setup.md"), "{}", fresh.stdout);
    assert!(
        fresh.stdout.contains("Check the rollout."),
        "{}",
        fresh.stdout
    );

    let stale_only = okf_expect(root, &["grep", "-i", "kubernetes"], 1)?;
    assert!(
        stale_only.stdout.contains("skipped: 1 stale"),
        "{}",
        stale_only.stdout
    );
    assert!(
        stale_only.stdout.contains("--stale=warn"),
        "{}",
        stale_only.stdout
    );

    let warned = okf_expect(root, &["grep", "-i", "kubernetes", "--stale=warn"], 0)?;
    assert!(
        warned
            .stdout
            .contains("notes/old.md [type=\"Runbook\" | trust=unverified | STALE since"),
        "{}",
        warned.stdout
    );

    let redirect = okf_expect(root, &["grep", "-i", "install"], 0)?;
    assert!(
        redirect
            .stdout
            .contains("redirect: notes/legacy.md -> guides/setup.md"),
        "{}",
        redirect.stdout
    );

    okf_expect(
        root,
        &["grep", "-i", "legacy install", "--include-deprecated"],
        0,
    )?;
    okf_expect(root, &["grep", "no-such-text-anywhere"], 1)?;
    okf_expect(root, &["grep", "("], 2)?;
    Ok(())
}

#[test]
fn ls_lists_visible_concepts_with_skipped_footer() -> TestResult {
    let tmp = bundle_with_setup()?;
    let root = tmp.path();
    add_lifecycle_fixtures(root)?;

    let listing = okf_expect(root, &["ls"], 0)?;
    assert!(
        listing.stdout.contains(
            "guides/setup [type=\"Runbook\" | trust=unverified | fresh_until=2027-01-08T09:00:00Z] - Setup"
        ),
        "{}",
        listing.stdout
    );
    assert!(!listing.stdout.contains("notes/old"), "{}", listing.stdout);
    assert!(
        listing.stdout.contains("skipped: 1 stale, 1 deprecated"),
        "{}",
        listing.stdout
    );

    let warned = okf_expect(root, &["ls", "notes", "--stale", "warn"], 0)?;
    assert!(warned.stdout.contains("notes/old"), "{}", warned.stdout);
    assert!(!warned.stdout.contains("guides/setup"), "{}", warned.stdout);
    Ok(())
}

#[test]
fn read_extracts_sections_follows_redirects_and_gates_freshness() -> TestResult {
    let tmp = bundle_with_setup()?;
    let root = tmp.path();
    add_lifecycle_fixtures(root)?;

    let section = okf_expect(root, &["read", "guides/setup", "--section", "Install"], 0)?;
    assert!(
        section.stdout.starts_with("# Install\nRun the installer."),
        "{}",
        section.stdout
    );
    assert!(!section.stdout.contains("rollout"), "{}", section.stdout);

    let redirected = okf_expect(root, &["read", "notes/legacy"], 0)?;
    assert!(
        redirected.stdout.starts_with(
            "[OKF WARNING] redirected: notes/legacy.md (deprecated) -> guides/setup.md"
        ),
        "{}",
        redirected.stdout
    );
    assert!(
        redirected.stdout.contains("Check the rollout."),
        "{}",
        redirected.stdout
    );

    let pinned = okf_expect(root, &["read", "notes/legacy", "--no-follow-superseded"], 0)?;
    assert!(
        pinned.stdout.contains("Legacy install procedure."),
        "{}",
        pinned.stdout
    );

    let blocked = okf_expect(root, &["read", "notes/old", "--require-fresh"], 3)?;
    assert!(
        blocked.stderr.contains("blocked by --require-fresh"),
        "{}",
        blocked.stderr
    );
    okf_expect(root, &["read", "notes/old"], 0)?;
    okf_expect(root, &["read", "notes/missing"], 2)?;
    Ok(())
}

#[test]
fn json_output_parses_for_every_read_command() -> TestResult {
    let tmp = bundle_with_setup()?;
    let root = tmp.path();
    add_lifecycle_fixtures(root)?;

    let lint = json(&okf_expect(root, &["--json", "lint"], 0)?)?;
    assert_eq!(lint["passed"], true);
    assert!(lint["diagnostics"].is_array());

    let ls = json(&okf_expect(root, &["--json", "ls"], 0)?)?;
    assert_eq!(ls["items"][0]["id"], "guides/setup");
    assert_eq!(ls["skipped"]["stale"], 1);

    let grep = json(&okf_expect(
        root,
        &["--json", "grep", "-i", "kubernetes"],
        1,
    )?)?;
    assert_eq!(grep["matches"], serde_json::json!([]));
    assert_eq!(grep["skipped"][0]["path"], "notes/old.md");
    assert_eq!(grep["skipped"][0]["reason"], "stale");

    let read = json(&okf_expect(root, &["--json", "read", "notes/legacy"], 0)?)?;
    assert_eq!(read["path"], "guides/setup.md");
    assert_eq!(
        read["redirected_from"],
        serde_json::json!(["notes/legacy.md"])
    );

    let blocked = json(&okf_expect(
        root,
        &["--json", "read", "notes/old", "--require-fresh"],
        3,
    )?)?;
    assert_eq!(blocked["error"]["kind"], "freshness_gate_blocked");
    Ok(())
}

#[test]
fn explicit_bundle_flag_works_from_outside_the_bundle() -> TestResult {
    let tmp = bundle_with_setup()?;
    let outside = TempDir::new()?;
    let bundle = tmp.path().to_str().ok_or("non-UTF-8 temp path")?;
    let listing = okf_expect(outside.path(), &["-b", bundle, "ls"], 0)?;
    assert!(
        listing.stdout.contains("guides/setup"),
        "{}",
        listing.stdout
    );

    let missing = okf_expect(outside.path(), &["ls"], 2)?;
    assert!(
        missing.stderr.contains("no OKF bundle"),
        "{}",
        missing.stderr
    );
    Ok(())
}

#[test]
fn usage_errors_exit_two() -> TestResult {
    let tmp = TempDir::new()?;
    okf_expect(tmp.path(), &["frobnicate"], 2)?;
    okf_expect(tmp.path(), &["ls", "--stale", "sometimes"], 2)?;
    let bad_now = Command::new(env!("CARGO_BIN_EXE_okf"))
        .args(["--now", "yesterday", "init"])
        .current_dir(tmp.path())
        .output()?;
    assert_eq!(bad_now.status.code(), Some(2));
    assert!(!tmp.path().join("index.md").exists());
    okf_expect(tmp.path(), &["--help"], 0)?;
    Ok(())
}
