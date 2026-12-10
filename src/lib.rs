#![forbid(unsafe_code)]

//! Cut the static out of CLI output — TTY-aware TOON/JSON/Markdown formatting,
//! filtering, pagination, and `--llms`/`--schema` discovery for `clap` and `serde` CLIs.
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
//!     Squelch::new(&cli.squelch, "echo-demo").finish(Ok(greeting), |g| g.message.clone())
//! }
//! ```

pub mod error;
pub mod filter;
pub mod format;
pub mod llms;
pub mod tokens;

use std::io::{self, IsTerminal as _, Write};
use std::process::ExitCode;
use std::time::Instant;

use clap::Parser;
use serde::Serialize;
use serde_json::Value;

pub use crate::error::{Cta, SquelchError};
pub use crate::filter::filter_value;
pub use crate::format::{
    Format, MarkdownTable, format_json, format_jsonl, format_markdown, format_toon, format_value,
    format_yaml,
};
pub use crate::llms::{
    maybe_handle_discovery, maybe_handle_discovery_from_args, maybe_handle_discovery_from_iter,
    render_discovery_from_iter, render_llms, render_llms_full, render_schema,
};
pub use crate::tokens::{TokenPage, estimate_tokens, paginate_tokens};

/// Handle `--llms`, `--llms-full`, and `--schema` discovery flags, then parse CLI arguments.
///
/// Prints discovery output and exits with code `0` when a discovery flag is present.
/// Emits a structured error and exits with code `2` when discovery arguments are invalid.
pub fn parse<C: Parser>() -> C {
    match maybe_handle_discovery_from_args::<C>() {
        Ok(true) => std::process::exit(0),
        Ok(false) => C::parse(),
        Err(err) => {
            let cmd = C::command();
            let io = Squelch::new(&SquelchArgs::default(), cmd.get_name());
            let _ = io.emit_error(&err);
            std::process::exit(2);
        }
    }
}

/// Reusable `clap` arguments for shell I/O, output formatting, filtering, pagination, and discovery.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, Default, PartialEq, Eq, clap::Args)]
pub struct SquelchArgs {
    /// Output format (`toon`, `json`, `yaml`, `md`, `jsonl`). Defaults to `toon` when piped.
    #[arg(long, global = true, value_enum, conflicts_with_all = ["json", "markdown"])]
    pub format: Option<Format>,

    /// Shorthand for `--format json`.
    #[arg(long, global = true, conflicts_with_all = ["markdown", "format"])]
    pub json: bool,

    /// Shorthand for `--format md`.
    #[arg(long, global = true, conflicts_with_all = ["json", "format"])]
    pub markdown: bool,

    /// Wrap output in `{ ok, data|error, meta }` envelope.
    #[arg(long, global = true)]
    pub full_output: bool,

    /// Project output fields using comma-separated dot-paths and array slices.
    #[arg(long, global = true, value_name = "PATHS")]
    pub filter_output: Option<String>,

    /// Print estimated token count instead of payload.
    #[arg(long, global = true)]
    pub token_count: bool,

    /// Maximum estimated tokens to emit.
    #[arg(long, global = true, value_name = "N")]
    pub token_limit: Option<usize>,

    /// Starting token offset for paginated output.
    #[arg(long, global = true, value_name = "N")]
    pub token_offset: Option<usize>,

    /// Print compact Markdown command table and exit.
    #[arg(long, global = true)]
    pub llms: bool,

    /// Print full Markdown manifest with argument, option, and env tables and exit.
    #[arg(long, global = true)]
    pub llms_full: bool,

    /// Print JSON Schema for the active command and exit.
    #[arg(long, global = true)]
    pub schema: bool,

    /// Output format for `--llms`, `--llms-full`, or `--schema`.
    #[arg(long, global = true, value_enum)]
    pub llms_format: Option<Format>,
}

