//! CLI discovery (`--llms` and `--schema`) from `clap::Command`.

use std::ffi::OsString;
use std::fmt::Write as _;
use std::io;

use clap::{Arg, ArgAction, Command, CommandFactory};
use serde_json::{Map, Value, json};

use crate::error::SquelchError;
use crate::format::format_json;

/// Maximum subcommand recursion depth during introspection.
pub const MAX_DEPTH: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DiscoveryMode {
    Llms,
    Schema,
}

/// Inspect process arguments before `Cli::parse()` and handle `--llms` or `--schema`
/// even when required subcommands or positional arguments are omitted.
pub(crate) fn maybe_handle_discovery<C: CommandFactory>() -> Result<bool, SquelchError> {
    let Some(rendered) = render_discovery_from_iter::<C, _, _>(std::env::args_os()) else {
        return Ok(false);
    };
    let mut stdout = io::stdout().lock();
    write_output(&mut stdout, &rendered).map_err(|err| SquelchError::io(err.to_string()))?;
    Ok(true)
}

fn render_discovery_from_iter<C, I, T>(args: I) -> Option<String>
where
    C: CommandFactory,
    I: IntoIterator<Item = T>,
    T: Into<OsString>,
{
    let mut root = C::command();
    root.build();

    let (mode, subcommand_path) = parse_discovery_args(&root, args)?;
    let path_refs: Vec<&str> = subcommand_path.iter().map(String::as_str).collect();

    let rendered = match mode {
        DiscoveryMode::Llms => render_llms_owned(root),
        DiscoveryMode::Schema => format_json(&render_schema_owned(root, &path_refs)),
    };
    Some(rendered)
}

