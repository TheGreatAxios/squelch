#![forbid(unsafe_code)]

//! Cut the static out of CLI output — TTY-aware TOON/JSON formatting and
//! `--llms`/`--schema` discovery for `clap` and `serde` CLIs.
//!
//! ```no_run
//! use std::process::ExitCode;
//! use clap::Parser;
//! use serde::Serialize;
//! use squelch::{Squelch, SquelchArgs};
//!
//! #[derive(Parser)]
//! #[command(name = "echo-demo", version, about = "Greet someone.")]
//! struct Cli {
//!     name: String,
//!     #[command(flatten)]
//!     squelch: SquelchArgs,
//! }
//!
//! #[derive(Serialize)]
//! struct Greeting {
//!     name: String,
//!     message: String,
//! }
//!
//! fn main() -> ExitCode {
//!     let cli = squelch::parse::<Cli>();
//!     let greeting = Greeting {
//!         message: format!("Hello, {}!", cli.name),
//!         name: cli.name,
//!     };
//!     Squelch::new(&cli.squelch).finish(Ok(greeting), |g| g.message.clone())
//! }
//! ```

pub mod error;
pub mod format;
pub mod llms;

use std::io::{self, IsTerminal as _, Write};
use std::process::ExitCode;

use clap::Parser;
use serde::Serialize;
use serde_json::Value;

pub use crate::error::SquelchError;
pub use crate::format::{Format, format_json, format_toon, format_value};
pub use crate::llms::{render_llms, render_schema};

/// Handle `--llms` and `--schema` discovery flags, then parse CLI arguments.
///
/// Prints discovery output and exits with code `0` when a discovery flag is present.
pub fn parse<C: Parser>() -> C {
    match llms::maybe_handle_discovery::<C>() {
        Ok(true) => std::process::exit(0),
        Ok(false) => C::parse(),
        Err(err) => {
            let io = Squelch::new(&SquelchArgs::default());
            let _ = io.emit_error(&err);
            std::process::exit(i32::from(err.exit_code));
        }
    }
}

/// Reusable `clap` arguments for TTY-aware output formatting and CLI discovery.
#[derive(Debug, Clone, Default, PartialEq, Eq, clap::Args)]
pub struct SquelchArgs {
    /// Output format (`toon` or `json`). Defaults to `toon` when piped.
    #[arg(long, global = true, value_enum, conflicts_with = "json")]
    pub format: Option<Format>,

    /// Shorthand for `--format json`.
    #[arg(long, global = true, conflicts_with = "format")]
    pub json: bool,

    /// Print compact Markdown command table and exit.
    #[arg(long, global = true)]
    pub llms: bool,

    /// Print JSON Schema for the active command and exit.
    #[arg(long, global = true)]
    pub schema: bool,
}

impl SquelchArgs {
    /// Return the explicitly requested output format, if any flag set it.
    pub fn requested_format(&self) -> Option<Format> {
        if self.json {
            Some(Format::Json)
        } else {
            self.format
        }
    }

    /// Resolve the active machine-readable format, defaulting to [`Format::Toon`].
    pub fn resolved_format(&self) -> Format {
        self.requested_format().unwrap_or(Format::Toon)
    }
}

/// Shell I/O coordinator that detects TTY mode and emits formatted output.
#[derive(Debug, Clone)]
pub struct Squelch {
    args: SquelchArgs,
    is_tty: bool,
}

impl Squelch {
    /// Create a new `Squelch` instance using `std::io::stdout().is_terminal()`.
    pub fn new(args: &SquelchArgs) -> Self {
        Self::with_tty(args, io::stdout().is_terminal())
    }

    /// Create a `Squelch` instance with an explicit TTY state.
    pub fn with_tty(args: &SquelchArgs, is_tty: bool) -> Self {
        Self {
            args: args.clone(),
            is_tty,
        }
    }

    /// Return `true` when rendering for an interactive human terminal.
    pub fn is_human(&self) -> bool {
        self.is_tty && self.args.requested_format().is_none()
    }

    /// Return the resolved machine-readable [`Format`].
    pub fn format(&self) -> Format {
        self.args.resolved_format()
    }

    /// Render a value to a string according to active flags and TTY mode.
    pub fn render_to_string<T: Serialize>(
        &self,
        value: &T,
        human_render: impl FnOnce(&T) -> String,
    ) -> Result<String, SquelchError> {
        if self.is_human() {
            return Ok(human_render(value));
        }

        let json_val =
            serde_json::to_value(value).map_err(|err| SquelchError::serialize(err.to_string()))?;
        Ok(format_value(&json_val, self.format()))
    }

    /// Emit a value to stdout and return `ExitCode::SUCCESS`.
    pub fn emit<T: Serialize>(
        &self,
        value: &T,
        human_render: impl FnOnce(&T) -> String,
    ) -> Result<ExitCode, SquelchError> {
        let rendered = self.render_to_string(value, human_render)?;
        let mut stdout = io::stdout().lock();
        write_line(&mut stdout, &rendered).map_err(|err| SquelchError::io(err.to_string()))?;
        Ok(ExitCode::SUCCESS)
    }