impl SquelchArgs {
    /// Return the explicitly requested output format, if any flag set it.
    pub fn requested_format(&self) -> Option<Format> {
        if self.json {
            Some(Format::Json)
        } else if self.markdown {
            Some(Format::Md)
        } else {
            self.format
        }
    }

    /// Resolve the active machine-readable format, defaulting to [`Format::Toon`].
    pub fn resolved_format(&self) -> Format {
        self.requested_format().unwrap_or(Format::Toon)
    }
}

#[derive(Serialize)]
struct EnvelopeMeta<'a> {
    command: &'a str,
    duration_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    next_offset: Option<usize>,
    #[serde(skip_serializing_if = "slice_is_empty")]
    cta: &'a [Cta],
}

fn slice_is_empty<T>(slice: &[T]) -> bool {
    slice.is_empty()
}

#[derive(Serialize)]
struct SuccessEnvelope<'a> {
    ok: bool,
    data: Value,
    meta: EnvelopeMeta<'a>,
}

#[derive(Serialize)]
struct ErrorEnvelope<'a> {
    ok: bool,
    error: &'a SquelchError,
    meta: EnvelopeMeta<'a>,
}

/// Shell I/O coordinator that detects TTY mode and emits formatted, filtered, paginated output.
#[derive(Debug, Clone)]
pub struct Squelch {
    args: SquelchArgs,
    command: String,
    started_at: Instant,
    is_tty: bool,
    ctas: Vec<Cta>,
}

impl Squelch {
    /// Create a new `Squelch` instance using `std::io::stdout().is_terminal()`.
    pub fn new(args: &SquelchArgs, command: impl Into<String>) -> Self {
        Self::with_tty(args, command, io::stdout().is_terminal())
    }

    /// Create a `Squelch` instance with an explicit TTY state.
    pub fn with_tty(args: &SquelchArgs, command: impl Into<String>, is_tty: bool) -> Self {
        Self {
            args: args.clone(),
            command: command.into(),
            started_at: Instant::now(),
            is_tty,
            ctas: Vec::new(),
        }
    }

    /// Attach a next-step CTA included in `--full-output` metadata.
    #[must_use]
    pub fn with_cta(mut self, cta: Cta) -> Self {
        self.ctas.push(cta);
        self
    }

    /// Attach multiple next-step CTAs included in `--full-output` metadata.
    #[must_use]
    pub fn with_ctas(mut self, ctas: impl IntoIterator<Item = Cta>) -> Self {
        self.ctas.extend(ctas);
        self
    }

    /// Return `true` when rendering for an interactive human terminal.
    pub fn is_human(&self) -> bool {
        self.is_tty
            && self.args.requested_format().is_none()
            && !self.args.full_output
            && self.args.filter_output.is_none()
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
            let rendered = human_render(value);
            return Ok(self.apply_token_controls(&rendered));
        }

        let mut json_val =
            serde_json::to_value(value).map_err(|err| SquelchError::serialize(err.to_string()))?;

        if let Some(expr) = &self.args.filter_output {
            json_val = filter_value(&json_val, expr)?;
        }

        if self.args.full_output {
            return self.render_full_envelope(json_val);
        }

        let rendered = format_value(&json_val, self.format());
        Ok(self.apply_token_controls(&rendered))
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

        let value = if self.args.full_output {
            let envelope = ErrorEnvelope {
                ok: false,
                error: err,
                meta: EnvelopeMeta {
                    command: &self.command,
                    duration_ms: self.elapsed_ms(),
                    next_offset: None,
                    cta: &err.cta,
                },
            };
            serde_json::to_value(&envelope).unwrap_or_else(|_| Value::String(err.to_string()))
        } else {
            serde_json::to_value(err).unwrap_or_else(|_| Value::String(err.to_string()))
        };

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

