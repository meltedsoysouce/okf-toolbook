//! Subcommand handlers: open the bundle, call the library crates, format the result.

use std::fmt::Write as _;

use camino::Utf8PathBuf;
use okf_core::author::TtlDuration;
use okf_core::{Freshness, LifecycleStatus, Now, OkfTimestamp};
use okf_lint::{LintOptions, LintReport, check_bundle};
use okf_search::{
    GrepRequest, ListReport, ListRequest, ReadRequest, SkippedCounts, grep_bundle, list_concepts,
    read_concept, render_grep_compact,
};
use okf_store::{
    BundleReader, BundleWriter, CONFIG_FILE_NAME, CreateConceptRequest, InitBundleRequest,
    VaultConfig, normalize_concept_rel_input,
};
use serde::Serialize;

use crate::cli::{GrepArgs, InitArgs, LintArgs, LsArgs, NewArgs, ReadArgs};
use crate::error::CliError;
use crate::output::Output;

const EXIT_OK: u8 = 0;
const EXIT_FAIL: u8 = 1;

/// Global options shared by every subcommand.
pub(crate) struct Context {
    pub(crate) bundle: Option<Utf8PathBuf>,
    pub(crate) now: Now,
    pub(crate) json: bool,
}

impl Context {
    fn reader(&self) -> Result<BundleReader, CliError> {
        Ok(match &self.bundle {
            Some(root) => BundleReader::open(root)?,
            None => BundleReader::discover(&current_dir()?)?,
        })
    }

    fn writer(&self) -> Result<BundleWriter, CliError> {
        Ok(match &self.bundle {
            Some(root) => BundleWriter::open(root)?,
            None => BundleWriter::discover(&current_dir()?)?,
        })
    }

    /// `--json` output of `value`, or the text rendering.
    fn render<T: Serialize>(&self, value: &T, text: String, code: u8) -> Result<Output, CliError> {
        if self.json {
            Ok(Output::stdout(json_line(value)?, code))
        } else {
            Ok(Output::stdout(text, code))
        }
    }
}

pub(crate) fn json_line<T: Serialize + ?Sized>(value: &T) -> Result<String, CliError> {
    let mut text = serde_json::to_string_pretty(value)?;
    text.push('\n');
    Ok(text)
}

fn current_dir() -> Result<Utf8PathBuf, CliError> {
    let cwd = std::env::current_dir()
        .map_err(|err| CliError::Usage(format!("cannot read the current directory: {err}")))?;
    Utf8PathBuf::from_path_buf(cwd).map_err(|raw| {
        CliError::Usage(format!(
            "current directory `{}` is not valid UTF-8",
            raw.display()
        ))
    })
}

fn non_blank(raw: Option<&String>) -> Option<String> {
    raw.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty())
}

pub(crate) fn init(ctx: &Context, args: &InitArgs) -> Result<Output, CliError> {
    let root: Utf8PathBuf = match (&args.dir, &ctx.bundle) {
        (Some(dir), _) | (None, Some(dir)) => dir.clone(),
        (None, None) => current_dir()?,
    };
    if let Some(ttl) = &args.default_ttl {
        let _ = TtlDuration::parse(ttl)?;
    }
    let writer = BundleWriter::create_or_open(&root)?;
    let request = InitBundleRequest {
        title: non_blank(args.title.as_ref()),
        description: non_blank(args.description.as_ref()),
        license: non_blank(args.license.as_ref()),
        write_config: !args.no_config,
        overwrite_config: args.overwrite_config,
        config: VaultConfig {
            default_actor: non_blank(args.actor.as_ref()),
            default_ttl: non_blank(args.default_ttl.as_ref()),
            ..VaultConfig::default()
        },
    };
    let outcome = writer.init_bundle(&request, ctx.now)?;

    let mut text = format!("Initialized OKF bundle at {}\n", outcome.root);
    let verb = |created: bool| if created { "created" } else { "kept   " };
    let _ = writeln!(text, "  {} index.md", verb(outcome.created_index));
    let _ = writeln!(text, "  {} log.md", verb(outcome.created_log));
    if outcome.wrote_config {
        let _ = writeln!(text, "  wrote   {CONFIG_FILE_NAME}");
    } else if !args.no_config {
        let _ = writeln!(
            text,
            "  kept    {CONFIG_FILE_NAME} (pass --overwrite-config to replace)"
        );
    }
    ctx.render(&outcome, text, EXIT_OK)
}