    /// Render a [`SquelchError`] according to active flags and TTY mode.
    pub fn render_error(&self, err: &SquelchError) -> String {
        if self.is_human() {
            return err.render_human();
        }

        let value = serde_json::to_value(err).unwrap_or_else(|_| Value::String(err.to_string()));
        format_value(&value, self.format())
    }

    /// Emit a [`SquelchError`] to stderr and return its exit code.
    pub fn emit_error(&self, err: &SquelchError) -> ExitCode {
        let rendered = self.render_error(err);
        let mut stderr = io::stderr().lock();
        let _ = write_line(&mut stderr, &rendered);
        ExitCode::from(err.exit_code)
    }

    /// Emit a `Result` value or structured error and return the corresponding [`ExitCode`].
    pub fn finish<T: Serialize, F>(&self, result: Result<T, SquelchError>, human: F) -> ExitCode
    where
        F: FnOnce(&T) -> String,
    {
        match result {
            Ok(val) => match self.emit(&val, human) {
                Ok(code) => code,
                Err(err) => self.emit_error(&err),
            },
            Err(err) => self.emit_error(&err),
        }
    }
}

fn write_line(writer: &mut impl Write, text: &str) -> io::Result<()> {
    writer.write_all(text.as_bytes())?;
    if !text.ends_with('\n') {
        writer.write_all(b"\n")?;
    }
    writer.flush()
}

#[cfg(test)]
mod tests {
    use clap::Parser;
    use serde::Serialize;

    use super::{Format, Squelch, SquelchArgs, SquelchError};

    #[derive(Debug, Parser)]
    struct TestCli {
        #[command(flatten)]
        squelch: SquelchArgs,
    }

    #[derive(Serialize)]
    struct Item {
        id: u32,
        name: &'static str,
    }

    #[derive(Serialize)]
    struct Report {
        items: Vec<Item>,
        score: u32,
    }

    fn sample_report() -> Report {
        Report {
            items: vec![
                Item {
                    id: 1,
                    name: "alpha",
                },
                Item {
                    id: 2,
                    name: "beta",
                },
            ],
            score: 99,
        }
    }

    #[test]
    fn clap_enforces_format_flag_conflicts() {
        assert!(TestCli::try_parse_from(["app", "--json", "--format", "toon"]).is_err());

        let parsed = TestCli::try_parse_from(["app", "--format", "json"]);
        assert!(parsed.is_ok());
        if let Ok(cli) = parsed {
            assert_eq!(cli.squelch.resolved_format(), Format::Json);
        }
    }

    #[test]
    fn tty_auto_detection_switches_between_human_and_toon() {
        let args = SquelchArgs::default();
        let tty_squelch = Squelch::with_tty(&args, true);
        let piped_squelch = Squelch::with_tty(&args, false);

        assert!(tty_squelch.is_human());
        assert!(!piped_squelch.is_human());

        let report = sample_report();
        let human = tty_squelch.render_to_string(&report, |r| format!("Score: {}", r.score));
        assert_eq!(human.ok().as_deref(), Some("Score: 99"));

        let piped = piped_squelch.render_to_string(&report, |r| format!("Score: {}", r.score));
        assert!(piped.is_ok());
        if let Ok(text) = piped {
            assert!(text.contains("items[2]{id,name}:"));
            assert!(text.contains("score: 99"));
        }
    }

    #[test]
    fn renders_errors_for_tty_and_json_modes() {
        let err = SquelchError::not_found("record missing").with_hint("Check the ID");

        let human = Squelch::with_tty(&SquelchArgs::default(), true).render_error(&err);
        assert!(human.contains("error [NOT_FOUND]: record missing"));
        assert!(human.contains("hint: Check the ID"));

        let json_args = SquelchArgs {
            json: true,
            ..SquelchArgs::default()
        };
        let structured = Squelch::with_tty(&json_args, true).render_error(&err);
        let parsed: Result<serde_json::Value, _> = serde_json::from_str(&structured);
        assert!(parsed.is_ok());
        if let Ok(val) = parsed {
            assert_eq!(val["code"], "NOT_FOUND");
            assert_eq!(val["message"], "record missing");
            assert_eq!(val["hint"], "Check the ID");
        }
    }

    #[test]
    fn finish_emits_ok_and_err_results_with_matching_exit_codes() {
        let io = Squelch::with_tty(&SquelchArgs::default(), false);

        let ok_code = io.finish(Ok(sample_report()), |r| format!("Score: {}", r.score));
        assert_eq!(
            format!("{ok_code:?}"),
            format!("{:?}", std::process::ExitCode::SUCCESS)
        );

        let err_code = io.finish::<Report, _>(
            Err(SquelchError::not_found("missing").with_exit_code(3)),
            |_| unreachable!(),
        );
        assert_eq!(
            format!("{err_code:?}"),
            format!("{:?}", std::process::ExitCode::from(3))
        );
    }
}
