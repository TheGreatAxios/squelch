//! Structured errors and next-step call-to-action hints.

use std::fmt::{self, Write as _};

use serde::Serialize;

/// A suggested follow-up command for a human or agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Cta {
    /// Exact command string to run next.
    pub command: String,
    /// Short description of what the command does.
    pub description: String,
}

impl Cta {
    /// Create a new call-to-action suggestion.
    pub fn new(command: impl Into<String>, description: impl Into<String>) -> Self {
        Self {
            command: command.into(),
            description: description.into(),
        }
    }
}

/// Structured CLI error with machine-readable code, hint, retry flag, exit code, and CTAs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SquelchError {
    /// Stable machine-readable error code (for example, `INVALID_INPUT`).
    pub code: String,
    /// Concise error message.
    pub message: String,
    /// Optional actionable hint to fix the problem.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    /// Whether retrying the same command may succeed.
    pub retryable: bool,
    /// Process exit code to return.
    pub exit_code: u8,
    /// Suggested follow-up commands.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub cta: Vec<Cta>,
}

impl SquelchError {
    /// Create a new error with default exit code `1` and `retryable = false`.
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            hint: None,
            retryable: false,
            exit_code: 1,
            cta: Vec::new(),
        }
    }

    /// Create an `INVALID_INPUT` error with exit code `2`.
    pub fn invalid_input(message: impl Into<String>) -> Self {
        Self::new("INVALID_INPUT", message).with_exit_code(2)
    }

    /// Create an `IO_ERROR` error with exit code `1`.
    pub fn io(message: impl Into<String>) -> Self {
        Self::new("IO_ERROR", message)
    }

    /// Create a `SERIALIZE_ERROR` error with exit code `1`.
    pub fn serialize(message: impl Into<String>) -> Self {
        Self::new("SERIALIZE_ERROR", message)
    }

    /// Attach an actionable hint.
    #[must_use]
    pub fn with_hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    /// Mark whether the error is retryable.
    #[must_use]
    pub fn with_retryable(mut self, retryable: bool) -> Self {
        self.retryable = retryable;
        self
    }

    /// Override the process exit code.
    #[must_use]
    pub fn with_exit_code(mut self, exit_code: u8) -> Self {
        self.exit_code = exit_code;
        self
    }

    /// Append a follow-up CTA command.
    #[must_use]
    pub fn with_cta(mut self, command: impl Into<String>, description: impl Into<String>) -> Self {
        self.cta.push(Cta::new(command, description));
        self
    }

    /// Render a clean human-readable error message for terminal output.
    pub fn render_human(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(out, "error [{}]: {}", self.code, self.message);
        if let Some(hint) = &self.hint {
            let _ = writeln!(out, "hint: {hint}");
        }
        if !self.cta.is_empty() {
            out.push_str("next:\n");
            for item in &self.cta {
                let _ = writeln!(out, "  {} — {}", item.command, item.description);
            }
        }
        out
    }
}

impl fmt::Display for SquelchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{}] {}", self.code, self.message)
    }
}

impl std::error::Error for SquelchError {}

#[cfg(test)]
mod tests {
    use super::{Cta, SquelchError};

    #[test]
    fn builds_and_renders_human_error() {
        let err = SquelchError::invalid_input("unknown filter path")
            .with_hint("Use dot-separated field names like summary.score")
            .with_retryable(false)
            .with_cta("app --schema", "Inspect available output fields");

        assert_eq!(err.code, "INVALID_INPUT");
        assert_eq!(err.exit_code, 2);
        assert!(!err.retryable);
        assert_eq!(
            err.cta,
            vec![Cta::new("app --schema", "Inspect available output fields")]
        );

        let rendered = err.render_human();
        assert!(rendered.contains("error [INVALID_INPUT]: unknown filter path"));
        assert!(rendered.contains("hint: Use dot-separated field names like summary.score"));
        assert!(rendered.contains("app --schema — Inspect available output fields"));
    }
}
