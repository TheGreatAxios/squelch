//! Structured CLI errors with machine-readable codes and hints.

use std::fmt::{self, Write as _};

use serde::Serialize;

/// Structured CLI error with machine-readable code, optional hint, and exit code.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SquelchError {
    /// Stable machine-readable error code (for example, `INVALID_INPUT`).
    pub code: String,
    /// Concise error message.
    pub message: String,
    /// Optional actionable hint to fix the problem.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    /// Process exit code to return.
    pub exit_code: u8,
}

impl SquelchError {
    /// Create a new error with default exit code `1`.
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            hint: None,
            exit_code: 1,
        }
    }

    /// Create an `INVALID_INPUT` error with exit code `2`.
    pub fn invalid_input(message: impl Into<String>) -> Self {
        Self::new("INVALID_INPUT", message).with_exit_code(2)
    }

    /// Create a `NOT_FOUND` error with exit code `1`.
    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new("NOT_FOUND", message)
    }

    /// Create an `IO_ERROR` error with exit code `1`.
    pub fn io(message: impl Into<String>) -> Self {
        Self::new("IO_ERROR", message)
    }

    /// Create a `SERIALIZE_ERROR` error with exit code `1`.
    pub fn serialize(message: impl Into<String>) -> Self {
        Self::new("SERIALIZE_ERROR", message)
    }

    /// Create an `INTERNAL_ERROR` error with exit code `1`.
    pub fn internal(message: impl Into<String>) -> Self {
        Self::new("INTERNAL_ERROR", message)
    }

    /// Attach an actionable hint.
    #[must_use]
    pub fn with_hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    /// Override the process exit code.
    #[must_use]
    pub fn with_exit_code(mut self, exit_code: u8) -> Self {
        self.exit_code = exit_code;
        self
    }

    /// Render a clean human-readable error message for terminal output.
    pub fn render_human(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(out, "error [{}]: {}", self.code, self.message);
        if let Some(hint) = &self.hint {
            let _ = writeln!(out, "hint: {hint}");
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
    use super::SquelchError;

    #[test]
    fn builds_and_renders_human_error() {
        let err = SquelchError::invalid_input("unknown option")
            .with_hint("Run with --schema to inspect available options");

        assert_eq!(err.code, "INVALID_INPUT");
        assert_eq!(err.exit_code, 2);

        let rendered = err.render_human();
        assert!(rendered.contains("error [INVALID_INPUT]: unknown option"));
        assert!(rendered.contains("hint: Run with --schema to inspect available options"));
    }
}
