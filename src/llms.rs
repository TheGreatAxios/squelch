//! Progressive CLI discovery (`--llms`, `--llms-full`, `--schema`) from `clap::Command`.

use std::ffi::OsString;
use std::fmt::Write as _;
use std::io;

use clap::{Arg, ArgAction, Command, CommandFactory, ValueEnum as _};
use serde_json::{Map, Value, json};

use crate::SquelchArgs;
use crate::error::SquelchError;
use crate::format::{Format, MarkdownTable, format_value};

/// Maximum subcommand recursion depth during introspection.
pub const MAX_DEPTH: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DiscoveryMode {
    Llms,
    LlmsFull,
    Schema,
}

struct ParsedDiscovery {
    mode: DiscoveryMode,
    subcommand_path: Vec<String>,
    format: Option<Format>,
}

/// Handle `--schema`, `--llms-full`, or `--llms` directly from a `clap::Command`.
///
/// Writes output to stdout and returns `true` when any discovery flag was active.
pub fn maybe_handle_discovery(args: &SquelchArgs, cmd: Command, subcommand_path: &[&str]) -> bool {
    let mode = if args.schema {
        DiscoveryMode::Schema
    } else if args.llms_full {
        DiscoveryMode::LlmsFull
    } else if args.llms {
        DiscoveryMode::Llms
    } else {
        return false;
    };

    let rendered = render_discovery(cmd, mode, subcommand_path, args.llms_format);
    let mut stdout = io::stdout().lock();
    let _ = write_output(&mut stdout, &rendered);
    true
}

/// Inspect process arguments before `Cli::parse()` and handle `--llms`, `--llms-full`,
/// `--schema`, and `--llms-format <fmt>` even when required subcommands or positional
/// arguments are omitted.
///
/// Writes discovery output to stdout and returns `Ok(true)` when handled.
pub fn maybe_handle_discovery_from_args<C: CommandFactory>() -> Result<bool, SquelchError> {
    maybe_handle_discovery_from_iter::<C, _, _>(std::env::args_os())
}

/// Inspect an argument iterator before `Cli::parse()` and handle `--llms`, `--llms-full`,
/// `--schema`, and `--llms-format <fmt>`.
///
/// Writes discovery output to stdout and returns `Ok(true)` when handled.
pub fn maybe_handle_discovery_from_iter<C, I, T>(args: I) -> Result<bool, SquelchError>
where
    C: CommandFactory,
    I: IntoIterator<Item = T>,
    T: Into<OsString>,
{
    let Some(rendered) = render_discovery_from_iter::<C, _, _>(args)? else {
        return Ok(false);
    };
    let mut stdout = io::stdout().lock();
    write_output(&mut stdout, &rendered).map_err(|err| SquelchError::io(err.to_string()))?;
    Ok(true)
}

/// Inspect an argument iterator before `Cli::parse()` and return rendered discovery output
/// when `--llms`, `--llms-full`, or `--schema` is present.
pub fn render_discovery_from_iter<C, I, T>(args: I) -> Result<Option<String>, SquelchError>
where
    C: CommandFactory,
    I: IntoIterator<Item = T>,
    T: Into<OsString>,
{
    let mut root = C::command();
    root.build();

    let Some(parsed) = parse_discovery_args(&root, args)? else {
        return Ok(None);
    };

    let path_refs: Vec<&str> = parsed.subcommand_path.iter().map(String::as_str).collect();
    Ok(Some(render_discovery(
        root,
        parsed.mode,
        &path_refs,
        parsed.format,
    )))
}

