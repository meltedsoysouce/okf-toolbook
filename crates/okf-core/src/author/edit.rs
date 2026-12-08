//! Deterministic byte-range rewriting for lossless fixes (SPEC §4: do not re-serialize
//! what you did not change).

use std::ops::Range;

use crate::error::CoreError;

/// Replace byte ranges of `raw`. Ranges are given against the original text, may come
/// in any order, and must be in bounds, on UTF-8 boundaries, and non-overlapping.
/// Empty ranges are insertions; insertions at the same offset keep their input order.
///
/// # Errors
/// Returns [`CoreError::InvalidEdit`] when any range violates those rules.
pub fn apply_byte_replacements(
    raw: &str,
    edits: &[(Range<usize>, String)],
) -> Result<String, CoreError> {
    let mut sorted: Vec<&(Range<usize>, String)> = edits.iter().collect();
    sorted.sort_by_key(|(range, _)| (range.start, range.end));

    let mut out = String::with_capacity(raw.len());
    let mut cursor = 0;
    for (range, replacement) in sorted {
        if range.start > range.end || range.end > raw.len() {
            return Err(CoreError::InvalidEdit(format!(
                "range {range:?} is out of bounds for {} bytes",
                raw.len()
            )));
        }
        if !raw.is_char_boundary(range.start) || !raw.is_char_boundary(range.end) {
            return Err(CoreError::InvalidEdit(format!(
                "range {range:?} splits a UTF-8 character"
            )));
        }
        if range.start < cursor {
            return Err(CoreError::InvalidEdit(format!(
                "range {range:?} overlaps a previous edit ending at {cursor}"
            )));
        }
        out.push_str(&raw[cursor..range.start]);
        out.push_str(replacement);
        cursor = range.end;
    }
    out.push_str(&raw[cursor..]);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bundle::BundleSnapshot;
    use crate::parse::{parse_file, split_frontmatter};
    use crate::path::BundleRelPath;

    #[test]
    fn applies_unordered_edits() {
        let out = apply_byte_replacements(
            "hello world",
            &[
                (6..11, "OKF".into()),
                (0..5, "hi".into()),
                (5..5, ",".into()),
            ],
        );
        assert_eq!(out.unwrap(), "hi, OKF");
    }

    #[test]
    fn rejects_bad_ranges() {
        assert!(apply_byte_replacements("abc", &[(0..4, String::new())]).is_err());
        assert!(
            apply_byte_replacements("abc", &[(0..2, String::new()), (1..3, String::new())])
                .is_err()
        );
        assert!(apply_byte_replacements("é", &[(1..2, String::new())]).is_err());
        #[expect(clippy::reversed_empty_ranges)]
        let reversed = 2..1;
        assert!(apply_byte_replacements("abc", &[(reversed, String::new())]).is_err());
    }

    #[test]
    fn wikilink_fix_leaves_frontmatter_untouched() {
        let raw = "---\ntitle: \"[[not a link]]\"   # odd spacing kept\ntype: Note\n---\nSee [[Target]] and `[[code]]`.\n";
        let target = BundleRelPath::new("notes/Target.md").unwrap();
        let from = BundleRelPath::new("daily/today.md").unwrap();
        let mut snap = BundleSnapshot::new();
        snap.insert_file(parse_file(&target, "---\ntype: Note\n---\n"));
        let parsed = parse_file(&from, raw);
        let edits: Vec<_> = parsed
            .markdown
            .as_ref()
            .unwrap()
            .wikilinks
            .iter()
            .filter_map(|w| Some((w.byte_range.clone(), snap.wikilink_replacement(&from, w)?)))
            .collect();
        assert_eq!(edits.len(), 1);
        let fixed = apply_byte_replacements(raw, &edits).unwrap();
        assert_eq!(
            split_frontmatter(&fixed).raw_block,
            split_frontmatter(raw).raw_block
        );
        assert!(fixed.ends_with("See [Target](../notes/Target.md) and `[[code]]`.\n"));
    }
}
