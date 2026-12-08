//! Minimal YAML 1.2 scalar emission for generated frontmatter (SPEC §4).

use std::borrow::Cow;
use std::fmt::Write as _;

use saphyr::Scalar;

/// Emit `value` as a YAML scalar: plain when unambiguous, otherwise double-quoted.
///
/// Quotes anything a core-schema parser (or a YAML 1.1 parser) could read as
/// non-string: numbers, booleans, nulls, timestamps, versions like `0.3`, plus
/// values with indicators, `:`, `#`, surrounding whitespace, or control characters.
#[must_use]
pub fn yaml_string(value: &str) -> String {
    if is_plain_safe(value) {
        value.to_owned()
    } else {
        double_quoted(value)
    }
}

/// Always double-quote (used for timestamps, per the SPEC examples).
#[must_use]
pub fn double_quoted(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => {
                let _ = write!(out, "\\u{:04X}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn is_plain_safe(value: &str) -> bool {
    const YAML11_SPECIAL: [&str; 10] = [
        "yes", "no", "on", "off", "y", "n", "true", "false", "null", "~",
    ];
    let Some(first) = value.chars().next() else {
        return false;
    };
    value.trim() == value
        && !"-?:,[]{}#&*!|>'\"%@`".contains(first)
        && !first.is_ascii_digit()
        && !matches!(first, '.' | '+')
        && !value.contains([':', '#'])
        && !value.chars().any(char::is_control)
        && !YAML11_SPECIAL.contains(&value.to_ascii_lowercase().as_str())
        && matches!(
            Scalar::parse_from_cow(Cow::Borrowed(value)),
            Scalar::String(_)
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_ambiguous_scalars() {
        for (input, expected) in [
            ("Metric", "Metric"),
            ("Attested Computation", "Attested Computation"),
            (
                "reference_agent/gemini-2.5-pro",
                "reference_agent/gemini-2.5-pro",
            ),
            ("0.3", "\"0.3\""),
            ("true", "\"true\""),
            ("Yes", "\"Yes\""),
            ("null", "\"null\""),
            ("2026-06-30", "\"2026-06-30\""),
            ("human:ahormati", "\"human:ahormati\""),
            ("a # b", "\"a # b\""),
            ("- x", "\"- x\""),
            (" padded", "\" padded\""),
            ("", "\"\""),
            ("say \"hi\"\n", "\"say \\\"hi\\\"\\n\""),
            (".inf", "\".inf\""),
        ] {
            assert_eq!(yaml_string(input), expected, "{input:?}");
        }
    }
}