fn parse_discovery_args<I, T>(root: &Command, args: I) -> Option<(DiscoveryMode, Vec<String>)>
where
    I: IntoIterator<Item = T>,
    T: Into<OsString>,
{
    let mut iter = args.into_iter().map(Into::into);
    let _ = iter.next(); // Skip binary name (argv[0]).

    let mut mode: Option<DiscoveryMode> = None;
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
            "--llms" if mode.is_none() => mode = Some(DiscoveryMode::Llms),
            "--llms" => {}
            _ => {
                if let Some(long_flag) = token.strip_prefix("--") {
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

    mode.map(|active| (active, subcommand_path))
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

fn write_output(writer: &mut impl io::Write, text: &str) -> io::Result<()> {
    writer.write_all(text.as_bytes())?;
    if !text.ends_with('\n') {
        writer.write_all(b"\n")?;
    }
    writer.flush()
}

/// Render a compact `--llms` Markdown command table with a pointer to `--schema`.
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

    out.push_str("\n| Command | Description |\n| --- | --- |\n");
    let root_about = root
        .get_about()
        .map_or_else(|| "-".to_owned(), ToString::to_string);
    let _ = writeln!(
        out,
        "| `{}` | {} |",
        escape_md_cell(&name),
        escape_md_cell(&root_about)
    );

    collect_command_rows(&root, &name, 1, &mut out);

    let _ = writeln!(
        out,
        "\nRun `{name} [command] --schema` for the JSON Schema of a specific command."
    );
    out
}

fn collect_command_rows(cmd: &Command, prefix: &str, depth: usize, out: &mut String) {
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
        let _ = writeln!(
            out,
            "| `{}` | {} |",
            escape_md_cell(&full),
            escape_md_cell(&about)
        );
        collect_command_rows(sub, &full, depth + 1, out);
    }
}

fn escape_md_cell(raw: &str) -> String {
    raw.replace('\\', "\\\\")
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\n', "<br>")
        .replace('|', "\\|")
}

/// Render a JSON Schema document describing the active command's arguments, options, and env vars.
pub fn render_schema(cmd: &Command, subcommand_path: &[&str]) -> Value {
    render_schema_owned(cmd.clone(), subcommand_path)
}

fn render_schema_owned(mut root: Command, subcommand_path: &[&str]) -> Value {
    root.build();

    let mut target = &root;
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

    if let Some(first) = arg.get_default_values().first() {
        let raw = first.to_string_lossy().into_owned();
        let default_val = match arg.get_action() {
            ArgAction::SetTrue | ArgAction::SetFalse => raw
                .parse::<bool>()
                .map_or_else(|_| Value::String(raw), Value::Bool),
            ArgAction::Count => raw
                .parse::<u64>()
                .map_or_else(|_| Value::String(raw), Value::from),
            _ => Value::String(raw),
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

#[cfg(test)]
mod tests {
    use clap::{ArgAction, CommandFactory, Parser, Subcommand};

    use crate::SquelchArgs;

    use super::{render_discovery_from_iter, render_llms, render_schema};

    #[derive(Debug, Parser)]
    #[command(
        name = "demo",
        version = "2.1.0",
        about = "Inspect targets for diagnostics."
    )]
    struct DemoCli {
        #[command(flatten)]
        squelch: SquelchArgs,

        #[command(subcommand)]
        command: DemoCommand,
    }

    #[derive(Debug, Subcommand)]
    enum DemoCommand {
        /// Check one target URL.
        Check {
            /// Target URL to inspect.
            url: String,

            /// Maximum crawl depth.
            #[arg(short = 'd', long, default_value_t = 3, env = "DEMO_DEPTH")]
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
    fn renders_llms_table_and_subcommand_schema() {
        let llms = render_llms(&DemoCli::command());
        assert!(llms.contains("# demo v2.1.0"));
        assert!(llms.contains("| Command | Description |"));
        assert!(llms.contains("`demo check`"));
        assert!(llms.contains("--schema"));

        let schema = render_schema(&DemoCli::command(), &["check"]);
        assert_eq!(schema["title"], "demo check");
        assert_eq!(schema["properties"]["args"]["required"][0], "url");
        assert_eq!(
            schema["properties"]["options"]["properties"]["depth"]["default"],
            "3"
        );
        assert_eq!(
            schema["properties"]["env"]["properties"]["DEMO_DEPTH"]["type"],
            "string"
        );
        assert_eq!(
            schema["properties"]["options"]["properties"]["cache"]["default"],
            serde_json::Value::Bool(true)
        );
        assert_eq!(
            schema["properties"]["options"]["properties"]["verbose"]["default"],
            0
        );
    }

    #[test]
    fn pre_parse_discovery_handles_required_subcommands_and_flags() {
        let llms = render_discovery_from_iter::<DemoCli, _, _>(["demo", "--llms"]);
        assert!(llms.is_some_and(|out| out.contains("# demo v2.1.0")));

        let sub_schema = render_discovery_from_iter::<DemoCli, _, _>(["demo", "check", "--schema"]);
        assert!(sub_schema.is_some_and(|out| out.contains("\"title\": \"demo check\"")));

        assert_eq!(
            render_discovery_from_iter::<DemoCli, _, _>(["demo", "check", "https://example.com"]),
            None
        );
        assert_eq!(
            render_discovery_from_iter::<DemoCli, _, _>(["demo", "check", "--", "--schema"]),
            None
        );
    }

    #[test]
    fn pre_parse_discovery_handles_aliases_and_short_flag_clusters() {
        #[derive(Debug, Parser)]
        #[command(name = "aliascli", version = "1.0.0")]
        struct AliasCli {
            #[arg(short = 'v', long = "verbose", action = ArgAction::Count)]
            verbose: u8,

            #[arg(short = 'o', short_alias = 'O', long = "output", alias = "out")]
            output: Option<String>,
        }

        assert_eq!(
            render_discovery_from_iter::<AliasCli, _, _>(["aliascli", "--out", "--schema"]),
            None
        );
        assert_eq!(
            render_discovery_from_iter::<AliasCli, _, _>(["aliascli", "-vO", "--schema"]),
            None
        );
        assert_eq!(
            render_discovery_from_iter::<AliasCli, _, _>(["aliascli", "-o--schema"]),
            None
        );

        let inline_then_schema =
            render_discovery_from_iter::<AliasCli, _, _>(["aliascli", "-vofoo", "--schema"]);
        assert!(inline_then_schema.is_some_and(|out| out.contains("\"title\": \"aliascli\"")));
    }
}