fn parse_discovery_args<I, T>(
    root: &Command,
    args: I,
) -> Result<Option<ParsedDiscovery>, SquelchError>
where
    I: IntoIterator<Item = T>,
    T: Into<OsString>,
{
    let mut iter = args.into_iter().map(Into::into);
    let _ = iter.next(); // Skip binary name (argv[0]).

    let mut mode: Option<DiscoveryMode> = None;
    let mut raw_format: Option<String> = None;
    let mut subcommand_path: Vec<String> = Vec::new();
    let mut current_cmd = root;
    let mut accepting_subcommand = true;

    while let Some(arg_os) = iter.next() {
        let Some(token) = arg_os.to_str() else {
            accepting_subcommand = false;
            continue;
        };

        if token == "--" {
            break;
        }

        match token {
            "--schema" => mode = Some(DiscoveryMode::Schema),
            "--llms-full" if mode != Some(DiscoveryMode::Schema) => {
                mode = Some(DiscoveryMode::LlmsFull);
            }
            "--llms" if mode.is_none() => mode = Some(DiscoveryMode::Llms),
            "--llms-full" | "--llms" => {}
            "--llms-format" => {
                let next = iter.next().ok_or_else(|| {
                    SquelchError::invalid_input("missing value for --llms-format")
                })?;
                raw_format = Some(next.to_string_lossy().into_owned());
            }
            _ => {
                if let Some(val) = token.strip_prefix("--llms-format=") {
                    if val.is_empty() {
                        return Err(SquelchError::invalid_input(
                            "missing value for --llms-format",
                        ));
                    }
                    raw_format = Some(val.to_owned());
                } else if let Some(long_flag) = token.strip_prefix("--") {
                    if !long_flag.contains('=') && long_takes_value(current_cmd, long_flag) {
                        let _ = iter.next();
                    }
                } else if let Some(cluster) = token.strip_prefix('-')
                    && !cluster.is_empty()
                {
                    let mut chars = cluster.chars().peekable();
                    while let Some(short) = chars.next() {
                        if short_takes_value(current_cmd, short) {
                            if chars.peek().is_none() {
                                let _ = iter.next();
                            }
                            break;
                        }
                    }
                } else if !token.starts_with('-') && accepting_subcommand {
                    if subcommand_path.len() < MAX_DEPTH
                        && let Some(sub) = find_subcommand_by_name_or_alias(current_cmd, token)
                    {
                        current_cmd = sub;
                        subcommand_path.push(sub.get_name().to_owned());
                    } else {
                        accepting_subcommand = false;
                    }
                }
            }
        }
    }

    let Some(mode) = mode else {
        return Ok(None);
    };

    let format = match raw_format {
        Some(fmt) => Some(Format::from_str(&fmt, true).map_err(|_| {
            SquelchError::invalid_input(format!(
                "invalid --llms-format '{fmt}'; expected one of: toon, json, yaml, md, jsonl"
            ))
        })?),
        None => None,
    };

    Ok(Some(ParsedDiscovery {
        mode,
        subcommand_path,
        format,
    }))
}

fn find_subcommand_by_name_or_alias<'a>(cmd: &'a Command, token: &str) -> Option<&'a Command> {
    cmd.get_subcommands()
        .find(|sub| sub.get_name() == token || sub.get_all_aliases().any(|alias| alias == token))
}

fn long_takes_value(cmd: &Command, long: &str) -> bool {
    cmd.get_arguments().any(|arg| {
        arg.get_action().takes_values()
            && (arg.get_long() == Some(long)
                || arg
                    .get_all_aliases()
                    .is_some_and(|aliases| aliases.contains(&long)))
    })
}

fn short_takes_value(cmd: &Command, short: char) -> bool {
    cmd.get_arguments().any(|arg| {
        arg.get_action().takes_values()
            && (arg.get_short() == Some(short)
                || arg
                    .get_all_short_aliases()
                    .is_some_and(|aliases| aliases.contains(&short)))
    })
}

fn render_discovery(
    mut cmd: Command,
    mode: DiscoveryMode,
    subcommand_path: &[&str],
    format: Option<Format>,
) -> String {
    match mode {
        DiscoveryMode::Schema => {
            let schema = render_schema_owned(cmd, subcommand_path);
            format_value(&schema, format.unwrap_or(Format::Json))
        }
        DiscoveryMode::LlmsFull => match format {
            None | Some(Format::Md) => render_llms_full_owned(cmd),
            Some(fmt) => {
                cmd.build();
                format_value(&render_llms_full_value(&cmd), fmt)
            }
        },
        DiscoveryMode::Llms => match format {
            None | Some(Format::Md) => render_llms_owned(cmd),
            Some(fmt) => {
                cmd.build();
                format_value(&render_llms_value(&cmd), fmt)
            }
        },
    }
}

