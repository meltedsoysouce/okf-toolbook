//! Rendering a new concept file (`okf new`).

use std::fmt::Write as _;

use super::yaml_out::{double_quoted, yaml_string};
use crate::error::CoreError;
use crate::model::{ATTESTED_COMPUTATION_TYPE, LifecycleStatus, Now, OkfTimestamp};

/// What to put in a new concept.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NewConceptSpec {
    /// REQUIRED `type`.
    pub type_name: String,
    /// Display name.
    pub title: Option<String>,
    /// One-line summary.
    pub description: Option<String>,
    /// Canonical URI of the asset.
    pub resource: Option<String>,
    /// Tags.
    pub tags: Vec<String>,
    /// Status; omitted from the file when `None`.
    pub status: Option<LifecycleStatus>,
    /// Actor for `generated.by`; `generated.at` is set to `now`.
    pub generated_by: Option<String>,
    /// Absolute `stale_after` (see [`TtlDuration`](super::TtlDuration)).
    pub stale_after: Option<OkfTimestamp>,
    /// REQUIRED when `type_name` is `Attested Computation`.
    pub runtime: Option<String>,
    /// Info string for the scaffolded `# Computation` fence (e.g. `sql`).
    pub computation_language: Option<String>,
}

/// Render a new concept as UTF-8, LF-terminated Markdown with YAML 1.2 frontmatter.
///
/// # Errors
/// Returns [`CoreError::InvalidConceptSpec`] when `type` is empty or multi-line, an
/// optional string is blank, or an `Attested Computation` has no `runtime`.
pub fn render_new_concept(spec: &NewConceptSpec, now: Now) -> Result<String, CoreError> {
    let type_name = spec.type_name.trim();
    if type_name.is_empty() || type_name.contains(['\n', '\r']) {
        return Err(CoreError::InvalidConceptSpec(
            "`type` must be a non-empty single line".into(),
        ));
    }
    let is_computation = type_name == ATTESTED_COMPUTATION_TYPE;
    let runtime = non_blank(spec.runtime.as_deref(), "runtime")?;
    if is_computation && runtime.is_none() {
        return Err(CoreError::InvalidConceptSpec(
            "`type: Attested Computation` requires `runtime` (SPEC §10.2)".into(),
        ));
    }

    let mut out = String::from("---\n");
    push_field(&mut out, "type", Some(type_name));
    push_field(
        &mut out,
        "title",
        non_blank(spec.title.as_deref(), "title")?,
    );
    push_field(
        &mut out,
        "description",
        non_blank(spec.description.as_deref(), "description")?,
    );
    push_field(
        &mut out,
        "resource",
        non_blank(spec.resource.as_deref(), "resource")?,
    );
    let tags: Vec<&str> = spec
        .tags
        .iter()
        .map(|t| t.trim())
        .filter(|t| !t.is_empty())
        .collect();
    if !tags.is_empty() {
        out.push_str("tags:\n");
        for tag in tags {
            let _ = writeln!(out, "  - {}", yaml_string(tag));
        }
    }
    if let Some(status) = &spec.status {
        push_field(&mut out, "status", Some(status.as_str()));
    }
    if let Some(by) = non_blank(spec.generated_by.as_deref(), "generated_by")? {
        let at = now
            .0
            .replace_nanosecond(0)
            .map(OkfTimestamp::DateTime)
            .map_err(|_| CoreError::InvalidConceptSpec("`now` is out of range".into()))?;
        let _ = write!(
            out,
            "generated:\n  by: {}\n  at: {}\n",
            yaml_string(by),
            double_quoted(&at.to_rfc3339())
        );
    }
    if let Some(stale_after) = &spec.stale_after {
        let _ = writeln!(
            out,
            "stale_after: {}",
            double_quoted(&stale_after.to_rfc3339())
        );
    }
    push_field(&mut out, "runtime", runtime);
    out.push_str("---\n\n");

    if is_computation {
        let lang = spec
            .computation_language
            .as_deref()
            .unwrap_or_default()
            .trim();
        let _ = write!(out, "# Computation\n\n```{lang}\n```\n");
    } else {
        out.push_str("# Overview\n");
    }
    Ok(out)
}

