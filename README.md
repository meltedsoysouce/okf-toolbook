# okf-toolbook

Cross-platform CLI (`okf`) for authoring, linting, and searching Open Knowledge Format (OKF) v0.3 bundles in Obsidian vaults.

`okf` reads and writes the vault directory directly. It does not need Obsidian running, writes files atomically so Obsidian Sync never sees a partial file, and applies the same lifecycle rules (`stale_after`, `status`, `superseded_by`) for humans and agents.

## Install

```sh
cargo install --path crates/okf-cli
```

## Usage

```sh
# Create index.md (okf_version "0.3"), log.md, and .okf.toml. Safe to rerun.
okf init --title "Team KB" --actor human:alice --default-ttl 90d

# Create a concept. --ttl becomes an absolute stale_after.
okf new guides/setup --type Runbook --title "Setup" --ttl 30d --tag ops --update-index --update-log

# Lint. --strict fails on warnings; --fix applies lossless rewrites
# (for example [[setup]] -> [setup](setup.md)) and lints again.
okf lint --strict
okf lint --fix

# List concepts from frontmatter only.
okf ls guides --tag ops --min-trust human-reviewed

# Search bodies. Stale, deprecated, draft, and custom-status concepts are
# hidden by default but reported in a `skipped` footer with the flag that shows them.
okf grep -i "rollout" -C 2
okf grep "kubernetes" --stale=warn
okf grep "legacy" --include-deprecated

# Read a concept or one section. Deprecated concepts redirect to superseded_by.
okf read guides/setup --section Install
okf read guides/setup --require-fresh
```

Global options work with every subcommand:

| Option | Effect |
| --- | --- |
| `-b, --bundle <DIR>` | Bundle root. Without it, `init` uses the current directory and other commands search upward for `.okf.toml` or a root `index.md` with `okf_version`. |
| `--now <RFC3339>` | Fix the current time, for reproducible runs and tests. |
| `--json` | Print structured JSON on stdout, including errors as `{"error": {"kind", "message", "exit_code"}}`. |

`okf grep` text output is one header per file with type, trust tier, and freshness, followed by ripgrep-style `N:` match and `N-` context lines:

```text
guides/setup.md [type="Runbook" | trust=unverified | fresh_until=2027-01-08T09:00:00Z]
  18: Check the rollout.
---
skipped: 1 stale concept matched pattern (pass --stale=warn to inspect)
  stale since 2026-01-01T00:00:00Z: notes/old.md
```

## Exit codes

| Code | Meaning |
| --- | --- |
| `0` | Success. `lint` passed; `grep` found at least one visible match. |
| `1` | `lint` policy failed, or `grep` found no visible match. The `skipped` report is still printed. |
| `2` | Usage, parse, configuration, I/O, or missing-file error. |
| `3` | `read --require-fresh` refused a stale or deprecated concept. |

## `.okf.toml`

`okf init` writes this file at the bundle root. Every key is optional.

```toml
default_actor = "human:alice"   # generated.by for `okf new` without --actor
default_ttl = "90d"             # TTL when --ttl, --stale-after, and type_ttls are absent
auto_update_index = false       # behave as if --update-index were always passed
auto_update_log = false         # behave as if --update-log were always passed
ignore_globs = ["daily/**", "templates/**"]  # skipped by ls, grep, and OKF105

[type_ttls]
Runbook = "30d"                 # per-type TTL, matched case-insensitively
```

TTLs are a positive integer with `h`, `d`, or `w`.

## Architecture

A Cargo workspace of five crates. `crates/okf-cli/tests/arch_dag.rs` fails the build if an internal dependency outside this graph appears.

| Crate | Role | Depends on |
| --- | --- | --- |
| `okf-core` | Pure domain model, parsing, visibility gate, text rendering. No I/O, env, or clock. | none |
| `okf-lint` | Deterministic lint rules over an in-memory snapshot. | `okf-core` |
| `okf-store` | Filesystem boundary: discovery, path normalization, atomic writes, `.okf.toml`. | `okf-core` |
| `okf-search` | Read-only `ls`, `grep`, and `read`. | `okf-core`, `okf-store` |
| `okf-cli` | Argument parsing, clock, output, exit codes. | all of the above |

## Development

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
```

CI runs these on Ubuntu, macOS, and Windows.