pub(crate) fn new(ctx: &Context, args: &NewArgs) -> Result<Output, CliError> {
    let writer = ctx.writer()?;
    let mut request = CreateConceptRequest::new(
        normalize_concept_rel_input(args.target.trim())?,
        args.concept_type.trim(),
    );
    request.title = non_blank(args.title.as_ref());
    request.description = non_blank(args.description.as_ref());
    request.resource = non_blank(args.resource.as_ref());
    request.tags.clone_from(&args.tags);
    request.status = args.status.map(LifecycleStatus::from);
    request.actor = non_blank(args.actor.as_ref());
    request.stale_after = args
        .stale_after
        .as_deref()
        .map(OkfTimestamp::parse)
        .transpose()?;
    request.ttl = args.ttl.as_deref().map(TtlDuration::parse).transpose()?;
    request.runtime = non_blank(args.runtime.as_ref());
    request.overwrite = args.overwrite;
    request.update_index = args.update_index;
    request.update_log = args.update_log;

    let created = writer.create_concept(&request, ctx.now)?;

    let mut text = format!("Created {}", created.path);
    match &created.stale_after {
        Some(deadline) => {
            let _ = writeln!(text, " (stale_after {deadline})");
        }
        None => text.push('\n'),
    }
    for updated in [&created.updated_index, &created.updated_log]
        .into_iter()
        .flatten()
    {
        let _ = writeln!(text, "  updated {updated}");
    }
    ctx.render(&created, text, EXIT_OK)
}

#[derive(Serialize)]
struct LintOutput<'a> {
    passed: bool,
    fixed_files: &'a [okf_core::BundleRelPath],
    #[serde(flatten)]
    report: &'a LintReport,
}

pub(crate) fn lint(ctx: &Context, args: &LintArgs) -> Result<Output, CliError> {
    let writer = if args.fix { Some(ctx.writer()?) } else { None };
    let reader = match &writer {
        Some(writer) => writer.reader().clone(),
        None => ctx.reader()?,
    };
    let run = |reader: &BundleReader| -> Result<(LintReport, LintOptions, _), CliError> {
        let loaded = reader.load_bundle()?;
        let options = LintOptions {
            ignored_paths: loaded.ignored_paths,
            strict: args.strict,
            fail_on_stale: args.fail_on_stale,
        };
        let report = check_bundle(&loaded.snapshot, ctx.now, &options);
        Ok((report, options, loaded.raw_markdown))
    };

    let (mut report, mut options, raw_markdown) = run(&reader)?;
    let mut fixed_files = Vec::new();
    if let Some(writer) = &writer {
        let plan = report.fix_plan();
        if !plan.is_empty() {
            fixed_files = writer.apply_replacements(&raw_markdown, &plan)?;
            (report, options, _) = run(&reader)?;
        }
    }
    let passed = !report.should_fail(&options);
    let code = if passed { EXIT_OK } else { EXIT_FAIL };

    let text = render_lint(&report, &fixed_files, args.fix, passed);
    ctx.render(
        &LintOutput {
            passed,
            fixed_files: &fixed_files,
            report: &report,
        },
        text,
        code,
    )
}

fn render_lint(
    report: &LintReport,
    fixed_files: &[okf_core::BundleRelPath],
    fix: bool,
    passed: bool,
) -> String {
    let mut text = String::new();
    if fix {
        if fixed_files.is_empty() {
            text.push_str("fixed 0 files\n");
        } else {
            let _ = writeln!(text, "fixed {} file(s):", fixed_files.len());
            for path in fixed_files {
                let _ = writeln!(text, "  {path}");
            }
        }
    }
    for d in &report.diagnostics {
        let _ = write!(text, "{}", d.path);
        if let Some(line) = d.line {
            let _ = write!(text, ":{line}");
        }
        let severity = match d.severity {
            okf_lint::Severity::Error => "error",
            okf_lint::Severity::Warning => "warning",
        };
        let _ = write!(text, ": {} {severity}: {}", d.code, d.message);
        if let Some(field) = &d.field {
            let _ = write!(text, " [{field}]");
        }
        if d.fix.is_some() {
            text.push_str(" (fixable)");
        }
        text.push('\n');
    }
    let s = &report.summary;
    let _ = writeln!(
        text,
        "{}: {} error(s), {} warning(s), {} stale, {} fixable",
        if passed { "lint passed" } else { "lint failed" },
        s.error_count,
        s.warning_count,
        s.stale_count,
        s.fixable_count
    );
    if s.fixable_count > 0 && !fix {
        text.push_str("run `okf lint --fix` to apply fixable rewrites\n");
    }
    text
}