fn write_output(writer: &mut impl io::Write, text: &str) -> io::Result<()> {
    writer.write_all(text.as_bytes())?;
    if !text.ends_with('\n') {
        writer.write_all(b"\n")?;
    }
    writer.flush()
}

fn render_llms_value(root: &Command) -> Value {
    let mut commands = Vec::new();
    let name = root.get_name();
    commands.push(json!({
        "command": name,
        "description": root.get_about().map_or_else(String::new, ToString::to_string),
    }));
    collect_command_values(root, name, 1, &mut commands);

    json!({
        "name": name,
        "version": root.get_version(),
        "description": root.get_about().map(ToString::to_string),
        "commands": commands,
    })
}

fn collect_command_values(cmd: &Command, prefix: &str, depth: usize, out: &mut Vec<Value>) {
    if depth > MAX_DEPTH {
        return;
    }

    for sub in cmd.get_subcommands() {
        if sub.is_hide_set() || sub.get_name() == "help" {
            continue;
        }
        let full = format!("{prefix} {}", sub.get_name());
        out.push(json!({
            "command": full,
            "description": sub.get_about().map_or_else(String::new, ToString::to_string),
        }));
        collect_command_values(sub, &full, depth + 1, out);
    }
}

fn render_llms_full_value(root: &Command) -> Value {
    let mut paths: Vec<Vec<String>> = vec![Vec::new()];
    collect_subcommand_paths(root, &[], 1, &mut paths);

    let schemas: Vec<Value> = paths
        .iter()
        .map(|path| {
            let refs: Vec<&str> = path.iter().map(String::as_str).collect();
            render_schema_from_built(root, &refs)
        })
        .collect();

    json!({
        "name": root.get_name(),
        "version": root.get_version(),
        "description": root.get_about().map(ToString::to_string),
        "commands": schemas,
    })
}

fn collect_subcommand_paths(
    cmd: &Command,
    prefix: &[String],
    depth: usize,
    out: &mut Vec<Vec<String>>,
) {
    if depth > MAX_DEPTH {
        return;
    }

    for sub in cmd.get_subcommands() {
        if sub.is_hide_set() || sub.get_name() == "help" {
            continue;
        }
        let mut path = prefix.to_vec();
        path.push(sub.get_name().to_owned());
        out.push(path.clone());
        collect_subcommand_paths(sub, &path, depth + 1, out);
    }
}

/// Render a compact `--llms` Markdown command table with pointers to `--llms-full` and `--schema`.
pub fn render_llms(cmd: &Command) -> String {
    render_llms_owned(cmd.clone())
}

fn render_llms_owned(mut root: Command) -> String {
    root.build();

    let mut out = String::new();
    let name = root.get_name().to_owned();
    if let Some(version) = root.get_version() {
        let _ = writeln!(out, "# {name} v{version}");
    } else {
        let _ = writeln!(out, "# {name}");
    }

    if let Some(about) = root.get_about() {
        let _ = writeln!(out, "\n{about}");
    }

    let mut table = MarkdownTable::new(["Command", "Description"]);
    let root_about = root
        .get_about()
        .map_or_else(|| "-".to_owned(), ToString::to_string);
    table.push_row([format!("`{name}`"), root_about]);

    collect_command_rows(&root, &name, 1, &mut table);

    out.push('\n');
    out.push_str(&table.render());
    let _ = writeln!(
        out,
        "\nRun `{name} --llms-full` for full argument, option, and environment tables."
    );
    let _ = writeln!(
        out,
        "Run `{name} [command] --schema` for the JSON Schema of a specific command."
    );
    out
}

fn collect_command_rows(cmd: &Command, prefix: &str, depth: usize, table: &mut MarkdownTable) {
    if depth > MAX_DEPTH {
        return;
    }

    for sub in cmd.get_subcommands() {
        if sub.is_hide_set() || sub.get_name() == "help" {
            continue;
        }
        let full = format!("{prefix} {}", sub.get_name());
        let about = sub
            .get_about()
            .map_or_else(|| "-".to_owned(), ToString::to_string);
        table.push_row([format!("`{full}`"), about]);
        collect_command_rows(sub, &full, depth + 1, table);
    }
}

