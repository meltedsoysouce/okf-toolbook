//! Generating `index.md` files (SPEC §8, §8.1).

use std::fmt::Write as _;

use super::yaml_out::yaml_string;
use crate::error::CoreError;
use crate::markdown::escape_link_text;
use crate::model::RootIndexMeta;
use crate::parse::split_frontmatter;

/// One `* [Title](target) - description` line of an index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexEntry {
    /// The `# Section` heading the entry belongs to.
    pub section: String,
    /// Link text.
    pub title: String,
    /// Relative link target, already percent-encoded (see [`relative_link`](crate::path::relative_link)).
    pub target: String,
    /// The linked concept's `description`.
    pub description: Option<String>,
}

/// Render an `index.md`, or regenerate the body of an existing one.
///
/// For an existing bundle-root `index.md`, the raw frontmatter block is kept byte-for-byte
/// (SPEC §8.1) and `root_meta` is ignored. A subdirectory index never gets frontmatter
/// (SPEC §8); frontmatter in an existing one is dropped. Sections appear in the order of
/// their first entry.
///
/// # Errors
/// Returns [`CoreError::InvalidIndex`] when `root_meta` is given for a subdirectory index.
pub fn render_or_update_index(
    existing: Option<&str>,
    is_root: bool,
    root_meta: Option<&RootIndexMeta>,
    items: &[IndexEntry],
) -> Result<String, CoreError> {
    if !is_root && root_meta.is_some() {
        return Err(CoreError::InvalidIndex(
            "bundle metadata belongs only in the bundle-root index.md (SPEC §8)".into(),
        ));
    }

    let mut out = String::new();
    let preserved = existing
        .filter(|_| is_root)
        .and_then(|text| split_frontmatter(text).raw_block);
    if let Some(block) = preserved {
        out.push_str(block);
        if !block.ends_with('\n') {
            out.push('\n');
        }
    } else if let Some(meta) = root_meta.filter(|_| is_root) {
        out.push_str("---\n");
        for (key, value) in [
            ("okf_version", &meta.okf_version),
            ("title", &meta.title),
            ("description", &meta.description),
            ("license", &meta.license),
        ] {
            if let Some(value) = value {
                let _ = writeln!(out, "{key}: {}", yaml_string(value));
            }
        }
        out.push_str("---\n");
    }

    let mut sections: Vec<(&str, Vec<&IndexEntry>)> = Vec::new();
    for item in items {
        let name = match item.section.trim() {
            "" => "Contents",
            name => name,
        };
        match sections.iter_mut().find(|(section, _)| *section == name) {
            Some((_, entries)) => entries.push(item),
            None => sections.push((name, vec![item])),
        }
    }
    for (name, entries) in sections {
        if !out.is_empty() {
            out.push('\n');
        }
        let _ = writeln!(out, "# {}\n", single_line(name));
        for entry in entries {
            let _ = write!(
                out,
                "* [{}]({})",
                escape_link_text(&single_line(&entry.title)),
                entry.target
            );
            if let Some(description) = entry
                .description
                .as_deref()
                .map(single_line)
                .filter(|d| !d.is_empty())
            {
                let _ = write!(out, " - {description}");
            }
            out.push('\n');
        }
    }
    Ok(out)
}

fn single_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(section: &str, title: &str, target: &str, description: Option<&str>) -> IndexEntry {
        IndexEntry {
            section: section.into(),
            title: title.into(),
            target: target.into(),
            description: description.map(Into::into),
        }
    }

    #[test]
    fn preserves_root_frontmatter_byte_for_byte() {
        let block = "---\r\nokf_version: 0.3   # keep me\r\ntitle:   Acme\r\nx-acme-owner: [a,  b]\r\n---\r\n";
        let existing = format!("{block}\r\n# Old\r\n\r\n* [gone](gone.md)\r\n");
        let meta = RootIndexMeta {
            okf_version: Some("9.9".into()),
            ..RootIndexMeta::default()
        };
        let items = [entry(
            "Metrics",
            "Revenue",
            "metrics/revenue.md",
            Some("Recognized\nrevenue."),
        )];
        let out = render_or_update_index(Some(&existing), true, Some(&meta), &items).unwrap();
        assert!(out.starts_with(block), "{out:?}");
        assert_eq!(
            &out[block.len()..],
            "\n# Metrics\n\n* [Revenue](metrics/revenue.md) - Recognized revenue.\n"
        );
    }

    #[test]
    fn renders_new_root_meta_and_groups_sections() {
        let meta = RootIndexMeta {
            okf_version: Some("0.3".into()),
            title: Some("Acme finance".into()),
            ..RootIndexMeta::default()
        };
        let items = [
            entry(
                "Metrics",
                "Income [FY]",
                "metrics/income-statement.md",
                None,
            ),
            entry(
                "Computations",
                "Revenue",
                "computations/revenue.md",
                Some("Rev."),
            ),
            entry("Metrics", "Margin", "metrics/margin.md", Some("")),
        ];
        let out = render_or_update_index(None, true, Some(&meta), &items).unwrap();
        assert_eq!(
            out,
            "---\nokf_version: \"0.3\"\ntitle: Acme finance\n---\n\n# Metrics\n\n* [Income \\[FY\\]](metrics/income-statement.md)\n* [Margin](metrics/margin.md)\n\n# Computations\n\n* [Revenue](computations/revenue.md) - Rev.\n"
        );
    }

    #[test]
    fn subdir_index_never_has_frontmatter() {
        let items = [entry("Computations", "Revenue", "revenue.md", None)];
        let out = render_or_update_index(Some("---\ntype: X\n---\n# Old\n"), false, None, &items)
            .unwrap();
        assert_eq!(out, "# Computations\n\n* [Revenue](revenue.md)\n");
        assert!(
            render_or_update_index(None, false, Some(&RootIndexMeta::default()), &items).is_err()
        );
    }
}
