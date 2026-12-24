pub(in crate::tui) fn details(name: &str) -> Option<String> {
    let text = match name {
        "provider" => Some(PROVIDER),
        "settings" => Some(SETTINGS),
        "status" => Some(STATUS),
        "model" => Some(MODEL),
        "backup-model" => Some(BACKUP_MODEL),
        "advisor" => Some(ADVISOR),
        "route" => Some(ROUTE),
        "mcp" => Some(MCP),
        "skydive" => Some(SKYDIVE),
        "image" => Some(IMAGE),
        "music" => Some(MUSIC),
        "web-search-config" => Some(WEB_SEARCH_CONFIG),
        "effort" => Some(EFFORT),
        "until-done" => Some(UNTIL_DONE),
        "theme" => Some(THEME),
        "new" => Some(NEW),
        "resume" => Some(RESUME),
        "btw" => Some(BTW),
        "schedule" => Some(SCHEDULE),
        "compact" => Some(COMPACT),
        "recap" => Some(RECAP),
        "undo" => Some(UNDO),
        "plan" => Some(PLAN),
        "swarm" => Some(SWARM),
        "mode" => Some(MODE),
        "verbosity" => Some(VERBOSITY),
        "pair" => Some(PAIR),
        "goal" => Some(GOAL),
        "usage" => Some(USAGE),
        "session" => Some(SESSION),
        "sessions" => Some(SESSIONS),
        "later" => Some(LATER),
        "memory" => Some(MEMORY),
        "prune" => Some(PRUNE),
        "reload" => Some(RELOAD),
        "help" => Some(HELP),
        "exit" => Some(EXIT),
        _ => None,
    }?;
    Some(text.replace(
        "~/.killi",
        &crate::config::place::display(&crate::config::killi_home()),
    ))
}

const PROVIDER: &str = "\
Adds a provider from a pasted key, or manages the extra keys of one already configured.
The key is read unseen and never shown or logged. Several keys on one provider fail over on a
rate limit, spent quota or a rejected key; key_pick = \"failover\" stays on a key until it fails,
and \"rotate\" takes the next key for every request, which breaks the provider's prompt cache.
Forms:
  /provider                        Pick one of the presets and answer its key question.
  /provider <name>                 Add or repair that preset; keep fields it does not own.
  /provider custom                 Ask for a name, protocol, endpoint and key for a new provider.
  /provider <name> key             Paste one more key; it joins api_keys.
  /provider <name> keys            Number the keys and show which works, rests until or is wrong.
  /provider <name> key remove <n>  Remove api_keys entry number n.
A model alias can pin one key with a 1-based #N suffix, as provider/model#2.
Saved: ~/.killi/config.toml -> [providers.<name>] (api_key, api_keys, key_pick) and [models].
Examples:
  /provider opencode-go
  /provider anthropic keys";

