# squelch

Cut the static out of CLI output. `squelch` is a pure-Rust shell I/O layer for `clap` and `serde` CLIs that gives any command-line tool TTY-aware TOON/JSON/Markdown formatting, dot-path filtering, token pagination, and `--llms`/`--schema` discovery.

## Quick Start

Add `squelch` to your `Cargo.toml` alongside `clap` and `serde`:

```toml
[dependencies]
clap = { version = "4", features = ["derive"] }
serde = { version = "1", features = ["derive"] }
squelch = "0.1"
```

Drop `SquelchArgs` into your `clap::Parser` struct and call `squelch::parse` and `finish`:

```rust
use std::process::ExitCode;
use clap::Parser;
use serde::Serialize;
use squelch::{Squelch, SquelchArgs};

#[derive(Parser)]
#[command(name = "echo-demo", version, about = "Greet someone.")]
struct Cli {
    name: String,
    #[command(flatten)]
    squelch: SquelchArgs,
}

#[derive(Serialize)]
struct Greeting {
    name: String,
    message: String,
}

fn main() -> ExitCode {
    let cli = squelch::parse::<Cli>();
    let greeting = Greeting { message: format!("Hello, {}!", cli.name), name: cli.name };
    Squelch::new(&cli.squelch, "echo-demo").finish(Ok(greeting), |g| g.message.clone())
}
```

One binary serves humans on a TTY, pipes, and agents:

```sh
$ echo-demo Sawyer
Hello, Sawyer!

$ echo-demo Sawyer | cat
name: Sawyer
message: "Hello, Sawyer!"

$ echo-demo Sawyer --json --filter-output name
{
  "name": "Sawyer"
}

$ echo-demo --llms
# echo-demo
...
```

## Flags

| Flag | Purpose |
| :--- | :--- |
| `--format <FMT>` | Output format: `toon`, `json`, `yaml`, `md`, `jsonl` (defaults to `toon` when piped). |
| `--json` / `--markdown` | Shorthands for `--format json` and `--format md`. |
| `--full-output` | Wrap output in `{ ok, data\|error, meta }` with command, duration, cursor, and CTAs. |
| `--filter-output <PATHS>` | Project dot-paths and array slices such as `items[0,5].name,summary.score`. |
| `--token-count` | Print the deterministic estimated token count instead of the payload. |
| `--token-limit <N>` / `--token-offset <N>` | Paginate output safely on UTF-8 character boundaries. |
| `--llms` / `--llms-full` / `--schema` | Emit Markdown manifests or JSON Schema directly from `clap::Command`. |
| `--llms-format <FMT>` | Format discovery output as `md`, `toon`, `json`, `yaml`, or `jsonl`. |

## Design Guarantees

- **3 dependencies only**: `clap`, `serde`, and `serde_json`.
- **Zero unsafe code**: `#![forbid(unsafe_code)]`, `unwrap_used = "deny"`, `expect_used = "deny"`.
- **Zero async runtime**: No `tokio`, no network calls, no hidden global state.

## License

Dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE).