/// Render a full `--llms-full` Markdown manifest with per-command argument, option, and env tables.
pub fn render_llms_full(cmd: &Command) -> String {
    render_llms_full_owned(cmd.clone())
}

fn render_llms_full_owned(mut root: Command) -> String {
    root.build();

    let mut out = String::new();
    let name = root.get_name().to_owned();
    if let Some(version) = root.get_version() {
        let _ = writeln!(out, "# {name} v{version}");
    } else {
        let _ = writeln!(out, "# {name}");
    }

    if let Some(about) = root.get_about() {
        let _ = writeln!(out, "\n{about}");
    }

    render_command_details(&mut root, &mut out);

    let subcommands: Vec<Command> = root
        .get_subcommands()
        .filter(|sub| !sub.is_hide_set() && sub.get_name() != "help")
        .cloned()
        .collect();

    if !subcommands.is_empty() {
        out.push_str("\n## Commands\n");
        for mut sub in subcommands {
            render_subcommand_full(&mut sub, &name, 3, 1, &mut out);
        }
    }

    out
}

fn render_subcommand_full(
    cmd: &mut Command,
    parent_path: &str,
    heading_level: usize,
    depth: usize,
    out: &mut String,
) {
    if depth > MAX_DEPTH {
        return;
    }

    let full_path = format!("{parent_path} {}", cmd.get_name());
    let hashes = "#".repeat(heading_level.min(6));
    let _ = writeln!(out, "\n{hashes} `{full_path}`");

    if let Some(about) = cmd.get_about() {
        let _ = writeln!(out, "\n{about}");
    }

    render_command_details(cmd, out);

    let children: Vec<Command> = cmd
        .get_subcommands()
        .filter(|sub| !sub.is_hide_set() && sub.get_name() != "help")
        .cloned()
        .collect();

    for mut child in children {
        render_subcommand_full(&mut child, &full_path, heading_level + 1, depth + 1, out);
    }
}

fn render_command_details(cmd: &mut Command, out: &mut String) {
    let usage = cmd.render_usage().to_string();
    let trimmed_usage = usage.strip_prefix("Usage: ").unwrap_or(&usage).trim();
    let _ = writeln!(out, "\n```text\n{trimmed_usage}\n```");

    let mut table = MarkdownTable::new(["Argument", "Value", "Default", "Env", "Description"]);
    let mut has_args = false;

    for arg in cmd.get_arguments() {
        if arg.is_hide_set() {
            continue;
        }
        has_args = true;
        table.push_row([
            format_arg_name(arg),
            format_arg_value(arg),
            format_arg_default(arg),
            format_arg_env(arg),
            format_arg_help(arg),
        ]);
    }

    if has_args {
        out.push('\n');
        out.push_str(&table.render());
    }
}

/// Render a JSON Schema document describing the active command's arguments, options, and env vars.
pub fn render_schema(cmd: &Command, subcommand_path: &[&str]) -> Value {
    render_schema_owned(cmd.clone(), subcommand_path)
}

fn render_schema_owned(mut root: Command, subcommand_path: &[&str]) -> Value {
    root.build();
    render_schema_from_built(&root, subcommand_path)
}