const SETTINGS: &str = "\
Opens one screen for every model setting, without editing config.toml.
Pages: 1 Models (providers, then their models, with a filter), 2 All models,
3 Work and workers. Each row shows the value in use and, dim, where it comes
from: default, set by you, reported by the model, or learned from a refusal.
Enter edits a number (120000, 120k, 0.5M); an empty entry returns to the
default, and a wrong or too large number states the allowed range and keeps
the old value. On page 3 the Work folder row takes a path, `off` to switch
it off, or nothing for the default ~/Documents. Tab or 1-3 switches pages;
Esc steps back; p opens /provider and r opens /route. Model and worker
changes take effect at once; the work folder applies to new sessions.
The bash commands, MCP servers and hooks of a project get its tmp/ as
TMPDIR (iCloud skips it); before a turn answers it cleans up what it
opened itself, never what the user or another agent opened.
Saved: ~/.killi/config.toml -> [models.\"NAME\"], [compaction], [agent] and [work].
Examples:
  /settings
  /help settings";

const STATUS: &str = "\
Shows the current model's window, compaction point, thinking level with its
ceiling, reply limit, and the name and live session count of its key.
Example:
  /status";

const MODEL: &str = "\
Switches this session's model without a new session. The alias must already be in the config
and have a usable key. Bare /model opens a picker; an unknown alias is reported.
Forms:
  /model                       Open the picker of configured models.
  /model <alias>               Use that model from the next message on.
An alias may pin one of its provider's keys with a 1-based #N suffix: provider/model#2.
Saved: the last pick goes to ~/.killi/last-model.json for later sessions. The effort is kept
as default_effort under [models.\"<alias>\"] in ~/.killi/config.toml by /effort.
Examples:
  /model
  /model provider/model";

const BACKUP_MODEL: &str = "\
Sets the model a session falls back to when its own keeps hitting 429 rate limits.
Bare /backup-model opens a picker; none drops the fallback.
Forms:
  /backup-model                Pick a backup model from the configured ones.
  /backup-model <alias>        Use that alias as the fallback at once.
  /backup-model none           Drop the fallback.
Saved: ~/.killi/config.toml -> backup_model. This command applies at once here and in new
sessions; a hand edit of the key takes the next killi start.
Examples:
  /backup-model provider/fast
  /backup-model none";

const ROUTE: &str = "\
Routes name which models a worker may use, and what each route is for. A route has a name,
a one-line purpose (what the main model reads when it chooses), a list of models, optional
fallbacks tried after them (one spare is written as a string, several as a list), and an
optional thinking level. All fallback entries are tried in order, also when several name the
same model on other providers or pin other keys (provider/model#1, provider/model#2):
neighbouring entries take turns at being first, a failed pinned entry rests only that key's
entry, and a 404 or 410 moves to the next entry. With no routes, the main model does every
task itself. The list can import old agent entries; removing a route also takes out an old
[delegation.agents.NAME] entry of the same name, so it is not offered again. Other old
entries stay untouched.
Forms:
  /route                       Open the list of routes, New route and Import old routes.
  /route <name>                Open that route's edit menu.
New route asks for a lower-case name (letters, digits and dashes), then its one-line purpose,
then providers, where Enter opens a provider's models: Space ticks, typing filters, Esc or
Back keeps the ticks and returns to the providers, so models of several providers can mix.
Choose Save when done. An existing route can change its purpose (saved at once), models,
model order, fallbacks, thinking level, switch off/on, or be removed after one question;
Esc on a question goes back to the menu and changes nothing.
On a model row, P marks or clears \"public only\": private data never goes to such a model.
Saved: ~/.killi/config.toml -> [routes.<name>] (purpose, models, spare, effort, off) and
[models.\"<alias>\"] public_only. Changes reach the running session: the next worker, also
during a turn, already uses them; names and purposes are noted at the end of this session's
history.
Examples:
  /route
  /route web-search";

const MCP: &str = "\
Turns an MCP server on or off, or restarts one so it can re-authenticate. Servers come from
~/.killi/mcp.json and the project's .mcp.json; native tools go to the model only for eager ones.
Bare /mcp opens the server list.
Forms:
  /mcp                         Pick a server to turn on or off.
  /mcp <server>                Toggle that server here and in new sessions.
  /mcp auth                    With servers configured, list them and ask which to re-authenticate.
  /mcp auth <server>           Re-authenticate a configured server; its tools come back fresh.
Saved: ~/.killi/mcp-off.json holds servers turned off; the source lists stay in mcp.json.
Examples:
  /mcp
  /mcp auth filesystem";

const IMAGE: &str = "\
Generates one image with the configured image service and writes it into the current folder.
The first use, or /image config, asks for the service's URL, model and key step by step (Esc
cancels) and applies the answers at once.
Forms:
  /image                       Ask for a prompt, then generate an image here.
  /image <prompt>              Generate from that prompt; set up the service first if needed.
  /image config                Redo the service setup.
Saved: ~/.killi/config.toml -> [image] (base_url, model, api_key or api_key_env, size).
Examples:
  /image a lighthouse at dawn
  /image config";

const MUSIC: &str = "\
Generates a piece of music with the configured service and writes it into the current folder.
The service is the one set under [image], or a provider that serves the endpoint; one song is
made at a time and opened on macOS when the session is interactive.
Forms:
  /music <prompt>              Generate a song from that prompt.
Saved: nothing in the config; the audio file lands in the working folder.
Examples:
  /music a quiet piano piece for a rainy evening";

const WEB_SEARCH_CONFIG: &str = "\
Chooses the web_search provider and, for SearXNG, its URL. Brave, Tavily, Keeenable and SearXNG
are offered; the picker asks for a key or an instance URL where needed. SearXNG can be started in
Docker (container killi-searxng, localhost only) when none answers on the port.
Forms:
  /web-search-config                       Open the picker for every setting.
  /web-search-config brave|tavily|keenable|searxng  Start that provider's setup.
Saved: ~/.killi/config.toml -> [search] (provider, url, api_key or api_key_env); applies at once.
Examples:
  /web-search-config
  /web-search-config searxng";

const EFFORT: &str = "\
Chooses the model's thinking level. The levels come from the model itself: on our local gateway
they are max (up to 20,000 tokens), xhigh, high, medium, low, minimal and off, each half of the
one above it; cloud models use their own levels. The ceiling is a limit, not a target, and is
counted apart from the reply. While a numbered level is thinking, Ctrl+G ends the thought and
asks for the answer now.
Forms:
  /effort                      Open the picker of levels for this model. /thinking also works.
  /effort <level>              Set a level the model supports.
Saved: ~/.killi/config.toml -> [models.\"<alias>\"].default_effort; a level given while the agent
works takes effect at the end of that turn.
Examples:
  /effort high
  /effort off";

const UNTIL_DONE: &str = "\
Keeps working on the current request until it is done, at any thinking level. It is a flag on
the session goal: with a goal set it switches on for it and sets a deadline of that many minutes
(0 = no deadline); with none it is armed, and the next request becomes the goal. The status line
shows the goal's text, state, deadline and whether it is until done.
Forms:
  /until-done                  Toggle it.
  /until-done <minutes>        On for up to that many minutes; 0 means no deadline.
  /until-done on|off           On with the default minutes, or off.
Saved: this session only.
Examples:
  /until-done
  /until-done 30";

const THEME: &str = "\
Switches the color theme. The picker previews each theme live before you choose one.
Forms:
  /theme                       Open the picker with a live preview of every theme.
  /theme <name>                Pick a named theme, or dark/light to pin the default look.
Saved: ~/.killi/config.toml -> [ui] theme; choosing the default removes the line.
Examples:
  /theme
  /theme iced-coffee";

const NEW: &str = "\
Starts a fresh session in this folder and keeps the old one saved for /resume. It stops running
tasks and waits if a goal stands (use /goal done or clear).
Forms:
  /new                         Start a fresh session. /clear is the same command.
Saved: nothing in the config; the old log stays in ~/.killi/sessions/<folder>/.
Examples:
  /new";

const RESUME: &str = "\
Opens a picker of earlier sessions in this folder and continues the chosen one. A goal or a
goal blocks the switch until it is finished.
Forms:
  /resume                      Pick a saved session to continue.
Saved: nothing in the config; logs live in ~/.killi/sessions/<folder>/.
Examples:
  /resume";

const BTW: &str = "\
Asks a side question, also while the agent works. The answer prints as a block and is never kept
in the conversation, so it does not add to the main session's context.
Forms:
  /btw <question>              Ask the session's model on the side.
Saved: this session only; neither question nor answer becomes part of the conversation.
Examples:
  /btw what does this error mean?";

const SCHEDULE: &str = "\
Repeats a task on a fixed interval while this session stays open. The model parses the interval
(1 minute to 7 days); the first run is one interval away, each later run one interval after the
last one ends. Tasks run one at a time only when the session is idle, the prompt is empty and no
picker is active. Missed ticks do not pile up; Esc skips a run.
Forms:
  /schedule                    List tasks with their ids, intervals and text.
  /schedule <interval> <task>  Add a task; at most 50 can be kept.
  /schedule cancel <id>        Remove one, with or without a leading #.
Saved: this session only; exiting or switching sessions clears the tasks, and /resume does not
restore them. Nothing runs after exit.
Examples:
  /schedule 30 mins check the build
  /schedule cancel 3";

const COMPACT: &str = "\
Summarizes the conversation to free context. A focus tells the model what to keep. The summary
replaces the older turns in this session's prompt.
Forms:
  /compact                     Compact, keeping what the model judges useful.
  /compact <focus>             Keep the named topic, files or decision in the summary.
Saved: this session only; the compacted session stays in its log.
Examples:
  /compact keep the auth changes and failing test";

const RECAP: &str = "\
Asks for a recap in 100 characters or fewer, printed as a side block with its token cost and not
kept in the conversation. One is also printed after each turn that used tools unless the config
turns the automatic one off.
Forms:
  /recap                       Ask for a recap now.
Saved: this session only; [ui] recap in ~/.killi/config.toml controls the automatic recap.
Examples:
  /recap";

const UNDO: &str = "\
Puts files back to how they were before the last turn, from this session's snapshot. It waits for
a running background subagent, and warns once if another session worked in the repository
since the turn began; a second /undo goes ahead.
Forms:
  /undo                        Restore the files touched by the last turn; repeat to confirm.
Saved: this session only; snapshots live in ~/.killi/snapshots/. The model is told what was
undone at its next step.
Examples:
  /undo";

const PLAN: &str = "\
Toggles plan mode: the agent researches and plans without writing until its plan is approved.
Shift+Tab does the same. An approved plan leaves plan mode on its own after the turn.
Forms:
  /plan                        Turn plan mode on or off.
Saved: ~/.killi/config.toml -> [agent] plan_mode. -p runs ignore it.
Examples:
  /plan";

const SWARM: &str = "\
Runs a task across many subagents with agent_swarm; delegation is always on. Any text is sent to
the model as a task, with @file paths expanded.
Forms:
  /swarm <task>                Send the task to a swarm of subagents.
  /swarm parallel <n>          Run n subagents per agent_swarm call (0 = default).
Saved: ~/.killi/config.toml -> [agent] swarm_parallel.
Examples:
  /swarm compare these two designs
  /swarm parallel 16";

const MODE: &str = "\
Chooses where the agent's helper calls run. focus runs them in the foreground and moves them to
the background when you send a message; orchestrate always runs them in the background while you
keep talking to the main agent.
Forms:
  /mode                        Open the picker of working modes.
  /mode focus|orchestrate      Set that mode.
Saved: ~/.killi/config.toml -> [agent] mode; picking focus removes the line.
Examples:
  /mode orchestrate";

const VERBOSITY: &str = "\
Chooses how long the model's replies run. ultra-concise uses the fewest words that keep the
meaning; normal is the default.
Forms:
  /verbosity                   Open the picker of reply lengths.
  /verbosity normal|ultra-concise  Set that reply length.
Saved: ~/.killi/config.toml -> [agent] verbosity.
Examples:
  /verbosity ultra-concise";

const GOAL: &str = "\
A long-running goal with states: working, resting, blocked and done. While the goal is
working, /exit, /new and /resume wait for it (a goal made from a request by /until-done never
does). The model hears a new or changed goal at its next step. /until-done is a flag on the
goal: with it the agent keeps going after an answer until it ends one with <done/>.
Forms:
  /goal                        Show the goal, its state and any deadline.
  /goal <text>                 Set or replace the goal.
  /goal edit <text>            Replace the goal text.
  /goal deadline <30m|2h|1d>   Set a deadline; /goal deadline off removes it.
  /goal pause [reason]         Rest: no goal checks and no automatic wakes.
  /goal resume                 Continue a resting or blocked goal.
  /goal done [reason]          Mark it done without clearing it.
  /goal clear [reason]         Clear it. /goal off is the same.
Saved: this session only; goals are not written to the config.
Examples:
  /goal fix the failing test and run the suite
  /goal deadline 2h
  /goal done";

const PAIR: &str = "\
Pair mode: a mentor model plans and reviews while an executor model does the work.
Forms:
  /pair                        Show the pair, or start setting one up.
  /pair mentor                 Choose the mentor model and its thinking level.
  /pair executor               Choose the executor model and its thinking level.
  /pair status                 Show what the pair is doing.
  /pair stop                   Stop the pair.
  /pair resume                 Continue the pair after a stop.
While a pair runs, a typed message goes to it as an interjection.
Saved: the chosen models are kept for this session.
Examples:
  /pair
  /pair status";

const ADVISOR: &str = "\
Sets the stronger model this session's model can ask for advice with the advisor tool.
Forms:
  /advisor                     Show the advisor and choose another.
  /advisor <alias>             Set the advisor model.
  /advisor off                 Turn the advisor off.
Saved: ~/.killi/config.toml -> advisor_model, for this and every new session.
Examples:
  /advisor
  /advisor off";

const SKYDIVE: &str = "\
Opens or closes the Skydive voice panel on macOS 14+ (needs a model that accepts images).
A small panel stays above every app and Space and listens. Say what you want and pause: each
sentence starts a turn, or steers the one that runs; the panel shows what it heard, what the agent
does and its reply. While it is open the agent opens apps, clicks and types in whatever window is
in front without asking before each action, except the terminal running killi. Its buttons mute,
stop the task and close; Esc twice within a second also stops the task. Closing it revokes access.
Forms:
  /skydive                     Open or close the panel; it also closes while the agent works.
  /skydive <language>          Listen in that language, for example zh-CN or en-US.
Saved: this session only; nothing is written to the config.
Examples:
  /skydive
  /skydive zh-CN";

const USAGE: &str = "\
Reports this session's requests, tool calls and input/output tokens, with the cache hit rate.
Forms:
  /usage                       Print the session totals. /cost is the same command.
Saved: nothing; the numbers come from this session only.
Examples:
  /usage";

const SESSION: &str = "\
Copies this session's id, log path, summary and prompts to the clipboard so another agent can read
the whole session from the log, and prints the same text in the terminal.
Forms:
  /session                     Copy the handoff. /share is the same command.
Saved: nothing; this session only.
Examples:
  /session";

const SESSIONS: &str = "\
Lists the other killi sessions running on this machine, this repository's first, with what each is
doing. The agent can ask one about its work or leave it a message with killi ask and killi tell.
Forms:
  /sessions                    Print the live session list.
Saved: nothing; [agent] peers = false in ~/.killi/config.toml hides this session from others.
Examples:
  /sessions";

const LATER: &str = "\
Lists what the agent noted for later in this folder, numbered as /later done N counts them. Notes
come from the agent's later tool when it sees a blocker or an improvement to make later.
Forms:
  /later                       Show the open items.
  /later done <n>              Cross one off.
Saved: ~/.killi/sessions/<folder>/later.md, not the config.
Examples:
  /later
  /later done 3";

const MEMORY: &str = "\
Lists what killi remembers about you in every project. The first entries go into every session's
prompt; the agent can also save or forget them and learn (learned) ones from your corrections.
Forms:
  /memory                      List memories with the numbers /memory forget N uses.
  /memory add <fact>           Save a fact. /remember <fact> does the same.
  /memory forget <n>           Remove one by number.
Saved: ~/.killi/memory.md, not the config; changes apply at once in every project.
Examples:
  /memory
  /remember prefers Rust and Bun";

const PRUNE: &str = "\
Deletes old session logs so only the newest few remain; this session is always kept. Bare /prune
opens a picker that shows what would go.
Forms:
  /prune                       Open the picker of sessions to prune.
  /prune <keep>                Keep that many newest sessions plus this one.
Saved: nothing in the config; logs under ~/.killi/sessions/<folder>/ are removed.
Examples:
  /prune
  /prune 20";

const RELOAD: &str = "\
Re-reads the system prompt ([prompt]), AGENTS.md files, skills and [search] in the current session
and redraws the banner. Models, MCP servers, tools and hooks still need a killi restart.
Forms:
  /reload                      Reload the prompt, instructions and skills now.
Saved: nothing; it reads ~/.killi/config.toml and the instruction and skill files.
Examples:
  /reload";

const HELP: &str = "\
Lists all commands and keys, with one line per command. A command name after /help prints that
command's detailed block instead; the leading slash on the name is optional.
Forms:
  /help                        List commands and keys.
  /help <command>              Show its details, forms, save location and examples.
  /h, /?                       The same list; /help thinking also finds an alias.
Saved: nothing; this session only.
Examples:
  /help
  /help agents";

const EXIT: &str = "\
Quits killi. A goal blocks quitting until /goal done or /goal clear; running background work opens
a picker so it can be stopped first.
Forms:
  /exit                        Quit. /quit and /q are the same command.
Saved: nothing; the session log and any goal stay for the next start.
Examples:
  /exit";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::commands::COMMANDS;

    #[test]
    fn every_command_has_short_ascii_details() {
        for command in COMMANDS {
            let body = details(command.name)
                .unwrap_or_else(|| panic!("no /help details for {}", command.name));
            assert!(body.is_ascii(), "{} has non-ASCII text", command.name);
            for line in body.lines() {
                assert!(
                    line.len() <= 100,
                    "{} has a line of {} chars: {line}",
                    command.name,
                    line.len()
                );
            }
        }
    }

    #[test]
    fn unknown_names_have_no_details() {
        assert!(details("no-such-command").is_none());
        assert!(details("").is_none());
    }
}
