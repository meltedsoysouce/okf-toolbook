//! `clap` definitions for every `okf` subcommand and flag.

use camino::Utf8PathBuf;
use clap::{Args, Parser, Subcommand, ValueEnum};
use okf_core::{LifecycleStatus, StaleMode, TrustTier, VisibilityPolicy};

/// Author, lint, and search OKF v0.3 bundles in Obsidian vaults.
#[derive(Debug, Parser)]
#[command(name = "okf", version, about)]
pub(crate) struct Cli {
    /// Bundle root directory. Defaults to upward discovery from the current directory
    /// (`init` defaults to the current directory).
    #[arg(short = 'b', long = "bundle", global = true, value_name = "DIR")]
    pub(crate) bundle: Option<Utf8PathBuf>,

    /// Override the current time (RFC 3339, e.g. `2026-12-09T09:00:00Z`).
    #[arg(long, global = true, value_name = "RFC3339")]
    pub(crate) now: Option<String>,

    /// Emit structured JSON on stdout.
    #[arg(long, global = true)]
    pub(crate) json: bool,

    #[command(subcommand)]
    pub(crate) command: Command,
}

#[derive(Debug, Subcommand)]
pub(crate) enum Command {
    /// Initialize a bundle: root `index.md`, `log.md`, and `.okf.toml`.
    Init(InitArgs),
    /// Create a new concept file.
    New(NewArgs),
    /// Check the bundle against OKF v0.3 and Obsidian interop rules.
    Lint(LintArgs),
    /// List visible concepts from frontmatter only.
    Ls(LsArgs),
    /// Search concept bodies behind the lifecycle gate.
    Grep(GrepArgs),
    /// Print one concept or one section of it.
    Read(ReadArgs),
}

#[derive(Debug, Args)]
pub(crate) struct InitArgs {
    /// Bundle root to initialize (created if missing). Defaults to `--bundle` or the current directory.
    pub(crate) dir: Option<Utf8PathBuf>,
    /// Title for a newly created root `index.md`.
    #[arg(long)]
    pub(crate) title: Option<String>,
    /// Description for a newly created root `index.md`.
    #[arg(long)]
    pub(crate) description: Option<String>,
    /// SPDX license expression for a newly created root `index.md`.
    #[arg(long, value_name = "SPDX")]
    pub(crate) license: Option<String>,
    /// `default_actor` written to `.okf.toml` (e.g. `human:alice`).
    #[arg(long)]
    pub(crate) actor: Option<String>,
    /// `default_ttl` written to `.okf.toml` (e.g. `90d`).
    #[arg(long, value_name = "TTL")]
    pub(crate) default_ttl: Option<String>,
    /// Do not write `.okf.toml`.
    #[arg(long, conflicts_with = "overwrite_config")]
    pub(crate) no_config: bool,
    /// Replace an existing `.okf.toml`.
    #[arg(long)]
    pub(crate) overwrite_config: bool,
}

