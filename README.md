# squelch

Cut the static out of CLI output. `squelch` adds TTY-aware TOON/JSON formatting and `--llms`/`--schema` discovery to any `clap` and `serde` CLI.

## Quick Start

Add `squelch` alongside `clap` and `serde` in `Cargo.toml`:

```toml
[dependencies]
clap = { version = "4", features = ["derive"] }
serde = { version = "1", features = ["derive"] }
squelch = "0.2"
```

Flatten `SquelchArgs` into your `clap::Parser` struct, then call `squelch::parse` and `Squelch::new`:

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
    let greeting = Greeting {
        message: format!("Hello, {}!", cli.name),
        name: cli.name,
    };
    Squelch::new(&cli.squelch).finish(Ok(greeting), |g| g.message.clone())
}
```

One binary serves terminals, pipes, and agents:

```sh
$ echo-demo world
Hello, world!

$ echo-demo world | cat
name: world
message: "Hello, world!"

$ echo-demo world --json
{
  "name": "world",
  "message": "Hello, world!"
}

$ echo-demo --llms
# echo-demo
...
```

## Flags

| Flag | Purpose |
| :--- | :--- |
| `--format <FMT>` | Output format: `toon` or `json` (defaults to `toon` when piped). |
| `--json` | Shorthand for `--format json`. |
| `--llms` | Print a Markdown command table from `clap::Command` and exit. |
| `--schema` | Print JSON Schema for the active command and exit. |

## Design Guarantees

- **3 dependencies only**: `clap`, `serde`, and `serde_json`.
- **Zero unsafe code**: `#![forbid(unsafe_code)]`, `unwrap_used = "deny"`, and `expect_used = "deny"`.
- **Zero async runtime**: No `tokio`, no network calls, and no global state.

## License

Dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE).