fn non_blank<'a>(value: Option<&'a str>, field: &str) -> Result<Option<&'a str>, CoreError> {
    match value.map(str::trim) {
        None => Ok(None),
        Some("") => Err(CoreError::InvalidConceptSpec(format!(
            "`{field}` is blank; omit it instead (SPEC §11.2 treats empty as absent)"
        ))),
        Some(text) => Ok(Some(text)),
    }
}

fn push_field(out: &mut String, key: &str, value: Option<&str>) {
    if let Some(value) = value {
        let _ = writeln!(out, "{key}: {}", yaml_string(value));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::author::TtlDuration;
    use crate::model::TrustTier;
    use crate::parse::parse_file;
    use crate::path::BundleRelPath;

    fn now() -> Now {
        Now::parse_rfc3339("2026-12-09T07:48:00.25Z").unwrap()
    }

    #[test]
    fn renders_parseable_concept() {
        let spec = NewConceptSpec {
            type_name: "Runbook".into(),
            title: Some("Rotate: JWT keys".into()),
            description: Some("Steps #1-3".into()),
            tags: vec!["auth".into(), "2026".into()],
            status: Some(LifecycleStatus::Draft),
            generated_by: Some("human:melted".into()),
            stale_after: Some(
                TtlDuration::parse("30d")
                    .unwrap()
                    .stale_after_from(now())
                    .unwrap(),
            ),
            ..NewConceptSpec::default()
        };
        let text = render_new_concept(&spec, now()).unwrap();
        assert_eq!(
            text,
            "---\ntype: Runbook\ntitle: \"Rotate: JWT keys\"\ndescription: \"Steps #1-3\"\ntags:\n  - auth\n  - \"2026\"\nstatus: draft\ngenerated:\n  by: \"human:melted\"\n  at: \"2026-12-09T07:48:00Z\"\nstale_after: \"2027-01-08T07:48:00Z\"\n---\n\n# Overview\n"
        );
        let parsed = parse_file(&BundleRelPath::new("r.md").unwrap(), &text);
        assert!(parsed.issues.is_empty(), "{:?}", parsed.issues);
        let fm = &parsed.concept().unwrap().frontmatter;
        assert_eq!(fm.title.as_deref(), Some("Rotate: JWT keys"));
        assert_eq!(fm.tags, vec!["auth".to_owned(), "2026".to_owned()]);
        assert_eq!(fm.trust_tier(), TrustTier::Unverified);
        assert!(!fm.freshness(now()).needs_review());
    }

    #[test]
    fn computation_scaffold() {
        let spec = NewConceptSpec {
            type_name: "Attested Computation".into(),
            runtime: Some("bigquery".into()),
            computation_language: Some("sql".into()),
            ..NewConceptSpec::default()
        };
        let text = render_new_concept(&spec, now()).unwrap();
        assert!(text.ends_with("---\n\n# Computation\n\n```sql\n```\n"));
        let parsed = parse_file(&BundleRelPath::new("c.md").unwrap(), &text);
        assert!(parsed.issues.is_empty(), "{:?}", parsed.issues);
        assert!(parsed.markdown.unwrap().inline_computation_block.is_some());
    }

    #[test]
    fn rejects_invalid_specs() {
        let missing_runtime = NewConceptSpec {
            type_name: "Attested Computation".into(),
            ..NewConceptSpec::default()
        };
        assert!(render_new_concept(&missing_runtime, now()).is_err());
        assert!(render_new_concept(&NewConceptSpec::default(), now()).is_err());
        let blank_title = NewConceptSpec {
            type_name: "M".into(),
            title: Some(" ".into()),
            ..NewConceptSpec::default()
        };
        assert!(render_new_concept(&blank_title, now()).is_err());
    }
}