#[derive(Debug, Args)]
pub(crate) struct NewArgs {
    /// Concept path relative to the bundle root (`.md` optional).
    pub(crate) target: String,
    /// OKF concept `type` (e.g. `Runbook`, `Attested Computation`).
    #[arg(long = "type", value_name = "TYPE")]
    pub(crate) concept_type: String,
    /// Display title.
    #[arg(long)]
    pub(crate) title: Option<String>,
    /// One-line summary.
    #[arg(long)]
    pub(crate) description: Option<String>,
    /// Canonical resource URI or bundle path.
    #[arg(long, value_name = "URI")]
    pub(crate) resource: Option<String>,
    /// Tag (repeatable).
    #[arg(short = 't', long = "tag", value_name = "TAG")]
    pub(crate) tags: Vec<String>,
    /// Lifecycle status.
    #[arg(long, value_enum)]
    pub(crate) status: Option<StatusArg>,
    /// Actor for `generated.by` (e.g. `human:alice`, `agent:claude`).
    #[arg(long)]
    pub(crate) actor: Option<String>,
    /// Relative TTL converted to `stale_after` (e.g. `30d`, `12w`, `48h`).
    #[arg(long, value_name = "TTL")]
    pub(crate) ttl: Option<String>,
    /// Absolute `stale_after` timestamp.
    #[arg(long, value_name = "RFC3339", conflicts_with = "ttl")]
    pub(crate) stale_after: Option<String>,
    /// `runtime` (required for `Attested Computation`).
    #[arg(long)]
    pub(crate) runtime: Option<String>,
    /// Update the containing directory's `index.md`.
    #[arg(long)]
    pub(crate) update_index: bool,
    /// Prepend a creation entry to root `log.md`.
    #[arg(long)]
    pub(crate) update_log: bool,
    /// Replace an existing file at the same path.
    #[arg(long)]
    pub(crate) overwrite: bool,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub(crate) enum StatusArg {
    Draft,
    Stable,
    Deprecated,
}

impl From<StatusArg> for LifecycleStatus {
    fn from(value: StatusArg) -> Self {
        match value {
            StatusArg::Draft => Self::Draft,
            StatusArg::Stable => Self::Stable,
            StatusArg::Deprecated => Self::Deprecated,
        }
    }
}

#[derive(Debug, Args)]
pub(crate) struct LintArgs {
    /// Warnings fail the run.
    #[arg(long)]
    pub(crate) strict: bool,
    /// Stale concepts (`OKF101`) fail the run.
    #[arg(long)]
    pub(crate) fail_on_stale: bool,
    /// Apply lossless fixes, then lint again.
    #[arg(long)]
    pub(crate) fix: bool,
}

#[derive(Debug, Clone, Copy, Default, ValueEnum)]
pub(crate) enum StaleArg {
    /// Hide stale concepts and report them as skipped.
    #[default]
    Exclude,
    /// Show stale concepts with a warning.
    Warn,
    /// Show stale concepts without a warning.
    Include,
}

/// Query filters and lifecycle gates shared by `ls` and `grep`.
#[derive(Debug, Args)]
pub(crate) struct VisibilityArgs {
    /// Only concepts of this type (repeatable, any-of).
    #[arg(long = "type", value_name = "TYPE")]
    pub(crate) types: Vec<String>,
    /// Only concepts with this tag (repeatable, all-of).
    #[arg(long = "tag", value_name = "TAG")]
    pub(crate) tags: Vec<String>,
    /// Minimum trust tier: unverified, machine-confirmed, or human-reviewed.
    #[arg(long, value_name = "TIER", value_parser = parse_trust)]
    pub(crate) min_trust: Option<TrustTier>,
    /// How to treat stale concepts.
    #[arg(long, value_enum, default_value_t = StaleArg::Exclude)]
    pub(crate) stale: StaleArg,
    /// Include `status: deprecated` concepts.
    #[arg(long)]
    pub(crate) include_deprecated: bool,
    /// Include `status: draft` concepts.
    #[arg(long)]
    pub(crate) include_draft: bool,
    /// Include concepts with an unknown status.
    #[arg(long)]
    pub(crate) include_custom_status: bool,
}

impl VisibilityArgs {
    pub(crate) fn policy(&self) -> VisibilityPolicy {
        VisibilityPolicy {
            stale: match self.stale {
                StaleArg::Exclude => StaleMode::Exclude,
                StaleArg::Warn => StaleMode::Warn,
                StaleArg::Include => StaleMode::Include,
            },
            include_deprecated: self.include_deprecated,
            include_draft: self.include_draft,
            include_custom_status: self.include_custom_status,
            types: self.types.clone(),
            tags: self.tags.clone(),
            min_trust: self.min_trust,
        }
    }
}

fn parse_trust(raw: &str) -> Result<TrustTier, String> {
    TrustTier::parse(raw).ok_or_else(|| {
        format!("`{raw}` is not a trust tier (unverified, machine-confirmed, human-reviewed)")
    })
}

#[derive(Debug, Args)]
pub(crate) struct LsArgs {
    /// Folder to list. Defaults to the whole bundle.
    pub(crate) folder: Option<String>,
    #[command(flatten)]
    pub(crate) visibility: VisibilityArgs,
}

#[derive(Debug, Args)]
pub(crate) struct GrepArgs {
    /// Regex pattern (or literal with `-F`).
    pub(crate) pattern: String,
    /// Case-insensitive matching.
    #[arg(short = 'i', long)]
    pub(crate) ignore_case: bool,
    /// Treat the pattern as a literal string.
    #[arg(short = 'F', long)]
    pub(crate) fixed_strings: bool,
    /// Context lines before and after each match.
    #[arg(short = 'C', long = "context", value_name = "N")]
    pub(crate) context: Option<usize>,
    /// Context lines before each match (overrides `-C`).
    #[arg(short = 'B', long = "before-context", value_name = "N")]
    pub(crate) before_context: Option<usize>,
    /// Context lines after each match (overrides `-C`).
    #[arg(short = 'A', long = "after-context", value_name = "N")]
    pub(crate) after_context: Option<usize>,
    /// Search frontmatter too (bodies only by default).
    #[arg(long)]
    pub(crate) search_frontmatter: bool,
    /// Only search paths matching this POSIX glob (e.g. `projects/**`).
    #[arg(short = 'g', long = "glob", value_name = "GLOB")]
    pub(crate) glob: Option<String>,
    /// Maximum match lines shown per file.
    #[arg(short = 'm', long = "max-count", value_name = "N")]
    pub(crate) max_count: Option<usize>,
    /// Stop after this many files with matches.
    #[arg(long, value_name = "N")]
    pub(crate) max_files: Option<usize>,
    #[command(flatten)]
    pub(crate) visibility: VisibilityArgs,
}

#[expect(
    clippy::struct_excessive_bools,
    reason = "each bool is an independent `okf read` flag"
)]
#[derive(Debug, Args)]
pub(crate) struct ReadArgs {
    /// Concept ID or path (`.md` optional).
    pub(crate) target: String,
    /// Print only the section under this heading.
    #[arg(short = 's', long, value_name = "HEADING")]
    pub(crate) section: Option<String>,
    /// Include the frontmatter.
    #[arg(long)]
    pub(crate) frontmatter: bool,
    /// Do not follow `superseded_by` from deprecated concepts.
    #[arg(long)]
    pub(crate) no_follow_superseded: bool,
    /// Fail with exit code 3 on stale or deprecated concepts.
    #[arg(long)]
    pub(crate) require_fresh: bool,
    /// Allow reading reserved or unmanaged Markdown files.
    #[arg(long)]
    pub(crate) raw: bool,
}