    fn render_full_envelope(&self, data: Value) -> Result<String, SquelchError> {
        let format = self.format();
        let mut payload_data = data;
        let mut next_offset = None;

        if !self.args.token_count
            && (self.args.token_limit.is_some() || self.args.token_offset.is_some())
        {
            let offset = self.args.token_offset.unwrap_or(0);
            let formatted_data = format_value(&payload_data, format);
            let page = paginate_tokens(&formatted_data, offset, self.args.token_limit);
            if page.truncated {
                payload_data = Value::String(page.text);
                next_offset = page.next_offset;
            }
        }

        let envelope = SuccessEnvelope {
            ok: true,
            data: payload_data,
            meta: EnvelopeMeta {
                command: &self.command,
                duration_ms: self.elapsed_ms(),
                next_offset,
                cta: &self.ctas,
            },
        };
        let env_val = serde_json::to_value(&envelope)
            .map_err(|err| SquelchError::serialize(err.to_string()))?;
        let rendered = format_value(&env_val, format);

        if self.args.token_count {
            return Ok(estimate_tokens(&rendered).to_string());
        }

        Ok(rendered)
    }

    fn apply_token_controls(&self, rendered: &str) -> String {
        if self.args.token_count {
            return estimate_tokens(rendered).to_string();
        }
        if self.args.token_limit.is_some() || self.args.token_offset.is_some() {
            let offset = self.args.token_offset.unwrap_or(0);
            let page = paginate_tokens(rendered, offset, self.args.token_limit);
            return page.format_with_footer();
        }
        rendered.to_owned()
    }

    fn elapsed_ms(&self) -> u64 {
        u64::try_from(self.started_at.elapsed().as_millis()).unwrap_or(u64::MAX)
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

    use super::{Cta, Format, Squelch, SquelchArgs, SquelchError};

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
        assert!(TestCli::try_parse_from(["app", "--json", "--markdown"]).is_err());
        assert!(TestCli::try_parse_from(["app", "--json", "--format", "yaml"]).is_err());
        assert!(TestCli::try_parse_from(["app", "--markdown", "--format", "toon"]).is_err());

        let parsed = TestCli::try_parse_from([
            "app",
            "--format",
            "yaml",
            "--full-output",
            "--filter-output",
            "items[0,1].name,score",
            "--token-limit",
            "50",
            "--token-offset",
            "10",
        ]);
        assert!(parsed.is_ok());
        if let Ok(cli) = parsed {
            assert_eq!(cli.squelch.resolved_format(), Format::Yaml);
            assert!(cli.squelch.full_output);
            assert_eq!(
                cli.squelch.filter_output.as_deref(),
                Some("items[0,1].name,score")
            );
            assert_eq!(cli.squelch.token_limit, Some(50));
            assert_eq!(cli.squelch.token_offset, Some(10));
        }
    }