fn render_schema_from_built(root: &Command, subcommand_path: &[&str]) -> Value {
    let mut target = root;
    let mut resolved_path = vec![root.get_name().to_owned()];

    for segment in subcommand_path.iter().take(MAX_DEPTH) {
        if let Some(sub) = target.find_subcommand(segment) {
            target = sub;
            resolved_path.push(sub.get_name().to_owned());
        } else {
            break;
        }
    }

    let mut args_props = Map::new();
    let mut args_required = Vec::new();
    let mut opts_props = Map::new();
    let mut opts_required = Vec::new();
    let mut env_props = Map::new();

    for arg in target.get_arguments() {
        if arg.is_hide_set() {
            continue;
        }
        let id = arg.get_id().as_str().to_owned();
        let prop = arg_to_json_schema(arg);

        if arg.is_positional() {
            if arg.is_required_set() {
                args_required.push(Value::String(id.clone()));
            }
            args_props.insert(id, prop);
        } else {
            let key = arg.get_long().map_or_else(|| id.clone(), str::to_owned);
            if arg.is_required_set() {
                opts_required.push(Value::String(key.clone()));
            }
            opts_props.insert(key, prop);
        }

        if let Some(env_name) = arg.get_env() {
            let env_key = env_name.to_string_lossy().into_owned();
            let mut env_schema = Map::new();
            env_schema.insert("type".to_owned(), Value::String("string".to_owned()));
            if let Some(help) = arg.get_help().or_else(|| arg.get_long_help()) {
                env_schema.insert("description".to_owned(), Value::String(help.to_string()));
            }
            env_props.insert(env_key, Value::Object(env_schema));
        }
    }

    let description = target
        .get_about()
        .map_or_else(String::new, ToString::to_string);

    json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "title": resolved_path.join(" "),
        "description": description,
        "type": "object",
        "properties": {
            "args": {
                "type": "object",
                "properties": args_props,
                "required": args_required,
            },
            "options": {
                "type": "object",
                "properties": opts_props,
                "required": opts_required,
            },
            "env": {
                "type": "object",
                "properties": env_props,
            }
        }
    })
}

fn arg_to_json_schema(arg: &Arg) -> Value {
    let mut schema = Map::new();

    match arg.get_action() {
        ArgAction::SetTrue | ArgAction::SetFalse => {
            schema.insert("type".to_owned(), Value::String("boolean".to_owned()));
        }
        ArgAction::Count => {
            schema.insert("type".to_owned(), Value::String("integer".to_owned()));
            schema.insert("minimum".to_owned(), Value::from(0));
        }
        action if action.takes_values() => {
            schema.insert("type".to_owned(), Value::String("string".to_owned()));
        }
        _ => {
            schema.insert("type".to_owned(), Value::String("boolean".to_owned()));
        }
    }

    if let Some(help) = arg.get_help().or_else(|| arg.get_long_help()) {
        schema.insert("description".to_owned(), Value::String(help.to_string()));
    }
    if let Some(short) = arg.get_short() {
        schema.insert("short".to_owned(), Value::String(format!("-{short}")));
    }
    if let Some(long) = arg.get_long() {
        schema.insert("long".to_owned(), Value::String(format!("--{long}")));
    }

    let defaults: Vec<String> = arg
        .get_default_values()
        .iter()
        .map(|val| val.to_string_lossy().into_owned())
        .collect();
    if let Some(first) = defaults.first() {
        let default_val = match arg.get_action() {
            ArgAction::SetTrue | ArgAction::SetFalse => match first.parse::<bool>() {
                Ok(flag) => Value::Bool(flag),
                Err(_) => Value::String(first.clone()),
            },
            ArgAction::Count => match first.parse::<u64>() {
                Ok(num) => Value::from(num),
                Err(_) => Value::String(first.clone()),
            },
            _ => Value::String(first.clone()),
        };
        schema.insert("default".to_owned(), default_val);
    }

    let possible: Vec<Value> = arg
        .get_possible_values()
        .into_iter()
        .filter(|val| !val.is_hide_set())
        .map(|val| Value::String(val.get_name().to_owned()))
        .collect();
    if !possible.is_empty() {
        schema.insert("enum".to_owned(), Value::Array(possible));
    }

    Value::Object(schema)
}

fn format_arg_name(arg: &Arg) -> String {
    if arg.is_positional() {
        let label = arg.get_id().as_str().to_ascii_uppercase();
        return if arg.is_required_set() {
            format!("`<{label}>`")
        } else {
            format!("`[{label}]`")
        };
    }

    let mut parts = Vec::new();
    if let Some(short) = arg.get_short() {
        parts.push(format!("`-{short}`"));
    }
    if let Some(long) = arg.get_long() {
        parts.push(format!("`--{long}`"));
    }
    if parts.is_empty() {
        format!("`{}`", arg.get_id().as_str())
    } else {
        parts.join(", ")
    }
}

