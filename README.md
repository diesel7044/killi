# killi

killi is a small terminal coding agent in Rust: one native binary that reads and writes code in your project, runs commands, and talks to any OpenAI-, Anthropic- or Responses-compatible model. It also has subagents and swarms, plan mode, MCP servers, skills, hooks, undo, Pair mode, an advisor, goals and Skydive voice control on Mac.

This copy is [killi](https://github.com/timwuhaotian/killi) 0.15.3 with our changes on top, and with no hard-coded limits: every limit and timeout is a key in the `[limits]` table of `~/.killi/config.toml`, and a missing key or 0 means no limit. Our build is `0.15.3.1`, so it never checks for updates and `killi update` installs nothing.

## What it does

- Works in your terminal beside you, or alone on one task: it reads files, edits them, searches, runs bash, fetches web pages, and asks before what it may not do.
- Hands independent parts of a task to subagents, in parallel when the task has many.
- Keeps long sessions cheap: the prompt and tool list never change mid-session, and history is only appended, so most input tokens come from the provider's prompt cache.
- Fits a model to the job: providers and models are set in `~/.killi/config.toml`, and each kind of helper (search, review, planning) can have its own list.
- Works by default in `~/Documents`, the folder that syncs with iCloud: a loose start (the home folder, `/`, or killi's own folder) moves there, and a new task that leaves files gets a project of its own there, kept by `STANDARD.md`. `[work] folder` in the config changes the folder, and an empty string switches it off.

## Install

There are no ready-made files here. Build killi from the source (Rust 1.94 or later) and put it in your PATH:

```sh
cargo build --release
mkdir -p ~/.local/bin && cp tmp/target/release/killi ~/.local/bin/
```

Then run `killi init` to write `~/.killi/config.toml` and add your API keys.

## Install with an agent

Give this to any coding agent:

```
Install killi from https://github.com/diesel7044/killi on this machine.
1. Check that git and Rust 1.94 or later are there (rustc --version); if not, install them the usual way for this system.
2. Clone the repository, run `cargo build --release` in it, and copy tmp/target/release/killi to ~/.local/bin. Make sure that folder is in my PATH.
3. Run `killi --version`, then `killi init`, which writes ~/.killi/config.toml.
4. Ask me which model provider I use, and put it with my key into the config. docs/REFERENCE.md says how. Never print the key.
5. Prove that it works: killi -p "Say hello" --json </dev/null must end with "stop_reason": "completed". Tell me the version and the model.
```

## For agents

killi is a coding agent for the terminal: one binary that reads and writes files, runs commands and talks to OpenAI-, Anthropic- and Responses-compatible models. Another agent can drive it:

- One task without a screen: `killi -p "TASK" -m PROVIDER/MODEL --json </dev/null`. In the answer, `stop_reason` is `completed` when it ran to its end, `error` is null, `final_text` is the result and `session_log` the full record.
- Sessions that run on the machine: `killi sessions`, `killi ask PID "QUESTION"`, `killi tell PID "MESSAGE"`, `killi send PID "TASK"`.
- Settings: `~/.killi/config.toml`. Routes (`[routes.NAME]`, `/route`) decide which model a worker gets.
- Everything else: `docs/REFERENCE.md`; for work on the code itself: `AGENTS.md`.

## Use

```sh
killi                     # start in the current folder
killi -p "fix the failing test"   # one task, no interaction, the answer on stdout
```

Type `/` for the command menu, `/help <command>` for one command, and `/help` for the whole list. `killi --help` shows the flags. `~/.killi/config.toml` holds providers, models and limits; `AGENTS.md` files in a project give the agent its rules. The long manual is `docs/REFERENCE.md`.

## In this folder

| Folder | What is here |
| --- | --- |
| `src/` | The Rust code of killi. |
| `docs/` | Documentation: the long reference, decisions. |
| `scripts/` | Build, test, and install scripts. |
| `tests/` | Rust integration tests and the capability tasks. |


## Contact

mike@tolok.us