    #[test]
    fn tty_auto_detection_switches_between_human_and_toon() {
        let args = SquelchArgs::default();
        let tty_squelch = Squelch::with_tty(&args, "report", true);
        let piped_squelch = Squelch::with_tty(&args, "report", false);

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
    fn full_output_and_token_controls_work_end_to_end() {
        let args = SquelchArgs {
            json: true,
            full_output: true,
            filter_output: Some("items[0,1].name,score".to_owned()),
            ..SquelchArgs::default()
        };
        let squelch = Squelch::with_tty(&args, "audit", true)
            .with_cta(Cta::new("audit --format md", "Render Markdown"));

        assert!(!squelch.is_human());
        let out = squelch.render_to_string(&sample_report(), |_| "human".to_owned());
        assert!(out.is_ok());
        if let Ok(text) = out {
            let parsed: Result<serde_json::Value, _> = serde_json::from_str(&text);
            assert!(parsed.is_ok());
            if let Ok(val) = parsed {
                assert_eq!(val["ok"], true);
                assert_eq!(val["data"]["score"], 99);
                assert_eq!(val["data"]["items"][0]["name"], "alpha");
                assert_eq!(val["meta"]["command"], "audit");
                assert_eq!(val["meta"]["cta"][0]["command"], "audit --format md");
            }
        }
    }

    #[test]
    fn token_count_and_pagination_work_in_render_and_full_output() {
        let count_args = SquelchArgs {
            token_count: true,
            ..SquelchArgs::default()
        };
        let squelch = Squelch::with_tty(&count_args, "report", false);
        let count_out = squelch.render_to_string(&sample_report(), |_| "human".to_owned());
        assert!(count_out.is_ok());
        if let Ok(text) = count_out {
            assert!(text.parse::<usize>().is_ok_and(|n| n > 0));
        }

        let page_args = SquelchArgs {
            json: true,
            full_output: true,
            token_limit: Some(3),
            token_offset: Some(0),
            ..SquelchArgs::default()
        };
        let paged = Squelch::with_tty(&page_args, "report", false);
        let out = paged.render_to_string(&sample_report(), |_| "human".to_owned());
        assert!(out.is_ok());
        if let Ok(text) = out {
            let parsed: Result<serde_json::Value, _> = serde_json::from_str(&text);
            assert!(parsed.is_ok());
            if let Ok(val) = parsed {
                assert_eq!(val["ok"], true);
                assert_eq!(val["meta"]["next_offset"], 3);
            }
        }
    }

    #[test]
    fn renders_errors_for_tty_and_structured_modes() {
        let err = SquelchError::new("NOT_FOUND", "record missing")
            .with_hint("Check the ID")
            .with_cta("app list", "List records");

        let human = Squelch::with_tty(&SquelchArgs::default(), "get", true).render_error(&err);
        assert!(human.contains("error [NOT_FOUND]: record missing"));

        let json_args = SquelchArgs {
            json: true,
            full_output: true,
            ..SquelchArgs::default()
        };
        let structured = Squelch::with_tty(&json_args, "get", true).render_error(&err);
        let parsed: Result<serde_json::Value, _> = serde_json::from_str(&structured);
        assert!(parsed.is_ok());
        if let Ok(val) = parsed {
            assert_eq!(val["ok"], false);
            assert_eq!(val["error"]["code"], "NOT_FOUND");
            assert_eq!(val["meta"]["command"], "get");
        }
    }

    #[test]
    fn token_count_ignores_pagination_under_full_output() {
        let full_count_args = SquelchArgs {
            json: true,
            full_output: true,
            token_count: true,
            ..SquelchArgs::default()
        };
        let limited_count_args = SquelchArgs {
            json: true,
            full_output: true,
            token_count: true,
            token_limit: Some(3),
            token_offset: Some(1),
            ..SquelchArgs::default()
        };

        let full_count = Squelch::with_tty(&full_count_args, "report", false)
            .render_to_string(&sample_report(), |_| "human".to_owned());
        let limited_count = Squelch::with_tty(&limited_count_args, "report", false)
            .render_to_string(&sample_report(), |_| "human".to_owned());

        assert!(full_count.is_ok());
        assert_eq!(full_count.ok(), limited_count.ok());
    }

    #[test]
    fn finish_emits_ok_and_err_results_with_matching_exit_codes() {
        let io = Squelch::with_tty(&SquelchArgs::default(), "report", false);

        let ok_code = io.finish(Ok(sample_report()), |r| format!("Score: {}", r.score));
        assert_eq!(
            format!("{ok_code:?}"),
            format!("{:?}", std::process::ExitCode::SUCCESS)
        );

        let err_code = io.finish::<Report, _>(
            Err(SquelchError::new("NOT_FOUND", "missing").with_exit_code(3)),
            |_| unreachable!(),
        );
        assert_eq!(
            format!("{err_code:?}"),
            format!("{:?}", std::process::ExitCode::from(3))
        );

        let bad_filter_args = SquelchArgs {
            filter_output: Some("[invalid".to_owned()),
            ..SquelchArgs::default()
        };
        let bad_io = Squelch::with_tty(&bad_filter_args, "report", false);
        let filter_err_code = bad_io.finish(Ok(sample_report()), |_| "human".to_owned());
        assert_eq!(
            format!("{filter_err_code:?}"),
            format!("{:?}", std::process::ExitCode::from(2))
        );
    }
}
