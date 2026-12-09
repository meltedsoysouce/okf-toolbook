//! The only place `okf` writes to stdout and stderr.

use std::io::Write as _;

/// What a command prints and how it exits.
#[derive(Debug, Default)]
pub(crate) struct Output {
    pub(crate) stdout: String,
    pub(crate) stderr: String,
    pub(crate) code: u8,
}

impl Output {
    pub(crate) fn stdout(text: String, code: u8) -> Self {
        Self {
            stdout: text,
            stderr: String::new(),
            code,
        }
    }

    pub(crate) fn stderr(text: String, code: u8) -> Self {
        Self {
            stdout: String::new(),
            stderr: text,
            code,
        }
    }
}

/// Write both streams. Write errors (e.g. a closed pipe in `okf grep ... | head`) are
/// ignored: the exit code already describes the command's outcome.
pub(crate) fn emit(output: &Output) {
    if !output.stdout.is_empty() {
        let mut out = std::io::stdout().lock();
        let _ = out.write_all(output.stdout.as_bytes());
        let _ = out.flush();
    }
    if !output.stderr.is_empty() {
        let mut err = std::io::stderr().lock();
        let _ = err.write_all(output.stderr.as_bytes());
        let _ = err.flush();
    }
}