fn format_arg_value(arg: &Arg) -> String {
    if !arg.get_action().takes_values() {
        return "-".to_owned();
    }

    let names: Vec<&str> = arg
        .get_value_names()
        .map_or_default(|vals| vals.iter().map(clap::builder::Str::as_str).collect());

    let value = if names.is_empty() {
        arg.get_id().as_str().to_ascii_uppercase()
    } else {
        names.join(" ")
    };

    if arg.is_required_set() {
        format!("`{value}` (required)")
    } else {
        format!("`{value}`")
    }
}

fn format_arg_default(arg: &Arg) -> String {
    let defaults: Vec<String> = arg
        .get_default_values()
        .iter()
        .map(|val| format!("`{}`", val.to_string_lossy()))
        .collect();
    if defaults.is_empty() {
        "-".to_owned()
    } else {
        defaults.join(", ")
    }
}

fn format_arg_env(arg: &Arg) -> String {
    arg.get_env().map_or_else(
        || "-".to_owned(),
        |env| format!("`{}`", env.to_string_lossy()),
    )
}

fn format_arg_help(arg: &Arg) -> String {
    arg.get_help()
        .or_else(|| arg.get_long_help())
        .map_or_else(|| "-".to_owned(), ToString::to_string)
}

#[cfg(test)]
mod tests {
    use clap::{ArgAction, CommandFactory, Parser, Subcommand};

    use crate::SquelchArgs;

    use super::{render_discovery_from_iter, render_llms, render_llms_full, render_schema};

