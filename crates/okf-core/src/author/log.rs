//! Updating `log.md` (SPEC §9): no frontmatter, `## YYYY-MM-DD` groups, newest date first.

use std::fmt::Write as _;

use pulldown_cmark::{Event, HeadingLevel, Parser, Tag};
use time::Date;

use crate::markdown::okf_markdown_options;
use crate::model::OkfTimestamp;
use crate::parse::{parse_log_date, split_frontmatter};

const DEFAULT_TITLE: &str = "# Directory Update Log";

/// Add one entry to a `log.md`, creating the file text when `existing` is `None`.
///
/// The entry goes first under the `## <date>` heading, which is created in date order
/// (newest first) when missing. Existing text is otherwise left untouched, and its
/// line ending (`\n` or `\r\n`) is reused.
#[must_use]
pub fn prepend_log_entry(
    existing: Option<&str>,
    date: Date,
    action: &str,
    entry_markdown: &str,
) -> String {
    let date_text = OkfTimestamp::DateOnlyUtc(date).to_string();
    let text = existing.unwrap_or_default();
    let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let line = entry_line(action, entry_markdown, nl);

    if text.trim().is_empty() {
        return format!("{DEFAULT_TITLE}{nl}{nl}## {date_text}{nl}{line}{nl}");
    }

    let headings = date_headings(text);
    if let Some(&(_, start)) = headings.iter().find(|(d, _)| *d == Some(date)) {
        let at = after_heading_and_blank_lines(text, start);
        let prefix = if text[..at].ends_with('\n') { "" } else { nl };
        return splice(text, at, &format!("{prefix}{line}{nl}"));
    }
    if let Some(&(_, start)) = headings.iter().find(|(d, _)| d.is_some_and(|d| d < date)) {
        return splice(text, start, &format!("## {date_text}{nl}{line}{nl}{nl}"));
    }
    let mut out = text.to_owned();
    if !out.ends_with('\n') {
        out.push_str(nl);
    }
    out.push_str(nl);
    let _ = write!(out, "## {date_text}{nl}{line}{nl}");
    out
}

fn entry_line(action: &str, entry_markdown: &str, nl: &str) -> String {
    let body = entry_markdown
        .trim()
        .replace("\r\n", "\n")
        .replace('\n', &format!("{nl}  "));
    match action.trim() {
        "" => format!("* {body}"),
        action => format!("* **{action}**: {body}"),
    }
}

/// `(date, byte offset of the heading line)` for every level-2 heading in the body.
fn date_headings(text: &str) -> Vec<(Option<Date>, usize)> {
    let split = split_frontmatter(text);
    let mut out = Vec::new();
    let mut open: Option<(usize, String)> = None;
    for (event, range) in Parser::new_ext(split.body, okf_markdown_options()).into_offset_iter() {
        match event {
            Event::Start(Tag::Heading {
                level: HeadingLevel::H2,
                ..
            }) => open = Some((range.start + split.body_offset, String::new())),
            Event::Text(t) | Event::Code(t) => {
                if let Some((_, title)) = open.as_mut() {
                    title.push_str(&t);
                }
            }
            Event::End(pulldown_cmark::TagEnd::Heading(HeadingLevel::H2)) => {
                if let Some((start, title)) = open.take() {
                    out.push((parse_log_date(title.trim()), start));
                }
            }
            _ => {}
        }
    }
    out
}

fn after_heading_and_blank_lines(text: &str, heading_start: usize) -> usize {
    let mut pos = text[heading_start..]
        .find('\n')
        .map_or(text.len(), |i| heading_start + i + 1);
    while pos < text.len() {
        let line_end = text[pos..].find('\n').map_or(text.len(), |i| pos + i + 1);
        if !text[pos..line_end].trim().is_empty() || line_end == text.len() && !text.ends_with('\n')
        {
            break;
        }
        pos = line_end;
    }
    pos
}

fn splice(text: &str, at: usize, insert: &str) -> String {
    let mut out = String::with_capacity(text.len() + insert.len());
    out.push_str(&text[..at]);
    out.push_str(insert);
    out.push_str(&text[at..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::date;

    #[test]
    fn creates_new_log() {
        assert_eq!(
            prepend_log_entry(None, date!(2026 - 05 - 22), "Creation", "Added [X](x.md)."),
            "# Directory Update Log\n\n## 2026-05-22\n* **Creation**: Added [X](x.md).\n"
        );
    }

    #[test]
    fn inserts_into_existing_date_newest_first() {
        let log =
            "# Log\n\n## 2026-05-22\n\n* **Update**: old\n\n## 2026-05-15\n* **Init**: base\n";
        assert_eq!(
            prepend_log_entry(Some(log), date!(2026 - 05 - 22), "Update", "new"),
            "# Log\n\n## 2026-05-22\n\n* **Update**: new\n* **Update**: old\n\n## 2026-05-15\n* **Init**: base\n"
        );
    }

    #[test]
    fn creates_date_groups_in_order() {
        let log = "# Log\n\n## 2026-05-22\n* a\n\n## 2026-05-15\n* b\n";
        assert_eq!(
            prepend_log_entry(Some(log), date!(2026 - 06 - 01), "", "newest"),
            "# Log\n\n## 2026-06-01\n* newest\n\n## 2026-05-22\n* a\n\n## 2026-05-15\n* b\n"
        );
        assert_eq!(
            prepend_log_entry(Some(log), date!(2026 - 05 - 20), "", "middle"),
            "# Log\n\n## 2026-05-22\n* a\n\n## 2026-05-20\n* middle\n\n## 2026-05-15\n* b\n"
        );
        assert_eq!(
            prepend_log_entry(Some(log), date!(2026 - 01 - 01), "", "oldest"),
            "# Log\n\n## 2026-05-22\n* a\n\n## 2026-05-15\n* b\n\n## 2026-01-01\n* oldest\n"
        );
    }

    #[test]
    fn keeps_crlf_and_ignores_fenced_headings() {
        let log = "# Log\r\n\r\n```\r\n## 2026-09-09\r\n```\r\n\r\n## 2026-05-22\r\n* a\r\n";
        assert_eq!(
            prepend_log_entry(Some(log), date!(2026 - 05 - 22), "Fix", "b"),
            "# Log\r\n\r\n```\r\n## 2026-09-09\r\n```\r\n\r\n## 2026-05-22\r\n* **Fix**: b\r\n* a\r\n"
        );
    }

    #[test]
    fn heading_at_eof_without_newline() {
        assert_eq!(
            prepend_log_entry(
                Some("# Log\n\n## 2026-05-22"),
                date!(2026 - 05 - 22),
                "",
                "x"
            ),
            "# Log\n\n## 2026-05-22\n* x\n"
        );
    }
}
