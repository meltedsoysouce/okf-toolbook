//! Architecture guard: the internal crate DAG and the static boundary configs
//! must match `architecture.md` §3 and §7. Any new internal edge fails this test.

use std::collections::BTreeMap;
use std::error::Error;
use std::path::PathBuf;
use std::process::Command;

type TestResult = Result<(), Box<dyn Error>>;

const INTERNAL: [&str; 5] = ["okf-core", "okf-lint", "okf-store", "okf-search", "okf-cli"];

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read_toml(rel: &str) -> Result<toml::Table, Box<dyn Error>> {
    let text = std::fs::read_to_string(workspace_root().join(rel))?;
    Ok(text.parse::<toml::Table>()?)
}

fn paths(table: &toml::Table, key: &str) -> Vec<String> {
    table
        .get(key)
        .and_then(toml::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.get("path").and_then(toml::Value::as_str))
        .map(str::to_owned)
        .collect()
}

#[test]
fn internal_crate_dag_matches_architecture() -> TestResult {
    let output = Command::new(env!("CARGO"))
        .args(["metadata", "--no-deps", "--format-version", "1"])
        .current_dir(workspace_root())
        .output()?;
    assert!(
        output.status.success(),
        "cargo metadata failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let metadata: serde_json::Value = serde_json::from_slice(&output.stdout)?;

    let mut actual: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for package in metadata["packages"].as_array().ok_or("no packages")? {
        let name = package["name"].as_str().ok_or("package without name")?;
        let mut deps: Vec<String> = package["dependencies"]
            .as_array()
            .ok_or("no dependencies array")?
            .iter()
            .filter(|dep| dep["kind"].is_null()) // normal deps only
            .filter_map(|dep| dep["name"].as_str())
            .filter(|dep| INTERNAL.contains(dep))
            .map(str::to_owned)
            .collect();
        deps.sort();
        deps.dedup();
        actual.insert(name.to_owned(), deps);
    }

    let expected: BTreeMap<String, Vec<String>> = [
        ("okf-core", vec![]),
        ("okf-lint", vec!["okf-core"]),
        ("okf-store", vec!["okf-core"]),
        ("okf-search", vec!["okf-core", "okf-store"]),
        (
            "okf-cli",
            vec!["okf-core", "okf-lint", "okf-search", "okf-store"],
        ),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v.into_iter().map(str::to_owned).collect()))
    .collect();

    assert_eq!(actual, expected);
    Ok(())
}

#[test]
fn pure_crates_ban_os_paths_io_env_and_clock() -> TestResult {
    for rel in ["crates/okf-core/clippy.toml", "crates/okf-lint/clippy.toml"] {
        let cfg = read_toml(rel)?;
        assert_eq!(
            cfg.get("allow-unwrap-in-tests")
                .and_then(toml::Value::as_bool),
            Some(true),
            "{rel}: allow-unwrap-in-tests"
        );
        let types = paths(&cfg, "disallowed-types");
        for banned in ["std::path::Path", "std::path::PathBuf", "std::fs::File"] {
            assert!(
                types.iter().any(|t| t == banned),
                "{rel} must disallow type {banned}"
            );
        }
        let methods = paths(&cfg, "disallowed-methods");
        for banned in [
            "std::time::SystemTime::now",
            "time::OffsetDateTime::now_utc",
            "std::env::current_dir",
            "std::env::var",
            "std::fs::read_to_string",
            "std::fs::write",
            "std::fs::read",
        ] {
            assert!(
                methods.iter().any(|m| m == banned),
                "{rel} must disallow method {banned}"
            );
        }
    }
    Ok(())
}

#[test]
fn search_crate_is_read_only() -> TestResult {
    let methods = paths(
        &read_toml("crates/okf-search/clippy.toml")?,
        "disallowed-methods",
    );
    for banned in [
        "std::fs::write",
        "std::fs::remove_file",
        "std::fs::create_dir_all",
    ] {
        assert!(
            methods.iter().any(|m| m == banned),
            "okf-search must disallow {banned}"
        );
    }
    Ok(())
}

#[test]
fn deny_toml_bans_yaml11_and_openssl() -> TestResult {
    let deny = read_toml("deny.toml")?;
    let bans = deny
        .get("bans")
        .and_then(toml::Value::as_table)
        .ok_or("no [bans]")?;
    assert_eq!(
        bans.get("wildcards").and_then(toml::Value::as_str),
        Some("deny")
    );
    let banned: Vec<&str> = bans
        .get("deny")
        .and_then(toml::Value::as_array)
        .ok_or("no bans.deny")?
        .iter()
        .filter_map(|entry| entry.get("crate").and_then(toml::Value::as_str))
        .collect();
    for name in ["serde_yaml", "openssl-sys"] {
        assert!(banned.contains(&name), "deny.toml must ban {name}");
    }
    Ok(())
}