    #[derive(Debug, Parser)]
    #[command(
        name = "sitecheck",
        version = "2.1.0",
        about = "Inspect websites for performance and hygiene."
    )]
    struct DemoCli {
        #[command(flatten)]
        squelch: SquelchArgs,

        #[command(subcommand)]
        command: Option<DemoCommand>,
    }

    #[derive(Debug, Parser)]
    #[command(
        name = "strictcli",
        version = "1.0.0",
        about = "CLI with required subcommand and positional arg."
    )]
    struct StrictCli {
        #[command(flatten)]
        squelch: SquelchArgs,

        #[command(subcommand)]
        command: DemoCommand,
    }

    #[derive(Debug, Subcommand)]
    enum DemoCommand {
        /// Audit one URL.
        Audit {
            /// Target URL to inspect.
            url: String,

            /// Maximum crawl depth.
            #[arg(short = 'd', long, default_value_t = 3, env = "SITECHECK_DEPTH")]
            depth: usize,

            /// Increase verbosity.
            #[arg(short = 'v', long, action = ArgAction::Count)]
            verbose: u8,

            /// Disable cache lookups.
            #[arg(long, action = ArgAction::SetFalse)]
            cache: bool,
        },
    }

    #[test]
    fn renders_compact_llms_table_with_pointers() {
        let out = render_llms(&DemoCli::command());
        assert!(out.contains("# sitecheck v2.1.0"));
        assert!(out.contains("| Command | Description |"));
        assert!(out.contains("`sitecheck audit`"));
        assert!(out.contains("--llms-full"));
        assert!(out.contains("--schema"));
    }

    #[test]
    fn renders_full_llms_manifest_with_args_options_and_env() {
        let out = render_llms_full(&DemoCli::command());
        assert!(out.contains("### `sitecheck audit`"));
        assert!(out.contains("`<URL>`"));
        assert!(out.contains("`-d`, `--depth`"));
        assert!(out.contains("`3`"));
        assert!(out.contains("`SITECHECK_DEPTH`"));
    }

    #[test]
    fn renders_json_schema_for_subcommand() {
        let schema = render_schema(&DemoCli::command(), &["audit"]);
        assert_eq!(schema["title"], "sitecheck audit");
        assert_eq!(
            schema["properties"]["args"]["properties"]["url"]["type"],
            "string"
        );
        assert_eq!(schema["properties"]["args"]["required"][0], "url");
        assert_eq!(
            schema["properties"]["options"]["properties"]["depth"]["default"],
            "3"
        );
        assert_eq!(
            schema["properties"]["env"]["properties"]["SITECHECK_DEPTH"]["type"],
            "string"
        );

        let json_flag = &schema["properties"]["options"]["properties"]["json"];
        assert_eq!(json_flag["type"], "boolean");
        assert_eq!(json_flag["default"], serde_json::Value::Bool(false));

        let cache_flag = &schema["properties"]["options"]["properties"]["cache"];
        assert_eq!(cache_flag["type"], "boolean");
        assert_eq!(cache_flag["default"], serde_json::Value::Bool(true));

        let verbose_flag = &schema["properties"]["options"]["properties"]["verbose"];
        assert_eq!(verbose_flag["type"], "integer");
        assert_eq!(verbose_flag["minimum"], 0);
        assert_eq!(verbose_flag["default"], 0);
    }

    #[test]
    fn pre_parse_discovery_handles_required_subcommands_and_positionals() {
        let llms = render_discovery_from_iter::<StrictCli, _, _>(["strictcli", "--llms"]);
        assert!(llms.is_ok());
        assert!(
            llms.ok()
                .flatten()
                .is_some_and(|out| out.contains("# strictcli v1.0.0"))
        );

        let sub_schema =
            render_discovery_from_iter::<StrictCli, _, _>(["strictcli", "audit", "--schema"]);
        assert!(sub_schema.is_ok());
        if let Ok(Some(text)) = sub_schema {
            let val: Result<serde_json::Value, _> = serde_json::from_str(&text);
            assert!(val.is_ok());
            if let Ok(schema) = val {
                assert_eq!(schema["title"], "strictcli audit");
                assert_eq!(schema["properties"]["args"]["required"][0], "url");
            }
        }

        let yaml_schema = render_discovery_from_iter::<StrictCli, _, _>([
            "strictcli",
            "audit",
            "--schema",
            "--llms-format",
            "yaml",
        ]);
        assert!(yaml_schema.is_ok());
        assert!(
            yaml_schema
                .ok()
                .flatten()
                .is_some_and(|out| out.contains("title: strictcli audit"))
        );

        let none = render_discovery_from_iter::<StrictCli, _, _>([
            "strictcli",
            "audit",
            "https://example.com",
        ]);
        assert_eq!(none.ok(), Some(None));

        let after_dd =
            render_discovery_from_iter::<StrictCli, _, _>(["strictcli", "audit", "--", "--schema"]);
        assert_eq!(after_dd.ok(), Some(None));

        let bad_fmt = render_discovery_from_iter::<StrictCli, _, _>([
            "strictcli",
            "--llms",
            "--llms-format",
            "bogus",
        ]);
        assert!(bad_fmt.is_err());
    }

    #[test]
    fn pre_parse_discovery_handles_aliases_and_short_flag_clusters() {
        #[derive(Debug, Parser)]
        #[command(name = "aliascli", version = "1.0.0")]
        struct AliasCli {
            #[arg(short = 'v', long = "verbose", action = ArgAction::Count)]
            verbose: u8,

            #[arg(
                short = 'o',
                short_alias = 'O',
                long = "output",
                alias = "out",
                value_name = "FILE"
            )]
            output: Option<String>,
        }

        assert_eq!(
            render_discovery_from_iter::<AliasCli, _, _>(["aliascli", "--out", "--schema"]).ok(),
            Some(None)
        );
        assert_eq!(
            render_discovery_from_iter::<AliasCli, _, _>(["aliascli", "-O", "--schema"]).ok(),
            Some(None)
        );
        assert_eq!(
            render_discovery_from_iter::<AliasCli, _, _>(["aliascli", "-vo", "--schema"]).ok(),
            Some(None)
        );
        assert_eq!(
            render_discovery_from_iter::<AliasCli, _, _>(["aliascli", "-vO", "--schema"]).ok(),
            Some(None)
        );
        assert_eq!(
            render_discovery_from_iter::<AliasCli, _, _>(["aliascli", "-o--schema"]).ok(),
            Some(None)
        );

        let inline_then_schema =
            render_discovery_from_iter::<AliasCli, _, _>(["aliascli", "-vofoo", "--schema"]);
        assert!(inline_then_schema.is_ok());
        assert!(
            inline_then_schema
                .ok()
                .flatten()
                .is_some_and(|out| out.contains("\"title\": \"aliascli\""))
        );
    }
}