pub(crate) fn ls(ctx: &Context, args: &LsArgs) -> Result<Output, CliError> {
    let reader = ctx.reader()?;
    let request = ListRequest {
        folder: args.folder.clone(),
        policy: args.visibility.policy(),
    };
    let report = list_concepts(&reader, ctx.now, &request)?;
    let text = render_ls(&report);
    ctx.render(&report, text, EXIT_OK)
}

fn render_ls(report: &ListReport) -> String {
    let mut text = String::new();
    for item in &report.items {
        let _ = write!(
            text,
            "{} [type=\"{}\" | trust={} | {}",
            item.id,
            item.type_name,
            item.trust_tier.as_str(),
            freshness_label(&item.freshness)
        );
        if item.status != LifecycleStatus::Stable {
            let _ = write!(text, " | status={}", item.status);
        }
        let _ = write!(text, "] - {}", item.effective_title);
        if let Some(description) = item.description.as_deref().filter(|d| !d.is_empty()) {
            let _ = write!(text, ": {description}");
        }
        text.push('\n');
    }
    if report.items.is_empty() {
        text.push_str("no visible concepts\n");
    }
    render_skipped_counts(&mut text, &report.skipped);
    text
}

fn freshness_label(freshness: &Freshness) -> String {
    match freshness {
        Freshness::NoDeadline => "fresh".to_owned(),
        Freshness::Fresh { until } => format!("fresh_until={until}"),
        Freshness::Stale { since } => format!("STALE since {since}"),
        Freshness::Malformed { raw } => format!("STALE (malformed stale_after {raw:?})"),
    }
}

fn render_skipped_counts(text: &mut String, counts: &SkippedCounts) {
    let total = counts.total();
    if total == 0 {
        return;
    }
    let mut parts = Vec::new();
    let mut flags = Vec::new();
    for (n, label, flag) in [
        (counts.stale, "stale", "--stale=warn"),
        (counts.deprecated, "deprecated", "--include-deprecated"),
        (counts.draft, "draft", "--include-draft"),
        (
            counts.custom_status,
            "custom-status",
            "--include-custom-status",
        ),
    ] {
        if n > 0 {
            parts.push(format!("{n} {label}"));
            flags.push(flag);
        }
    }
    let noun = if total == 1 { "concept" } else { "concepts" };
    let _ = writeln!(
        text,
        "---\nskipped: {} {noun} (pass {} to show)",
        parts.join(", "),
        flags.join(" or ")
    );
}

pub(crate) fn grep(ctx: &Context, args: &GrepArgs) -> Result<Output, CliError> {
    let reader = ctx.reader()?;
    let context = args.context.unwrap_or(0);
    let request = GrepRequest {
        pattern: args.pattern.clone(),
        fixed_strings: args.fixed_strings,
        case_insensitive: args.ignore_case,
        before_context: args.before_context.unwrap_or(context),
        after_context: args.after_context.unwrap_or(context),
        search_frontmatter: args.search_frontmatter,
        path_glob: args.glob.clone(),
        max_matches_per_file: args.max_count,
        max_files: args.max_files,
        policy: args.visibility.policy(),
    };
    let report = grep_bundle(&reader, ctx.now, &request)?;
    let code = if report.matches.is_empty() {
        EXIT_FAIL
    } else {
        EXIT_OK
    };
    let text = render_grep_compact(&report);
    ctx.render(&report, text, code)
}

pub(crate) fn read(ctx: &Context, args: &ReadArgs) -> Result<Output, CliError> {
    let reader = ctx.reader()?;
    let request = ReadRequest {
        target: args.target.clone(),
        section: args.section.clone(),
        include_frontmatter: args.frontmatter,
        follow_superseded: !args.no_follow_superseded,
        require_fresh: args.require_fresh,
        allow_raw_markdown: args.raw,
    };
    let report = read_concept(&reader, ctx.now, &request)?;
    let mut text = String::new();
    for warning in &report.warnings {
        let _ = writeln!(text, "[OKF WARNING] {warning}");
    }
    text.push_str(&report.content);
    if !text.ends_with('\n') {
        text.push('\n');
    }
    ctx.render(&report, text, EXIT_OK)
}

/// Resolve `--now` once at startup.
pub(crate) fn resolve_now(raw: Option<&str>) -> Result<Now, CliError> {
    match raw {
        Some(raw) => Ok(Now::parse_rfc3339(raw)?),
        None => Ok(Now::from_utc(time::OffsetDateTime::now_utc())),
    }
}
