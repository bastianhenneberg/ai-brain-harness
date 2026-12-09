# AI Brain Harness

Connects a machine to an AI Brain instance, gives it that instance's tools
*and* control over this machine — and holds the conversation in a chat screen
of its own.

The command is `ai-brain-harness`, the entry point is `brain`.

> **Renamed on 15.10.2026.** Until then the command was `ai-brain-cli` (and
> before that `ai-brain-companion`). The installer keeps creating `ai-brain-cli`
> as a link until every machine has switched — a rename that breaks MCP
> entries, `brain`, scripts and the imkr plugin along the way costs more than a
> link that rides along for a while.
>
> Two things keep the old name on purpose:
>
> - **The storage folder** (`~/.config/ai-brain-cli`). It is invisible, and a
>   second data move on three machines would be risk without any gain.
>   `install.sh` writes into it *before* the program runs for the first time.
> - **The memory key** in AI Brain. The harness' entries live under it — on
>   15.10.2026 there were 139. Renaming it would orphan them, and that would
>   look like "the harness has no memory".
>
> `ai-brain-harness configure` rewrites the MCP entry to the new path **and
> clears away entries of earlier versions**. That is not a side detail: on
> two machines the entry still pointed to `ai-brain-companion` from August,
> and on a third to a stale copy under `/usr/local/bin`. Each entry looked
> right; only the path behind it was old.

You give a domain, confirm a short code once in the browser, done.
You never type credentials anywhere; they never pass through the clipboard.

## What a harness is — and what this one does differently

A *harness* is the layer between a language model and the world: it holds the
conversation, hands tools in, manages credentials and rights, and decides what
may run. A source-code study of eleven such systems splits them into six
parts — tool layer, credential management, rights system, loop control,
platform abstraction, runtime environment. That makes it possible to compare
systems that solve the same problem in different ways:

|  | Agent loop | Tools | Credentials | Rights | Machine access |
|---|---|---|---|---|---|
| **Pi** | its own, deliberately minimal (system prompt and tool definitions under 1000 tokens) | 8 built in, 4 on by default: `read`, `write`, `edit`, `bash`; plus `grep`, `find`, `ls` | get them yourself | can be added as an extension (rights grid, path protection, sandbox) | yes |
| **OpenClaw** | Pi as the core, a plugin ecosystem on top | one plugin with a manifest per integration — channels, model providers, storage, skills | per plugin | per plugin | yes |
| **Hermes** | its own | its own, built in (terminal, file, memory, cron job, TTS, vision …) | its own store under `~/.hermes` | none | yes, but `computer_use` only on macOS |
| **AI Brain Harness** | **its own *and* rented** — own loop for OpenAI-compatible and Anthropic, `claude`/`codex` still usable | **AI Brain's MCP tools *and* this machine's** | **AI Brain's register** | **AI Brain's user rights** | yes, the full machine |

### The difference in one sentence

The others bring their world along. This one inherits it.

Whatever is set up in AI Brain, the harness knows without a line of
integration code: servers with host, user, port and last state; credentials
across projects; model accounts; mail accounts; projects, tasks, bugs, memory,
wiki, vault. So a new capability is almost always a new tool **in AI Brain**,
not code here — there it helps every machine, every channel and every
connected product at once.

### The rights are the underrated part

The harness signs in via OAuth and **is** a person while doing so. If it runs
as Alice, it has exactly Alice's rights — no more. That answers the rights
question before it is asked: no second rights management, and a harness on an
employee's machine only reaches what she may see. Pi and Hermes have no such
layer; with OpenClaw it depends on each plugin.

### Two tool servers in the same hand

One turn of the chat screen has both at once:

```
            ┌─────────────────────────────┐
  brain ───▶│  Chat screen  (maske.rs)    │
            │  input · display            │
            └──────────┬──────────────────┘
                       │  per turn
            ┌──────────▼──────────────────┐
            │  Engine (rented)            │
            └─────┬───────────────┬───────┘
                  │               │
        ┌─────────▼──────┐  ┌─────▼──────────────┐
        │  ai-brain      │  │  rechner           │
        │  (mcp)         │  │  (computer-mcp)    │
        │                │  │                    │
        │  Servers       │  │  Services          │
        │  Credentials   │  │  Disks             │
        │  Tasks         │  │  Load · VRAM       │
        │  Memory        │  │  Commands          │
        │  Mail · Vault  │  │  Screen            │
        │  Privilege win.│  │  Windows · Keys    │
        └────────────────┘  └────────────────────┘
```

That was the split where things failed before: Hermes could do the machine,
but not our data. AI Brain's tools could do our data, but not the machine. And
a channel in its Docker container only ever reaches its own file system — the
harness runs **on** the machine.

### What is still missing

The **own loop**. Today the engine is called once per turn (`claude -p`), and
the session ID holds the conversation together. Interface, tools, history and
bookkeeping are ours; the computing is bought in. An own loop needs its own
model access — a cost decision that should not be made while building. So the
split sits in a single place (`maske.rs::motor_args`), so that it can be
swapped.

### Sources

Hermes was measured on a machine of our own (tool list, storage,
`unavailable_toolsets`). Pi and OpenClaw are backed by their public
documentation:

- [Pi: The Minimal Agent Within OpenClaw](https://lucumr.pocoo.org/2026/1/31/pi/)
- [Pi Agent Extensions: Change the Harness, Not Just the Prompt](https://www.aibuilderclub.com/blog/pi-agent-extensions-guide)
- [Agent runtime architecture · OpenClaw](https://docs.openclaw.ai/agent-runtime-architecture)
- [OpenClaw Architecture — Tools, Plugins, and Capability Boundaries](https://theagentstack.substack.com/p/openclaw-architecture-part-5-tools)
- [Harness Engineering: Anatomy, Architecture, and Evolution of Coding Agents — A Source-Code Study of Eleven Systems](https://arxiv.org/pdf/2609.00006)

## What happens

```
ai-brain-harness                         AI Brain
   |                                 |
   |-- read the profile ------------>|   /.well-known/ai-brain
   |<-- endpoints + client ID -------|
   |                                 |
   |-- start pairing --------------->|   /oauth/device/code
   |<-- code "WXYZ-1234" ------------|
   |                                 |
   |   You confirm in the browser    |   /oauth/device
   |                                 |
   |-- waits ----------------------->|
   |<-- access token ----------------|
   |                                 |
   |-- set up device --------------->|   /api/v1/companion/provision
   |<== its own device access =======|
```

In the end **this machine** has its own access that belongs to **you**. It
shows up under "My devices" and can be revoked there at any time.

Why one access per device and not a shared one: that way you can still tell
what happened on which machine. Time tracking shows the device name; the work
is credited to you.

## Install

### From your AI Brain instance (recommended)

```bash
curl -fsSL https://your-brain-domain.com/install.sh | sh
```

Every instance ships the CLI itself. The advantage: **the domain is already in
the command** — the script remembers it, and after that
`ai-brain-harness connect` without an argument is enough.

Without AI Brain the CLI is useless anyway, so the instance is its natural
home. Whoever runs AI Brain themselves does not have to send their people to
someone else's repository.

What an instance offers is listed at `https://your-domain.com/install.json`.

> **For operators:** The routes come with AI Brain, the programs do not — 8 MB
> of binaries do not belong in the repository. Run
> `php artisan companion:fetch` once on the instance, and from then on it
> supplies its own machines. Without internet access:
> `companion:fetch --von=/path/to/folder`. If nothing is ready for a platform,
> the script says so and points to the source code instead of installing a
> broken file.
>
> Since 10.11.2026 AI Brain's scheduler runs this command itself — nightly at
> 04:50. A new version is then on the machines the next morning, without
> anyone having to think of it. The price comes with it: whatever is in the
> latest release is then here too; a withdrawn release has to **be**
> withdrawn, not just "not fetched".
>
> **You can build it yourself — no GitHub Actions needed.** Linux directly
> with `cargo build --release`, Windows in a container:
>
> ```bash
> docker run --rm -v "$PWD":/src:ro -v /tmp/aus:/out -w /work rust:1-bookworm sh -c '
>   apt-get update -qq && apt-get install -y -qq gcc-mingw-w64-x86-64
>   rustup target add x86_64-pc-windows-gnu
>   cp -r /src/. /work/ && rm -rf /work/target
>   cargo build --release --target x86_64-pc-windows-gnu
>   cp target/x86_64-pc-windows-gnu/release/ai-brain-harness.exe /out/'
> ```
>
> Takes about 20 seconds. `mingw-w64` and Rust are free — no licence stands in
> the way. **This does not work for macOS:** that needs Apple's SDK, and its
> licence only allows use on Apple hardware. That cannot be containerised
> away, only done on a Mac (see below) — whose result you then put on the
> instance with `companion:fetch --von=…`, so that every further Mac gets it
> ready-made.

### From GitHub

```bash
curl -fsSL https://raw.githubusercontent.com/bastianhenneberg/ai-brain-harness/main/install.sh | sh
```

> Releases exist since 27.10.2026 (`v*` tag → GitHub Actions). If there is none
> for your platform, the script builds from source (see below).

Fetches the built program from the latest release, puts it into
`~/.local/bin` and adds the directory to `~/.zshrc` and `~/.bashrc` if it is
not there yet. Running it more than once changes nothing twice; an existing
entry of your own is left alone. `~/.bash_profile` and `~/.profile` are only
touched if they already exist.

Then open a new shell (or `. ~/.zshrc`).

If there is no matching release, **the script builds from source** — then it
needs Rust (`curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh`)
and about half a minute.

### macOS

As long as there is no ready-made macOS program on the instance, the Mac
builds it itself — two commands, one to two minutes of compute:

```bash
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
cargo install --git https://github.com/bastianhenneberg/ai-brain-harness
```

Then it is in `~/.cargo/bin` and you connect as everywhere else:

```bash
ai-brain-harness connect brain.example.com
```

This is not a stopgap; for a single Mac it is the shorter way — it needs no
release, no token and no outside build machine.

If you have several Macs to connect, build once on one of them and put the
result on the instance:

```bash
# on the Mac
cargo build --release
# copy the file to the instance as ai-brain-harness-aarch64-apple-darwin,
# there:  php artisan companion:fetch --von=/path/to/folder
```

From then on the one-liner from the instance is enough on every further Mac.

### Windows

```powershell
irm https://your-brain-domain.com/install.ps1 | iex
```

As on Linux, the instance ships the script itself, with its address in it. It
fetches the `.exe`, **checks the checksum from `/install.json`**, removes the
mark of origin (otherwise SmartScreen asks on the first start), remembers the
address under `%APPDATA%\ai-brain-cli\instanz` and extends the PATH — the
**user's**, not the system's, which would need administrator rights.

Then open a new terminal, and `ai-brain-harness connect` without an argument
is enough.

If you don't have the address at hand, the way through this repository works
too — the script then asks for it and fetches the rest from there:

```powershell
irm https://raw.githubusercontent.com/bastianhenneberg/ai-brain-harness/main/install.ps1 | iex
```

Alternatively, the Linux instructions work unchanged under WSL.

### By hand

```bash
git clone https://github.com/bastianhenneberg/ai-brain-harness.git
cd ai-brain-harness
cargo build --release
install -m 755 target/release/ai-brain-harness ~/.local/bin/
```

### Platforms

| Platform | State |
|---|---|
| Linux x86-64 | tested end to end, ready-made program on the instance |
| Linux ARM64 (Raspberry Pi) | in the release since v0.8.0 (`ubuntu-24.04-arm`) and on the instance; start checked on Raspberry Pi OS trixie, **setup has not run through there yet** |
| Windows x86-64 | built (GNU target, in a container); installer played through against the real instance, but **not yet run on real Windows** |
| macOS | in the release and on the instance since 29.10.2026 (Apple Silicon and Intel); **not yet tried in the field** — otherwise the Mac builds it itself |

**Linux ARM64 means 64 bit and a glibc of 2.39 or newer.** The program is
built on `ubuntu-24.04-arm`, and a gnu program only runs on a glibc at least as
new as the one it was built against: Raspberry Pi OS trixie (2.43) yes,
bookworm (2.36) no. For bookworm the matrix would have to build on
`ubuntu-22.04-arm`. A 32-bit system (`armv7l`, the old Raspbian) is not meant
at all — there the install script falls back to the source code.

Path resolution differs between systems: Windows has no `HOME`, it is called
`USERPROFILE` there, and the connection data belongs in `%APPDATA%` instead of
a hidden folder. That is handled and covered by a test — but a test is not
real Windows.

**You don't need signatures for this.** A program that arrives via `curl` in
the terminal gets no quarantine attribute on macOS — Gatekeeper acts on
`.dmg`, `.pkg` and anything double-clicked in the Finder. On Windows the
install script removes the mark with `Unblock-File`.

## Connect

```bash
ai-brain-harness connect brain.example.com
```

The CLI shows a code and an address. Open it, sign in, confirm. The browser
reports "Device connected", the terminal shows:

```
Done.
  Device         : alice@my-laptop (linux x86_64)
  Credited to    : Alice
  Stored in      : ~/.config/ai-brain-cli/connection.json
  Claude Code    : entry "ai-brain" in ~/.claude.json
```

Restart Claude Code, and the tools are ready.

**Codex is served too**, if it is installed. The CLI uses `codex mcp add` for
that — Codex knows its own TOML format best, and `~/.codex/config.toml`
usually already holds other sections that no home-made writer should touch.

### Options

| Option | Effect |
|---|---|
| `--name <name>` | A different device name |
| `--no-claude-config` | Leave Claude Code's configuration alone |

## Device names

The default name is `account@machine` plus the platform, for example
`alice@my-laptop (linux x86_64)`.

The account is in it on purpose: to AI Brain, two user accounts on the same
machine are two devices, because the connection lives per account in
`~/.config`. Without the account name there would be two entries with the
same name — and since that name shows up as the device in time tracking, the
per-machine evaluation would be worthless. Exactly that happened in the first
field test.

You can rename any device later under "My devices" with the pencil icon. No
need to pair again for that.

## Syncing skills and agents

```bash
ai-brain-harness sync           # only shows what would change
ai-brain-harness sync --apply   # writes
```

Skills go to `~/.claude/skills/`, agents to `~/.claude/agents/`.

### What does not happen

**What only exists on your side stays.** A skill you built yourself is not
deleted, not overwritten and not uploaded. The shared repository has nothing
to do with it until you hand it over.

**What you changed is not replaced silently.** If an entry has moved on both
sides, `sync` reports a conflict and leaves it alone. With `--force` you
overwrite anyway — your version then moves next to it as `<name>.lokal`
instead of getting lost.

**Hooks are never set up.** A hook is not a file but a command in
`settings.json` that runs on its own. It shows up in the list so you know it
exists — it is set up by hand.

### Options

| Option | Effect |
|---|---|
| `--apply` | Really write the changes |
| `--only <name>` | Only this one entry |
| `--force` | Also overwrite where something was changed locally |
| `--prune` | Remove what is no longer selected (see below) |

`--force` and `--prune` do nothing on their own — they also need `--apply`.

### Selection per machine

Under "My devices" you decide what should be on this machine. The CLI signs
in with its device access, so the instance knows who is asking and sends
exactly this selection.

Each device has two modes:

| Mode | Meaning |
|---|---|
| **All** | The machine gets the whole repository |
| **Selection only** | Exactly what is ticked — even nothing, if nothing is ticked |

**Newly connected machines start on "Selection only"** and so empty. You
decide what goes on them, instead of being served 194 entries.

### Removing what was deselected

```bash
ai-brain-harness sync --apply --prune
```

Removes entries that are no longer selected. But only those that **the
ai-brain-harness wrote itself** and that are **unchanged** since.

Everything else stays, even with `--prune`: your own builds, everything you
changed, and everything it never created. A sync that can delete other
people's work is no longer a sync.

Without `--prune` nothing is removed — it is only reported.

## Giving something back

```bash
ai-brain-harness publish my-skill
ai-brain-harness publish my-skill --grund "Added a section on X"
```

Takes an entry from `~/.claude/skills/` or `~/.claude/agents/` and puts it in
the repository. If it already exists there, it is updated instead of
duplicated — the previous version is kept as a version and can be restored.

This is a separate command on purpose and **never** happens as a side effect
of `sync`. A skill you built for yourself, with notes or paths in it, should
not land unasked in a store everyone can read.

The command skips binary files and says which — better to report than to
upload something broken.

### How changes are detected

When writing, the CLI remembers two things: the checksum the instance named
at the time, and its own hash over the files as it laid them down. On the next
run it compares the first with the instance (did something change there?) and
the second with the disk (did someone touch it here?).

Both comparisons run against its own value. Recomputing the server checksum
would be the obvious idea, but fragile: two languages would have to serialise
identically down to the last escape, and a single difference would make
everything look "changed".

## Agent runs

```bash
ai-brain-harness agent --task 7666
ai-brain-harness agent --project ai-brain "Write the changelog for today"
ai-brain-harness agent --model codex --dir ~/Development/crm "Fix the tests"
ai-brain-harness agent --task 7666 --dry-run     # only show what would happen
```

Starts an agent on this machine, registers it and logs what it does.

**The loop is rented, not built.** The CLI calls `claude -p` or
`codex exec`. There is no model call of its own here, no tool dispatch of its
own and no context trimming of its own — the Claude Agent SDK *is* Claude Code
as a library, and for Codex, Ollama and OpenRouter a loop of our own solves
nothing anyway. What the CLI adds is what the rented agent lacks: context from
AI Brain, a checked environment, a register entry and a log.

**Your own login counts.** The run uses the login that is valid on this
machine anyway — subscription or `ANTHROPIC_API_KEY`. No token is passed on
and no proxy is needed.

**The preamble stays short.** The agent is told which task is meant and that
`/brain` applies — it fetches the context itself over MCP. Copying everything
in would mean keeping a second copy that goes stale.

**Session variables are removed.** `CLAUDECODE`, `CLAUDE_CODE_*`,
`CLAUDE_PID`, `CLAUDE_EFFORT`. Without this, an agent started from a running
Claude Code session takes itself for a child of it and writes no transcript of
its own.

### Continuing a conversation

```bash
ai-brain-harness agent --project x "Remember the number 4711."
ai-brain-harness logs <id>                 # shows the session id
ai-brain-harness agent --session <uuid> "Which number was it?"   # → 4711
ai-brain-harness agent --continue "..."    # the last one here
```

Without these flags every run starts from scratch. That was the biggest gap
compared to Hermes, which keeps conversations for months — both tools have the
flags, they just were not passed through.

**The session id comes from us, not from the output.** `claude` accepts a
given one (`--session-id <uuid>`); the CLI derives it from the run id and
writes it into the register. The detour via `--output-format json` would have
turned the log from readable text into JSON, just to learn one string.

| | claude | codex |
|---|---|---|
| fresh | `--session-id <uuid>` (we assign it) | its own id, from codex |
| `--continue` | `-c` | `exec resume --last` |
| `--session <id>` | `-r <id>` | `exec resume <id>` |

**One combination does not work, and it is refused instead of silently
changed:** `codex exec resume` has no `-s/--sandbox`, so `--write` cannot be
expressed when continuing with codex. Simply dropping the flag would be the
worst option — the run would have other rights than asked for, and nobody
would see it.

In a pane (`--imkr`) continuing only works with `--model claude`; for codex
the interactive way is `codex resume`, and it is not wired up here.

### What reaches AI Brain

Every run reports its start and end as an audit entry: project, task, model,
directory, rights level, mode, exit code, duration.

**The CLI does not have to send person and device for this.** AI Brain takes
the person from the token and the device name from the OAuth client — for a
device access the client name is the device name. So the same person on two
machines can still be told apart.

**A failed log does not stop the run.** The work happens on this machine; if
AI Brain cannot be reached right now, there is one line on stderr and the run
goes on. `agent` works without a connection at all — only `--task` needs one,
because a run "on task #N" that does not know the task works on something made
up.

**No time entries are created.** An agent run is machine time, not a human's
working time; recorded automatically it would bloat the time tracking and
overlap with your own timer. Whoever wants the time enters it on purpose.

### In an imkr pane instead of as a child process

```bash
ai-brain-harness agent --imkr --task 7667
```

A supervised run is a child process: the CLI holds it, writes its log, stamps
its heartbeat. Right for unattended work — but you cannot watch it or call
anything into it.

With `--imkr` the run starts **interactively in a new imkr window**. Then:

| | supervised | `--imkr` |
|---|---|---|
| Log | `protokoll.txt` | the screen (`logs` shows it) |
| State | the CLI's heartbeat | from imkr (`imkr status` hooks) |
| Watch, join in | no | `imkr read`, `imkr msg` |
| Timeout | yes | no (the pane belongs to imkr) |

The CLI rebuilds **none** of this. What imkr can do — panes, agent state,
messages between agents, an overview across several machines — stays with
imkr.

**imkr is optional.** Without imkr only this mode is missing. `imkr new` does
not start a session, though: `--imkr` only works from inside a running imkr
session, and whoever tries it from outside is told so.

**A pane in an unknown directory first asks for trust.** Claude Code does that
the first time; in print mode (`-p`) it does not happen, in a pane it does.
The CLI says so beforehand — and does not answer the question for you. Writing
a flag into your configuration to click away a security prompt is not
convenience.

As long as something is asking there, `agents` reports the run as `wartet`
(waiting) with a reason — and **not** as `fertig` (done). That is not a given:
imkr reports a pane stuck at a dialog as `done`. A run only counts as done if
it did some work before.

### Rights and limits

Three levels, ascending:

| | claude | codex | needs a grant |
|---|---|---|---|
| (no flag) | defaults | defaults | no |
| `--write` | `--permission-mode acceptEdits` | `-s workspace-write` | **yes** |
| `--full-access` | `--permission-mode bypassPermissions` | `--dangerously-bypass-approvals-and-sandbox` | **yes** |

**What is guarded is not "an agent runs" but "an agent stops asking".** A run
without flags asks before it does anything — so it is no more dangerous than a
person typing `claude` there, and it needs no grant. That is on purpose: a
lock that gets in the way of everyday work gets switched off.

```bash
ai-brain-harness grant                        # what is granted
ai-brain-harness grant add ~/Development      # with subdirectories
ai-brain-harness grant rm ~/Development
```

**Without a grant file there is no full access — anywhere.** Paths are
resolved, not compared: `~/frei/../geheim` is a different string from
`/home/you/geheim`, but the same directory. And a neighbour with the same
name prefix (`Development-geheim` next to `Development`) does not count.

Granting the home directory or `/` also requires `--anyway` — that would
include `~/.ssh` and this CLI's credentials.

**Timeout:** one hour by default, `--timeout <seconds>`, `0` removes it. An
unattended run that hangs would otherwise keep its heartbeat forever and look
healthy to every reader. When the limit is reached, the run is stopped and the
reason is recorded.

There is **no turn limit**: `claude` has no `--max-turns`. Offering a flag the
other side does not have would be a promise without cover.

**`codex exec` needs a Git directory.** Outside one it stops with "Not inside
a trusted directory" without doing anything. The CLI checks this beforehand
and says so — it is not bypassed (`--skip-git-repo-check` would be a lock we
click away for you).

As for `--model ollama`: not wired up yet. The way goes through the codex CLI
with its own base address; until then the CLI says so instead of starting
something else.

### Watching running runs

The CLI holds several agent runs at the same time and reports on them.

```bash
ai-brain-harness agents                  # what is running here
ai-brain-harness agents --json           # the same for programs
ai-brain-harness logs <id>               # what a run wrote
ai-brain-harness logs <id> --lines 500
ai-brain-harness stop <id>               # stop a run
```

```
● laeuft    1760440000-999     claude     #7665    1h06
✓ fertig    1760436210-8821    codex      ai-brain 4m
✗ fehler    1760430004-7719    claude     #7612    12m
              Supervisor gone — no sign of life for 412 s
```

Four states: `laeuft` (running), `wartet` (waiting — the agent has a
question), `fertig` (done), `fehler` (error). These are the values stored in
`lauf.json` and stay German, because the imkr plugin reads them.

**How a vanished run is detected.** The supervisor stamps a sign of life at a
regular interval. If the stamp stands still for more than three minutes, the
run counts as vanished and shows up as `fehler` with a reason. That is
deliberately not "is the process still running?": that question needs either
another dependency or `/proc`, which macOS does not have — and it misses the
case where a process is alive but no longer does anything.

**The finding is written, not only shown.** `agents` corrects the state in the
file. Otherwise "laeuft" would stand there forever, and every further reader —
the imkr plugin, AI Brain — would have to rebuild the same reasoning.

**What disappears when:** finished runs after 14 days, including their log.
Running ones never, however old.

### Where it lives

| Path | Content |
|---|---|
| `${XDG_STATE_HOME:-~/.local/state}/ai-brain-cli/laeufe/<id>/lauf.json` | state of the run |
| `…/laeufe/<id>/protokoll.txt` | its output |

On Windows `%LOCALAPPDATA%\ai-brain-cli\laeufe`.

Deliberately **not** in `~/.config`: the credentials live there, it gets
backed up and moves along with a rename. Logs of running agents have no
business there.

The id is `<second>-<process>`, with a suffix on collision. The folder is
claimed with `create_dir` — that fails if it already exists, and so it is
unique even between two processes.

## The chat screen

`brain` opens the chat screen. It is ours — input, display and bookkeeping;
the engine is called once per turn and never sees the terminal.

```
▰ AI Brain Harness · AI Brain
──────────────────────────────────────────────────────────────────
Who        Alice on my-laptop  ·  account claude:alice
Engine     claude · tool default
Here       ai-brain · ~/Development/ai-brain
Reaches    AI Brain · this machine  ·  read — look, but do not touch
──────────────────────────────────────────────────────────────────
Run 1792069936-409863  ·  /help for commands without a model  ·  Ctrl-D ends

▸ Run: sleep 8 && echo DONE
  ⚒ Bash  sleep 8 && echo DONE
  ⠹ Bash working · 8s

DONE
  0.5144 $
```

(The header shows who is working on which machine and with which account, the
engine, the project and directory, what the turn can reach and at which rights
level, then the run id.)

The last line before the answer overwrites itself and keeps counting. That is
not decoration: while a tool is working, **nothing** comes from the engine — a
command with a 60-second deadline used to look like a hang, and you press
Ctrl-C on something that is running just fine.

The tool name comes from the start of the block, not from the finished
message. That is the difference between "I see what it is doing" and "I see
afterwards what it did". The arguments stand next to it: whoever gives a
program control over their machine should see what it uses that control for.

### Commands without a model

A follow-up question is not a thinking task. These commands run without the
engine and cost nothing:

| Command | What it shows |
|---|---|
| `/aufgaben` | open tasks of the project |
| `/auftraege` | jobs queued for this machine |
| `/daueraufgaben` | routines set up on this machine |
| `/erinnerungen` | sync the memory with AI Brain |
| `/dienste [names]` | state of services (without names: all failed ones) |
| `/rechner` | load, memory, disks, graphics card |
| `/konto [name]` | which account is working — without a name: both sources |
| `/rechte [level]` | `lesend` (read) or `steuernd` (control) |
| `/neu` | drop the history |
| `/hilfe` | this list (also `/help`, `/?`) |
| `/ende` | quit (also `/quit`, `/exit`, or Ctrl-D) |

### Accounts

`/konto` asks **two** sources and labels both:

```
  On this machine (imkr)
    claude
      bob · alice (standard) · team
    codex
      alice (standard)

  In AI Brain
    Bob                          claude  …9gAA
```

Whoever uses imkr has their accounts there; whoever does not has them in
AI Brain. If one source fails, that does not swallow the other.

Switching starts a **new** conversation: the history belongs to the account it
started with. For now you can only switch to imkr accounts — whether a device
may fetch the instance's token is an open decision.

## This machine as a tool

Next to AI Brain's tools, every turn has a second tool server: this machine.

| Tool | What it does | Needs control rights |
|---|---|---|
| `rechner-dienste` | state of systemd units; without an argument all failed ones | — |
| `rechner-datentraeger` | usage of file systems and network drives | — |
| `rechner-last` | uptime, load, memory, graphics card | — |
| `rechner-fenster` | open windows of the graphical session | — |
| `rechner-bildschirmfoto` | screenshot (grim) | — |
| `rechner-befehl` | shell command as the logged-in user | yes |
| `rechner-dienst-steuern` | start, stop, restart a unit | yes |
| `rechner-tippen` | text into the focused window (wtype) | yes |
| `rechner-taste` | press a key or key combination | yes |

Under `lesend` (read) the changing tools are **missing** from the list instead
of being refused when called. A tool that is listed and then says "you may
not" invites trying and costs a turn every time.

The rights are in the environment (`AI_BRAIN_RECHNER_RECHTE`), not in the
call: a model cannot widen them in the running process.

Screen, keyboard and windows need a running graphical session. From a plain
text session this is said, instead of failing with "failed to retrieve
wayland globals" — a message that sounds like a missing program, when only
the session is missing.

## Routines

A routine is a recurring task that lives in AI Brain as **data**. You create
it in conversation — "watch the restic backup" — and the harness does it
itself through `create-device-job-tool`. No code, no deploy.

```bash
ai-brain-harness routines                # what is set up
ai-brain-harness routines --run          # work through what is due and report
ai-brain-harness scheduler --install     # the fetcher as a systemd user timer
ai-brain-harness scheduler               # is it running? when last?
ai-brain-harness scheduler --remove
```

`art: befehl` (command) runs **without a model**. For monitoring that is the
normal case: "is the service active", "is the snapshot younger than 26 hours"
are threshold questions. Starting a model for them costs money on every run
for an answer that is already fixed. `art: auftrag` (job) is for what really
needs judgement — and the scheduler skips it on purpose: a schedule that fires
up models unattended is a source of cost without oversight.

### The quiet period is the core

Every routine has a quiet period. If its report stays away longer, a task is
created in AI Brain.

That is not convenience, it is the reason for the whole thing. A watcher
speaks up **when** something is wrong — a switched-off one does not speak up
either, and so looks exactly like a content one. Of these two states, the
wrong one is the reassuring one.

On this machine a backup watcher sat in a list for three and a half months and
**never ran**. Nobody noticed, because paused looks like calm. That is why a
routine that never ran counts as silent from the moment it is created, not
only from its first report.

And that is why the scheduler does **not** watch itself — that would be the
same circle. If it stops, no reports come, and the other side raises the
alarm.

## Live relay

The relay shows an imkr pane of this machine live in AI Brain and accepts
keystrokes from there. For this the machine connects **outbound** (Reverb,
Pusher protocol); AI Brain never calls anything here.

```bash
ai-brain-harness relay on --duration 30m   # switch on by hand, at most 8 h
ai-brain-harness relay status [--json]     # switch, reason, process, connection
ai-brain-harness relay off                 # hang up until you switch on again
ai-brain-harness relay service             # hold it and switch on/off by itself
ai-brain-harness relay autostart           # start the service at login
```

Only panes of this machine are shown, and keystrokes never appear in the log.

### The switch: three states, and the order is the rule

Until 27.10.2026 the switch was simple: off until someone types `relay on`.
Since then the machine also switches by itself — as soon as a channel has
granted it in AI Brain. So there are three entries in `leitung.json`, and
**they are read in this order**:

| `veto` | `bis` valid | `auto` | Result | |
|---|---|---|---|---|
| **yes** | — | — | **off** | A human switched it off |
| no | **yes** | — | **on** | By hand, with time left |
| no | no | **yes** | **on** | Automatic, with a condition |
| no | no | no | **off** | Nobody switched it on |

**The veto comes first, and it has no deadline.** `relay off`, the
"Live-Leitung" (live relay) checkbox in the tray menu and a **left click** on
the icon write it; `relay on` and the same two ways in the tray delete it —
and nothing else does. (The left click did this up to v0.5.0; from v0.5.3 to
v0.6.0 it opened a menu instead, since v0.6.1 it toggles again.) If "off" were
just a deleted `auto`, the next answer from AI Brain would set it again within
a minute: a switch that resets itself is not a switch. And a veto with an
expiry time would switch back on when nobody is looking.

**By hand keeps the 8 h maximum, automatic has none.** The cap exists because
nobody remembers to switch off — a condition that is re-read every minute does
that strictly better, and it is tied to the owner in AI Brain's screen instead
of to whoever last sat at the machine. When the manual time runs out, the
automatic relay takes over; there is no gap in between.

A `bis` beyond the maximum counts as not set — nobody wrote that through
`relay on`, and a file extended by hand is exactly the case the cap protects
against. An unreadable file means **off**.

### Automatically on — how the machine knows

```
ai-brain-harness relay autostart     # once, or at install time
```

After that `relay service` runs from every login. It asks
`GET /api/v1/geraete/ich`; the answer contains

```json
"imkr": { "freigegeben": true, "sehen": 1, "befehlen": 1, "channels": ["avatar-1"] }
```

If it says `freigegeben: true`, it sets `auto` — and the relay goes on without
anyone typing anything. If it says `false`, it stays off. While the relay is
up, **every heartbeat** brings the value along
(`200 {"freigabe": …, "channels": […]}`): if the checkbox in AI Brain is
cleared, `auto` disappears and the relay hangs up by itself within a second —
the same way as when the manual switch expires.

The **channel names** come along, not just the yes, and they come with every
beat instead of only at connect: the tray shows them (`an — automatisch,
Freigabe avatar-1`, "on — automatic, granted by avatar-1"), and a second
checkbox added while the relay is up would otherwise leave the display
silently incomplete. "Automatically on" answers only half the question; the
whole one is *who is watching?*.

**No answer is not "no".** No network, an instance without the field, a broken
response: then the automatic relay does not open — and it does not hang up one
that was rightly up either. Switching on by hand keeps working regardless.

**This does not move the lock.** Whether an agent may do something is checked
by AI Brain on every call, against the grant per channel and device. An open
relay without a grant is useless, not permitted — closing it anyway is
hygiene.

**Not a systemd service**, but the same autostart mechanism as the tray
(`ai-brain-autostart`: XDG `.desktop`, LaunchAgent, Windows Run key). The
relay belongs to the user session — it talks to this user's imkr server and
reads their configuration folder. A system service would be the wrong scope,
and `systemd --user` only exists on Linux. No `KeepAlive`: what can recover
recovers in its own loop, and a 403 does not change by restarting.

The service holds the PID file for its whole lifetime, even while it waits.
Otherwise `relay on` would start a second process next to it, and two relays
on one device send each other end markers. Instead `on` only writes the
switch, and the service wakes up within a second.

While the relay is up, it sends a heartbeat every 60 s
(`POST /api/v1/geraete/herzschlag` with the harness version, imkr version and
the pane shown), whether anyone is watching or not. That is how AI Brain knows
whether the device is reachable for agent commands. If an instance does not
know the endpoint yet (404), the relay keeps beating silently.

The log (`leitung.log` next to the connection; `relay status` names the path)
is continued across restarts, so the last lines before a drop are kept. From
1 MB on, the old part is kept as `leitung.log.1`.

### What an agent may do over the relay

Over the same relay come not only a human's keystrokes but also jobs from a
channel's MCP tools (`imkr-sitzungen`, `imkr-lesen`, `imkr-befehl`). Every job
is a **kind of its own**, and every kind has its own command line, which the
harness builds itself:

| Kind | What runs | Payload | Grant in AI Brain |
|---|---|---|---|
| `sitzungen` | `imkr ls --json` | only `auftrag`, `frist` | "may see panes" |
| `lesen` | `imkr read <pane> --lines <n>` | `pane`, `zeilen` | "may see panes" |
| `befehl` | the command sent along, in the pane | `pane`, `befehl` | "may send commands" |

**Why these are three kinds and not one with text in it.** If "list" were a
`befehl` with `imkr ls --json` as text, the line between seeing and commanding
would hang on a string the caller writes: whoever can write
`imkr ls --json; rm -rf ~` has turned a read right into an execute right
without getting around any check. That is why `sitzungen` and `lesen` carry
**no text field** — `sitzungen` not even a number. There is nothing a command
would fit into.

No `--all`: that would query the neighbouring machines over ssh. The harness
stays strictly local, and a grant applies to **this** machine.

**`sitzungen` sends no screen contents.** `imkr ls --json` adds a `tail` to a
waiting agent — the bottom edge of its screen. So the harness projects the
answer onto an **allowlist**: per session the name, window and pane counts,
the state counts, `ruht` and the flat `pane_liste`; per pane in it `adresse`
(`sitzung/nummer`, exactly the form `lesen` and `befehl` expect), `pane`,
`fenster`, `fenster_name`, `programm`, `zustand`, `seit`, `meta` and `titel`.
Nothing else.

An allowlist and not a ban on `tail`: both work the same today, the difference
comes with the next imkr version. If it adds a field — a preview, a
clipboard — a blocklist lets it ride along silently. Here someone has to write
it in first. Filtering happens on the **machine**, not at AI Brain: what is out
once sits in a job book and a log, and a filter applied later cannot catch up
with that.

If the answer cannot be parsed, the job is **refused** instead of reported
unfiltered — what we cannot read, we cannot clean either.

**The list is capped beforehand, not cut afterwards.** A result over 16 KB
would otherwise go through the same trimming as a command's output — and that
keeps the *end* with a note in front. For command output that is right; for
JSON it yields an invalid document, and the agent does not learn why. Measured
on 27.10.2026: 16 sessions with 10 panes weighed 3.3 kB compact; a machine
with 16 *running* sessions of 5 panes each would be above that.

If it does not fit, the `pane_liste`s of the last sessions are dropped — from
the back, because any other choice would mean deciding here which session
matters more. **Every session stays in the list** (otherwise an agent would
learn it does not exist), the affected ones carry `pane_liste_fehlt: true`,
and at the top `gekuerzt` gives the count. The output is compact JSON:
indentation cost 70 % more bytes, and those come out of the panes that still
fit.

### The tray

`ai-brain-tray` is a separate program for work machines with a desktop. It
shows **two** states and switches one of them. The rules stay in the harness: the tray only calls `relay status
--json`, `on` and `off`.

```bash
cargo build --release -p ai-brain-tray
ai-brain-tray --autostart                   # start at login
ai-brain-tray --pruefen                     # is there a bar here?
```

#### Two states, not one

| Line | What it says |
|---|---|
| `Connected to AI Brain (device …)` | A device access exists. |
| `Live relay (AI Brain sees your panes): on, 2 h left` | Switched on by hand, with time left. |
| `… : on — automatic, grant avatar-1` | The service holds it, and who is watching. |
| `… : off — switched off until you switch it on again` | Someone has set the veto. |
| `… : off` | Nobody switched it on, and there is no grant. |
| `Connected, showing bau/2` | How the running relay is doing. |

The note in brackets is longer than pretty. But `Live relay: off` only makes
sense to someone who knows what the relay does — and a switch whose effect you
don't know gets used either never or by accident.

**The line follows `an`, no longer `bis`.** An automatic relay has no time
left, so `bis` is `null` there — and until then that meant "off". The bar
would have said "off" while AI Brain was reading along: the same mix-up as
once before, only more dangerous. The word next to it comes from the new field
`grund` (`von Hand`, `automatisch`, `abgeschaltet`, `aus`); an older harness
does not send it, and then `bis` alone counts again.

**`aus` (off) and `abgeschaltet` (switched off) are shown apart.** "off" reads
like "back in a moment"; after a veto it does not come back, and that is the
point. A waiting service on a machine without a grant is **not an error** — it
stays blue, not red: otherwise every machine without the tick would look broken.

The **device name** comes from AI Brain, not from `connection.json`: there it
is a copy from the day of pairing, and renaming the access later under "My
devices" does not change it. This was reported at the tray — it said
`Device omarchy (linux x86_64)`, and since two machines are both called
`omarchy`, the display was correct and still useless.

`GET /api/v1/geraete/ich` gives the name; the harness stores it as
`geraet.json` next to the connection and asks again at most every six hours.
With a four-second timeout instead of fifteen, and the timestamp is written
**before** the request: the tray reads the status every two seconds, and an
instance that does not answer must not stall it on every tick. Until an answer
arrives, the name from pairing is shown — never an empty space.

Until 27.10.2026 it only said `Live: off` — and that looked like **not
connected**, although the machine was attached to its instance. Putting two
states into one line saves a line and costs the information.

The connection is the *access*, not reachability: whether the instance answers
this second is not shown there. The tray reads the status every two seconds,
and an HTTP request at that rate would be a constant load for information
nobody needs that often. When the relay is running, its `lage` says anyway
whether it is up.

#### Using it, and the icon

- **Left click switches the live relay** — on for 30 minutes, or off.
  Exactly what the checkmark in the menu does; the rule exists only once
  (`kern::schritt`). Without an answer from the harness it does **not**
  switch: a click that might do the opposite would be the next trouble.
- **Right click opens the menu** — and it is the only one. It is shown by the
  bar, from our DBusMenu.
- **"Open AI Brain"** is an item in the menu: the address of the instance this
  machine is connected to. Without a known address the item is greyed out — a
  made-up URL would be worse than a click that does nothing.

**What is missing on Omarchy, named instead of claimed:** a second right click
does not close the bar's card, and neither does Esc. A click elsewhere closes
it. Why that is not up to us is explained two sections below; the finding is
with Omarchy. On waybar, KDE, GNOME, macOS and Windows both work.

**This click has had six versions, and each one exposed the next issue.**

1. **Nothing at all** (until v0.4.1): `Activate` was not handled. In most bars
   the *right click* opens the menu and the left click triggers `Activate` —
   unhandled, it did nothing, and from outside that looked like a tray that
   can be neither switched nor quit. A click that does nothing is worse than no
   click: it makes you doubt the program instead of how you used it.
2. **Switch the relay** (v0.4.2): fixed the dead click. But an icon click that
   switches something works like that in no other bar — so since v0.5.0 the
   toggle sits as a checkmark in the menu.
3. **Open the bar's menu** (v0.5.0, `ItemIsMenu` / `MENU_ON_ACTIVATE`):
   in Omarchy's bar the menu could no longer be closed with a left click.
4. **Open AI Brain** (v0.5.1): right click for the menu, left click for the
   application — "like the others". This was based on the answer to a
   follow-up question, which we read differently from how it was meant.
5. **Back to the bar's menu** (v0.5.3), as requested: *"The harness now opens
   AI Brain on click, but it should simply open the tray menu. With a left
   click."* That made the click right — and the downside from point 3 was back:
   it did not close the menu.
6. **Our own menu window** (v0.5.4 to v0.6.0), so the second click closes it.
   It did close — and exposed that there were now **two** menus for the same
   thing: our window on the left click, the bar's on the right click.

**Now (v0.6.1) the left click switches, and there is one menu again.**
The feedback on it, verbatim: *"There is now a right-click and a left-click
tray menu. That makes no sense. … Otherwise we have to make left click a
switch, so you turn it on and off with it, the way it was before, and right
click opens the menu, but then right click must also close the menu again."*

The first half is in the program as stated. The second cannot be built on
Omarchy, and that is not a choice but measured — see the next section. Because
the left click is the **only** click that reaches us there, "left switches"
and "our window stays reachable" exclude each other: the menu has to stay
reachable, so the bar shows it.

> The same trap as in versions 3 and 6, one level up: each version did what
> was last asked for and exposed the next downside. What it did *not* do was
> check both halves of the request against each other first. So this version
> says up front what it **cannot** do.

#### Why the right click does not reach us (measured 29.10.2026)

Omarchy 4.0.4-1, quickshell 0.3.1 — read in the bar's source and in the
program itself:

| Question | Finding |
|---|---|
| How does quickshell handle the right click? | `plugins/bar/widgets/Tray.qml`, `MouseArea.onPressed` → `displayMenu()` → `openTrayMenu()`. If we offer a DBusMenu, this **always** ends in `trayMenuOpen = true` — the bar's card, no toggling. `close()` exists but is never called from the click path |
| And if we offer none? | `openTrayMenu` takes the `!item.menu` branch and calls `item.display(…)`. In quickshell that ends with `qCritical "No menu present for"`: **nothing** happens |
| Does quickshell call `ContextMenu`? | **Never.** The program contains exactly one occurrence of the string, in the `qt_static_metacall` of the generated DBus proxy. The QML interface (`quickshell-service-statusnotifier.qmltypes`) only knows `activate`, `secondaryActivate`, `scroll` and `display` — no `contextMenu` |
| Could a spec-compliant host reach us? | Not today: `ksni` 0.3.7 answers `ContextMenu` itself with `UnknownMethod` and hard-codes the `Menu` property as `/MenuBar`. So "offer no DBusMenu" is not possible at all |
| Does a click elsewhere close it? | Yes. `Ui/PopupCard.qml` has a `HyprlandFocusGrab` over `[card, bar window]` — anything outside releases it and closes. A click **on** the bar does not, and there is no key handling there, so no Esc either |

**Two consequences, and they are linked.** That the card does not close on the
second right click we cannot fix: StatusNotifierItem has no way to tell the
host "close my menu" — the menu is its window, we only deliver the content via
DBusMenu. And our own window cannot get the right click because that click
never leaves the bar.

Also checked and rejected:

| Approach | Why not |
|---|---|
| An option in Omarchy/quickshell | There is none. `~/.config/omarchy/shell.json` only knows layout, `pinned` and `hidden` for the tray |
| Change the three lines in `Tray.qml` | A package file, gone with the next `omarchy` update. |
| Unregister and re-register the item | The icon flickers, the bar sees a dropped connection. Trades the bug for a worse one |
| A permanent surface of our own over the icon | We don't reliably know where the icon is — the area slides in and out, icons come and go. And it would swallow the bar's hover and tooltip |
| Offer an empty DBusMenu | The card opens anyway: `fittedContentHeight` sets the padding as a minimum, and an empty box of about 232×20 px appears |
| Put up a catcher on `AboutToShow` | It would lie **over** the card and swallow its rows. Covering only the bar row is conceivable — noted, not built, because it depends on how Hyprland releases the focus grab |

#### Our own menu window (Linux/Wayland) — the fallback since v0.6.1

From v0.5.4 to v0.6.0 this was the default; now it sits behind
`AI_BRAIN_TRAY_MENUE=eigen`. It is not deleted: it is the approach that can do
everything that was asked for on this click — just on the **left** one. Whoever
sets it gets two menus back at the price of the switch (our window on the left,
the bar's on the right).

`ItemIsMenu` is `false` since v0.5.4, so the left click arrives as `Activate` —
and in this mode the tray then puts up **two** kinds of surfaces
(`zwlr_layer_shell_v1`, layer `Overlay`):

| Surface | Size | Purpose |
|---|---|---|
| **Catcher**, one per output | whole screen, transparent | catches every click elsewhere |
| **Box**, once | as big as the menu | the menu itself |

The catcher lies **over** the bar. That way all three cases resolve
themselves, without a "menu open" state that two programs would have to see
the same way — the surface *is* the state:

1. Left click on the icon → `Activate` → menu opens.
2. Second left click → hits the catcher, no longer the icon → closes.
   On the third click there is no surface any more, `Activate` arrives again.
3. Click anywhere else → the same path, on any screen.

Drawing is pure Rust: `wayland-client` without `libwayland`, `fontdue` for
the glyphs, no GTK, no `libxkbcommon`.

#### It looks like Omarchy's menu because it reads the same numbers (v0.5.6)

This section applies to **our own** window, i.e. `AI_BRAIN_TRAY_MENUE=eigen`.
In the default since v0.6.1 the bar shows its own card — which looks like
Omarchy's menu because it *is* Omarchy's menu.

Up to v0.5.5 the window took *roughly* the theme's colours and otherwise its
own sizes. Since v0.5.6 it reads the numbers Omarchy's tray menu itself uses —
taken from `Ui/PopupCard.qml` and `plugins/bar/widgets/Tray.qml`:

| Part | Source |
|---|---|
| Card padding | `Style.space(8)` |
| Border | **foreground at 0.45**, width `max(1, space(2))` |
| Radius | Hyprland's `decoration:rounding` — **0** on a default install |
| Row height | `Style.space(30)` |
| Hover | `[controls] hover-cursor-color` at `hover-cursor-fill-alpha` (0.08), over the **whole** row, radius `max(2, radius)` |
| Separator | 1 px, indented `space(10)`, `popups.border` at 0.45 |
| Checkmark | column `space(22)`, glyph U+F00C, text from `space(28)` |
| Font | `Style.font.bodySmall` = `round(base-size × 0.917)`, family from `fc-match monospace` |
| Greyed out | the whole row at 0.45 |
| Gap to the bar | `general:gaps_out / 2` (Omarchy's `Style.gapsOut`) |

It reads `<theme>/shell.toml` **first**, **then**
`~/.config/omarchy/shell.toml` on top — that is where
`omarchy display text size` writes its `[font] base-size`, and the whole size
calculation depends on it (`space(px) = round(px × scale × base-size/12)`).

Three things that surprise when rebuilding it, explained in
`tray/src/popup/colors.rs`:

- The border is **not** `popups.border` (often an opaque blue in the theme).
  The tray menu explicitly overrides it with the foreground at 0.45.
- `[spacing] popup-row-height` and `popup-padding` have **no** effect:
  Omarchy's tray menu sets both as literals and does not read the tokens.
- A hovered row does **not** change its text colour. Only the area underneath
  shows the state.

**The position is that of Omarchy's popup**, not of the mouse: centred under
the icon, right below the bar, clamped into the bar. Which surface is the bar
is told by `hyprctl layers` — the topmost one that contains the click and is
*thin* (at most half the output in one direction) is taken. Without the thin
rule the full-screen background wins, and the box ends up at the bottom edge;
that is exactly what was measured on 28.10.2026.

**A theme change comes along by itself.** The menu is a separate process that
starts fresh on every click and reads the theme then — there is no state that
could go stale, and so no watcher either.

The one deliberate difference: Omarchy's card is a **fixed** `space(232)` wide
and cuts anything longer with "…". Here 232 is the *minimum* width — a short
menu looks the same, but "Clean up relay (process running without switch)"
stays readable.

Without a theme (any machine that is not Omarchy) a dark default with the same
sizes applies.

```bash
# The card as an image, without a compositor and without a bar — same
# calculation, same theme colours, same font:
ai-brain-tray --menue-bild /tmp/menue.ppm < menue.json
magick /tmp/menue.ppm /tmp/menue.png
```

This exists because "does it look like Omarchy's menu?" is a question for an
image — and on a machine without screencopy or without any session at all
(CI) nobody could answer it otherwise.
`AI_BRAIN_TRAY_MENUE_SKALIERUNG` and `AI_BRAIN_TRAY_MENUE_HERVOR` set the
scale and the highlighted row.

**Since v0.6.1 there is no check for layer-shell at startup** — the default
needs none, and a measurement nothing depends on is a line that can go stale.
Only `eigen` needs it; if it is missing there, the left click switches and the
program writes the reason to the log instead of a click that does nothing.

`AI_BRAIN_TRAY_MENUE` sets the behaviour by hand:

| Value | Left click | Right click |
|---|---|---|
| `schalter`, or nothing | live relay on (30 min) / off | **the** menu, shown by the bar |
| `eigen` | our menu window open and closed | the bar's menu — so two |
| `leiste` | the bar's menu | the bar's menu |

`AI_BRAIN_TRAY_MENUE_LAUT=1` writes every Wayland event to stderr.

#### Omarchy: pin the icon, or the area slides in

Omarchy's bar keeps the tray area **open only while the pointer is on it**
(`Tray.qml`: `onHoveredChanged: root.expanded = hovered`, no exceptions).
Click an icon and move the mouse into the menu, and the area slides in behind
you — the same for every tray program, Omarchy's own menu included.

**Nothing can be done about it from our side**, and this time the statement is
backed up rather than claimed. For the bar's card (the default since v0.6.1)
it is entirely up to the bar anyway. And for our own window
(`AI_BRAIN_TRAY_MENUE=eigen`): while it is open, Hyprland redirects all
pointer events to our surface — so the bar sees no hover any more, whether we
cover it or not. Leaving it uncovered would also cost the click on the bar as
a way to close.

Omarchy itself has the setting for it: **right click on the small arrow to the
left of the tray icons** opens a list of all tray programs, each with *Pin*
and *Hide*. A pinned icon stays permanently outside the sliding area.

In the file it then looks like this (`~/.config/omarchy/shell.json`, under
`bar.layout.right`):

```json
{ "id": "omarchy.tray", "pinned": ["ai-brain-tray"], "hidden": [] }
```

`ai-brain-tray` is this tray's SNI `Id` — the same one that
`busctl --user get-property … org.kde.StatusNotifierItem Id` prints.

#### What was measured on the running compositor

Hyprland 0.56.2, two outputs, scale 1.25 (28.10.2026):

| `keyboard_interactivity` | Pointer events go to | Esc |
|---|---|---|
| `none` everywhere | the surface **under** the pointer, surface-local | does not arrive |
| `exclusive` on the box | **always the box**, box-local (also outside) | arrives |
| `exclusive` on the catchers | always the **first** one, coordinates of the whole layout | arrives |

**Hyprland redirects the pointer to every layer surface whose
`keyboard_interactivity` is not `none`.** Three attempts failed on this: with
`exclusive` on the catchers the menu appeared on the wrong screen. Hence:
catchers `none`, box `exclusive`. The redirection is then not a loss but a
second way to close — a click elsewhere arrives as a box event with
coordinates outside it.

Two more points from the same measurement:

- **The input region must be set explicitly.** With `wp_viewport` the
  catcher's buffer is 1×1; the compositor clips the input region to it, and
  not a single pointer event arrived.
- **The mouse position does not come from `wl_pointer.enter`.** Hyprland only
  sends it once the pointer moves — and when you click a tray icon it stands
  still. So Hyprland's socket is asked (`cursorpos`, `j/monitors`); where
  there is none, it waits for the `enter` and finally takes the top right
  corner.

#### The convention per platform

Since v0.6.1 it is **the same** on all three bars: left switches, right opens
the menu. It was not like that before, and each time there was a reason —
which is exactly the point.

| | Left click | Right click | Why |
|---|---|---|---|
| Linux | **live relay on/off** | the menu, shown by the bar | The only click that reaches us is the left one; so it switches, and the menu stays where it opens anyway |
| macOS | **live relay on/off** | the menu | **deliberate deviation.** An `NSStatusItem` with a menu usually shows it on every click; menu bar extras have no second gesture. But a tray that works differently on each bar is three trays — and the menu stays fully reachable via right click, closing included |
| Windows | **live relay on/off** | the menu | **now the norm.** The notification area separates left click (default action) from right click (context menu), and this tray's default action is switching. From v0.5.3 to v0.6.0 we deviated here |

> A reason being technically right does not mean the result is right — and a
> follow-up question being answered does not mean the answer was meant the way
> we read it. Each of these cost this click one version. And "cannot be worked
> around on our side" was true for the path we had taken, not for the task:
> drawing the menu ourselves was an option the whole time.
>
> The sixth version has its own lesson, and it points the other way: **a
> request can have two halves that exclude each other.** "Left switches" and
> "right opens our menu" were each doable alone and not together, because on
> Omarchy only one click reaches us. Building first and noticing later delivers
> half the request and calls it done. That is why this says what this version
> **cannot** do before anyone goes looking for it.

The icon is **drawn by us** and names no theme icon. With `network-*` from the
theme it came out dark on dark on a dark bar. A theme provides a shape, but no
promise about contrast. So it is drawn with both contrast edges — white rim
inside, dark edge outside — and needs no knowledge of the theme:

| | |
|---|---|
| grey | not connected |
| blue | connected, relay off |
| green | relay running and transmitting |
| yellow | on its way |
| red | broken (hung up, disconnected, harness silent) |

Filled means relay on, hollow means off.

The tray looks for the harness **next to itself**, then in `~/.local/bin`,
then in `PATH` (or at `AI_BRAIN_HARNESS`). Autostart launches it without the
user's shell, and there `~/.local/bin` is regularly missing from `PATH` — it
then sat in the bar and could not find its own program.

#### One program, three bars

| | Bar | Crate | Autostart |
|---|---|---|---|
| Linux | StatusNotifierItem (D-Bus) | `ksni` | `~/.config/autostart/*.desktop` |
| macOS | NSStatusItem | `tray-icon` + `tao` | `~/Library/LaunchAgents` |
| Windows | Shell_NotifyIcon | `tray-icon` + `tao` | Run key under `HKCU` |

Until 27.10.2026 it existed only for Linux, with the reasoning: ksni speaks
D-Bus, which does not exist there, so a tray would be a **separate program**.
The technology was right, the conclusion wrong — a separate program would be a
second interface that drifts apart. Now only the binding to the bar is
platform-specific; what is shown (`ansicht`), what the icon looks like
(`symbol`), what a click does (`kern`) and how the harness is found
(`harness`) are shared and platform-free — so testable everywhere.

On Windows **no** autostart folder: a `.lnk` would have to go there, and you
don't write one without COM; a `.cmd` in the same place would flash a console
window at every login. The run key under `HKCU` needs no admin rights and
shows no window.

#### It comes with the install — but not everywhere

`install.sh` (Linux, macOS) and `install.ps1` (Windows) bring it along, but
only where it can show something. The question "is there a bar here" is a
different one per platform:

- **Linux.** `DBUS_SESSION_BUS_ADDRESS` *and* an
  `org.kde.StatusNotifierWatcher` on the session bus. Without a bus the tray
  finds nobody; without a watcher it starts and stays **invisible** — the
  nastier case, because nothing points to it.
- **macOS.** `launchctl managername` must say `Aqua`, i.e. a window session.
  Over SSH it says `Background` or `StandardIO`.
- **Windows.** `SESSIONNAME` must not be `Services`.

The last two are less exact than the watcher: they say "there is a session
here", not "something here accepts icons". Nothing more can be had there — in
return, the silent case the watcher catches is not known there either: menu
bar and notification area are part of the system, not a program that can be
missing. `ai-brain-tray --pruefen` answers the question per platform with its
exit code.

- **Never on a machine nobody sits at** — such as the one AI Brain itself and
  the agents run on. It *can* have a desktop session, so the check above does
  not catch it; it needs its own lock:
  `touch ~/.config/ai-brain-cli/kein-tray`. **Not detected by hostname**: on
  every Omarchy machine, for example, that is `omarchy`.

#### Unsigned — and the installer says so

The decision: **ship now**, unsigned. The signing and notarisation steps are
ready in the release workflow and run as soon as the certificates are stored
as secrets; if they are missing, they are skipped — a release that turns red
without a certificate would hold up delivery for everyone.

The install output says so instead of letting the user find out:

- **macOS.** Fetched with `curl`, the tray starts **without** a prompt: curl
  does not set `com.apple.quarantine`. Only if the file carries the attribute
  after all (downloaded in a browser, unpacked from an archive) does Gatekeeper
  block it — then `xattr -d com.apple.quarantine …` or "Open Anyway" in System
  Settings. This exact difference belongs here, or you look for the error in
  the wrong place.
- **Windows.** The script already removes the downloaded-file mark
  (`Unblock-File`), so SmartScreen usually does not ask at all. If it does:
  "More info" → "Run anyway".

Autostart is **asked**, not set. And the question goes through `/dev/tty`, not
standard input: the script runs via `curl | sh`, where standard input is the
pipe with the script in it — a `read` would eat into the script. If there is no
terminal (cron, provisioning, container), nothing is asked and nothing is set
up.

| Variable | Effect |
|---|---|
| `AI_BRAIN_TRAY=0` | never offer |
| `AI_BRAIN_TRAY=1` | offer, even if detection gets it wrong |

On the instance, `php artisan companion:fetch` fetches the trays as well
(Linux, both macOS architectures, Windows); they are served under
`/install/tray/<ziel>`, and `/install.json` lists them under `tray` — apart
from `available`, because the PowerShell script takes the first Windows entry
there, and nothing that is not a harness may be in it.

## The own loop

Until October 2026 the harness rented other people's loops: `claude` and
`codex`. That meant it could only do what they can — and anyone who wanted to
use it first had to install a competitor's command line. For OpenRouter,
Ollama and anything OpenAI-compatible there was no way at all.

Now there is one of its own. It is **not a replacement** for `claude`:
compaction, subagents, hooks and plan mode stay there, and `--durchreichen`
stays the way to get there. The own loop is the way to everything else.

### Two shapes, not one per provider

| Shape | Endpoint | Covers |
|---|---|---|
| `openai` | `/v1/chat/completions` | OpenRouter, Ollama, vLLM, Groq, LM Studio … |
| `anthropic` | `/v1/messages` | Anthropic with an API key |

```bash
ai-brain-harness loop --register ollama --form openai \
  --base http://127.0.0.1:11434/v1 --model llama3.1:8b

ai-brain-harness loop --register openrouter --form openai \
  --base https://openrouter.ai/api/v1 --model qwen/qwen3-235b-a22b \
  --key-variable OPENROUTER_API_KEY
```

The key itself is **not** stored, only the name of the environment variable it
comes from.

### Measure first, then let it run

```bash
ai-brain-harness loop --measure            # all providers
ai-brain-harness loop --list               # what is registered
```

The measurement is not an extra, it is the core. Three things **cannot** be
derived from documentation, and each one cost an hour here:

**Tool use belongs to the model, not the provider.** On the same Ollama,
`llama3.1:8b` calls tools and `qwen2.5:14b` at first does not. So the value has
three states: `ja` (yes), `nein` (no), **unmeasured** — and a new entry is
unmeasured, not capable.

**A sample of one is not a measurement.** The first finding on `qwen2.5:14b`
was "can't". With three samples, two were proper calls and one came as text.
The model can do it, just unreliably — and that is the difference between
"take another model" and "harden the adapter". So every measurement takes
several samples and reports the rate.

**The server's context window is not the model's.** `llama3.1:8b` can handle
131072 tokens. Ollama still only evaluates 4096 if `OLLAMA_CONTEXT_LENGTH` is
not set — and *does not say so*. Over the OpenAI-compatible endpoint it cannot
be raised per request either; `options.num_ctx` and a top-level field were
both tried, neither had an effect.

In use it looked like a dumb model: offered 188 tools, the model called
something entirely unrelated and passed an *error message* as arguments. It had
only seen half the catalogue. So `--measure` also measures where the server
cuts off, and the loop stops before that:

```
Error: The tool catalogue does not fit into the measured context window of
'ollama': about 42018 tokens with room for 4096 (183 tools from AI Brain, 5 from
this machine).

The server would silently cut off the rest — the model would see half a
catalogue and reach into nothing.
```

### Running

```bash
ai-brain-harness loop "How long has this machine been up?"
ai-brain-harness loop --no-ai-brain "…"     # only this machine's tools
ai-brain-harness loop --rights control "…"  # may also change things
ai-brain-harness loop --provider openrouter "…"
ai-brain-harness loop --no-tools "…"        # plain conversation
ai-brain-harness loop --quiet "…"           # only the answer, no progress lines
```

Which provider is used without `--provider` is set with `--default`:

```bash
ai-brain-harness loop --default openrouter
```

The tools come from both sources: AI Brain via `tools/list`, this machine in
the same process. The rights stay where they were — the same lock as in the
chat screen decides whether a run may change anything.

Two hardenings work in the background:

- **Made-up arguments are dropped.** `llama3.1:8b` sent `{"Laufzeit":"true"}`
  for a tool with an *empty* schema. Passed on, something like that hits
  server-side validation, and the message looks as if the harness had built
  nonsense. What is dropped is named, not swallowed.
- **Calls in the text field are collected.** Ollama wraps tool calls in tokens
  and parses them back; if the model stumbles on the opening part, the finished
  call ends up unparsed in the text — recognisable by a leaked
  `</tool_call>`. The model did its job, the shape broke on the way. Only
  calls that point to an **offered** tool are collected; otherwise a model
  talking about JSON would trigger real calls.

### Sessions

```bash
ai-brain-harness loop --sessions
ai-brain-harness loop --continue 1792079880 "And the disk?"
```

The session is saved **even on an error**: a run that fails on the third call
has collected two useful results. What does *not* happen here is trimming — if
a session grows past the window, the lock above stops and says so. Silent
trimming is exactly the mistake that was so expensive with Ollama's cap.

## Reporting usage

Claude Code and Codex write to their log files how many tokens and how much
time a session took. The harness reads that, adds it up per session and
reports the **final count** to AI Brain — where it sits next to the usage of
the channels, in the same report.

**Numbers only.** No conversation content leaves the machine: only `usage`
objects, session IDs, working directories and model names are read.

```bash
ai-brain-harness usage show          # what would be reported
ai-brain-harness usage report        # catch up on everything still open
ai-brain-harness usage hook install  # automatically at the end of a session
ai-brain-harness usage off           # switch off on this machine
```

Extras: `--show` (only show instead of report), `--limit <n>` (at most n
sessions per run, default 50), `--session <id>` (only this one), `--from-hook`
(read the session ID from the hook input on stdin), `--account <name>` (only
needed when the harness cannot see it itself from `CLAUDE_CONFIG_DIR`),
`--quiet`.

Usage is recorded **by default**, and can be switched off per machine (here)
and per person (in AI Brain). On its first run the harness says once, visibly,
that it measures and how to stop it.

### Why the server computes the difference, not the harness

A report carries the final count of a session, not what one run added — the
harness reads a file and only knows totals. If the server added them up, every
late report would count the whole session again, and late reports happen all
the time. So **the server** takes the difference against the last count of the
same session. Reporting the same thing twice changes no total.

That the harness does not compute the difference itself is on purpose: two
counters drift apart sooner or later, and only the server sees every machine.

### Three things that were measured and changed the design

**The accounts share a directory.** Under
`~/.local/state/imkr/accounts/claude/<account>/` almost every entry is a symlink
to `~/.claude` — `projects/` included. A run "over all configurations" would
read every file several times; so the directories are deduplicated by their
resolved path. For the same reason a transcript has **no account** in it: it
cannot be derived from the file.

Only the `SessionEnd` hook runs inside the conversation and knows
`CLAUDE_CONFIG_DIR` — so it is the only source for the account. Sessions
reported later stay without one, visibly empty instead of guessed.

**Codex names its usage differently.** There is no `turn.completed` (0 of 20
files); the record is called `token_usage_record`. And there `input_tokens`
**includes** the cached ones — unlike Claude. Without taking them out, the
cache would be counted twice.

**The transcripts state no costs**, neither Claude's nor Codex's. Checked
across a complete session with 4280 `usage` objects: no `costUSD`, no
`total_cost_usd`. `stats-cache.json` has a `costUSD`, but on a subscription it
is `0` for every model — and a 0 would read as "cost nothing" instead of
"unknown".

What you do get is **time**: Claude writes the turn duration into records of
its own (`subtype=turn_duration`), 104 of them in one session, 10.1 hours in
total. On a subscription that is the more telling number anyway.

### The hook sits next to the others

`usage hook install` hooks into `SessionEnd` **in addition**; existing entries stay
(on this machine, for example, imkr's state report). The file is backed up
before writing. Only its own entry is removed, recognized by its marker — not
by its position.

It is set up **explicitly**, not silently through `sync`: a hook runs at the
end of every session, and something like that should not be installed in
passing.

The hook reads **only the file of the session that is ending** (Claude names
it after the session, Codex has it in the name). It used to read all logs of
the machine at every session end — 5.9 GB on the agent machine — and Claude
cancelled it ("Hook cancelled") before it had reported anything.

### What imkr adds: agent, requester, keeper, account switch

When the session runs in imkr, imkr writes to
`~/.local/state/imkr/agent-sessions/<id>.json` which imkr session it ran in,
who started it, whether it is a keeper and **under which account from when to
when** — even across an account switch in the same conversation
(`Ctrl+B s c`). The report then carries `agent`, `auftraggeber`, `keeper`,
`aktiv_ab` and `abschnitte`: per account, the final count of what falls into
its time. A log names no account, hence this split by timestamps. The total at
the top is the sum of the sections, and a single `konto` is then left out.
Without an imkr file everything stays as before.

## Letting the browser show

An agent on another machine starts its browser **there** — that is, without a
screen. That is enough for checking and testing. But if the human is to watch,
log in or solve a captcha, it has to be the browser of the machine **they are
sitting at right now**.

```bash
ai-brain-harness tunnel start           # finds the human's machine by itself
ai-brain-harness tunnel start --from workstation
ai-brain-harness tunnel status
ai-brain-harness tunnel stop
```

Extras: `--port <n>` (default 9222, one browser per port), `--to <host>` (the
name under which the human's machine reaches this one — default is our own
hostname) and `--here` (do not go through the human's machine, run locally;
the remote call sets this itself).

Started at the screen itself (also through the MCP tool `tunnel-start`), the
tunnel needs the agents' machine: `--to <host>`, otherwise
`AI_BRAIN_TUNNEL_NACH`, otherwise the first line of
`~/.config/ai-brain-cli/tunnel-nach`. Without any of these it stops with a
hint.

After that, `127.0.0.1:9222` here points at that browser:
`agent-browser --cdp 9222`, or the `-tunnel` MCPs.

Grown out of a shell script, `agent-tunnel`. In the harness so that
`install.sh` brings it everywhere and it works **without chezmoi and without
imkr** — imkr is used when it is there.

### A tool too, not only a command

The `ai-brain` MCP server offers `tunnel-start`, `tunnel-status` and
`tunnel-stop`. So "open the tunnel" is enough — any agent can call it without
knowing the command line.

**Why in the proxy and not with the machine tools.** `rechner-mcp` only gets
the chat screen; an ordinary Claude Code session sees only the `ai-brain`
server. And the lock in `rechner.rs` does not fit here: it separates reading
from changing, but opening your own browser on your own machine is no raise in
rights — it is exactly what the human is asking for.

Two details that matter here:

- The three tools are served **before** the token is fetched. The tunnel has
  nothing to do with AI Brain; making it depend on a reachable instance would
  be a coupling with no benefit.
- If enriching the tool list fails — an unexpected response shape, broken
  JSON —, the instance's answer goes through **unchanged**. Replacing half a
  tool list would be worse than one without our three.

In MCP mode stdout is the JSON-RPC channel. So the tunnel functions
**return** their report instead of printing it; only the command line prints,
and the one progress message goes to stderr.

### `stop` also catches tunnels without a marker

A tunnel started by the old shell script keeps no marker — `stop` used to say
"was not running" while the port stayed taken and blocked for everyone else.
Now `stop` also looks for the processes on the port and ends them.

The search is narrow: only processes that carry this port in their command
line, and only the two forms a tunnel has (`remote-debugging-port=<n>` and
`<n>:127.0.0.1:<n>`). Any further pattern would also match the search's own
call.

### How the human's machine is found

In this order, and only this way:

1. `--from` — what the human says counts.
2. `imkr operator` — knows it when they work in imkr. **Optional:** if imkr is
   missing, it moves on instead of failing.
3. `SSH_CONNECTION` — the machine they are here from right now; the IP is
   resolved to a name through `~/.ssh/config`, so that user, key and port are
   right.

If nothing is found, there is **no guessing**: a wrong machine starts a
browser in front of an empty chair, and the agent waits for something nobody
sees. Then the command asks for `--from`.

### Two locks that come from practice

**Never the main profile.** The remote debugging port gives full control over
the browser that opens it — every page, every cookie, every logged-in session.
So a profile of its own under `~/.cache/agent-chrome`, and one per port: two
tunnels are two browsers.

**Someone else's browser on the port is no gift.** If something answers there
that did not come from this command, `start` stops. Otherwise the tunnel would
pass through the browser of another session, and the agent behind it would
drive someone else's tabs. On a machine with parallel sessions that is the
normal case, not the exception — on 16.10.2026 exactly such a browser sat on
port 9333.

### Difference from the script

At the screen, `agent-tunnel` keeps browser and tunnel in the foreground,
Ctrl+C ends both. Here it always runs **detached**, and `tunnel stop` cleans
up: this command is called by an agent that cannot press a key and is waiting
for an answer. A foreground process would be a hanging call there.

### When the other side is old

If the harness on the human's machine has no `tunnel`, the command says so —
as the state of **that** machine:

```
Error: my-laptop runs a harness that does not know 'tunnel' yet.
Update it there: curl -fsSL <instance>/install.sh | sh
```

It is this blunt on purpose. Before, the output of the remote call was passed
through, and its "Unknown command: tunnel" showed up **here** — as if the
command did not exist on this machine. Half an hour of debugging at the wrong
end, until a marker in the code proved that it runs.

## For imkr: messages and notices

Two commands not meant for humans but for imkr on the same machine. imkr holds
no login to AI Brain — this harness does. Both answers with `--json` are
**machine contracts**: imkr parses them, so they are passed through unchanged
and not rebuilt here.

### `message` — between the imkrs of different people

```bash
ai-brain-harness message contacts [--json]          # whom this machine reaches
ai-brain-harness message send <person> <text> [--from A] [--to S/P]
ai-brain-harness message fetch [--json]             # what is waiting for this machine
ai-brain-harness message confirm <number>           # queued, will not come again
```

`fetch --json` answers
`{"nachrichten":[{"id","von_person","von","ziel","text","angelegt","abholungen"}]}`.

### `notice` — imkr events in the shared inbox

When an agent waits for an answer, is done, has failed, its account is used up
or a contact has written, imkr puts that into AI Brain's inbox — **in
addition** to the bell and ntfy, not instead. A bell passes; a line in the
inbox stays until someone ticks it off.

```bash
ai-brain-harness notice send --kind <blocked|done|failed|account|message> \
    --machine <name> --session <name> --pane <number> \
    [--window <number>] [--agent <name>] [--link <url>] <title…>
    # The accompanying text (what the agent is working on, its question, the
    # error) comes on stdin; empty is allowed, over 8 KB is cut.

ai-brain-harness notice read [--json]          # what was ticked off in the inbox
ai-brain-harness notice confirm <number>       # imkr has taken the ✦
```

`read --json` answers
`{"gelesen":[{"id","sitzung","pane","art","rechner","abholungen"}]}`.

**The title comes last.** Everything that is not a flag or a flag value
belongs to the title — a flag after it would be swallowed by it.

**Why there is a way back.** imkr keeps its own ✦ ("something happened, you
have not seen it yet"). Whoever ticks off the line in the inbox has seen it; a
✦ that stays in the terminal after that would be a second truth. So imkr asks
`read` every 30 seconds, takes the ✦ and only then confirms.

**At least once, not exactly once.** A line comes again as long as it is not
confirmed. Taking the same ✦ away twice costs nothing; leaving it there once
does. The same mechanism as with `message`.

On the instance this rests on the tools `report-imkr-event-tool`,
`fetch-imkr-read-tool` and `confirm-imkr-read-tool`, the table
`imkr_meldungen` and the inbox kind `imkr`. AI Brain clears what was ticked off
and confirmed after 30 days; unread lines stay.

## More commands

```bash
ai-brain-harness status            # Is this machine stuck? — checked for real
ai-brain-harness status --json     # The same for displays (imkr sidebar, bars)
ai-brain-harness configure         # Registers the MCP server later (Claude + Codex)
ai-brain-harness disconnect        # Removes the local connection
ai-brain-harness mcp               # Runs as an MCP server (Claude Code starts it itself)
```

The German command and flag names of earlier versions keep working (`ai-brain-harness einrichten`, `leitung an`, …).

### `status` — one answer instead of four commands

```
Instance      : AI Brain (https://brain.example.com)
Device        : my-laptop (linux x86_64)
Owner         : Alice
MCP endpoint  : https://brain.example.com/mcp/brain
Reachable     : yes
Relay         : on automatically — connected
Tunnel        : off (port 9222)
Scheduler     : active
Runs          : 1 running, 0 waiting
```

**`Reachable` is really measured**, not read from a file: a short logged-in
call (`GET /api/v1/geraete/ich`) with a **three-second** timeout. Until
29.10.2026 `status` only showed the stored connection — a machine whose access
had long been revoked looked like a connected one there.

`--json` gives the same measurement to programs:

```json
{
  "verbunden": true,
  "grund": "ok",
  "meldung": null,
  "instanz": "AI Brain",
  "basis": "https://brain.example.com",
  "geraet": "my-laptop (linux x86_64)",
  "zugerechnet": "Alice",
  "leitung":   { "an": true, "grund": "automatisch", "lage": { "stand": "verbunden", … } },
  "tunnel":    { "port": 9222, "browser": false, "ssh": false, "grund": "aus" },
  "taktgeber": { "eingerichtet": true, "aktiv": "active" },
  "laeufe":    { "laeuft": 1, "wartet": 0 }
}
```

`grund` is one of **three words** — `ok`, `abgemeldet` (logged out),
`nicht erreichbar` (unreachable). A display may compare against them; the
sentence next to it in `meldung` is for humans and gets reworded.

| `grund` | What it means | What to do |
|---|---|---|
| `ok` | The instance answered a logged-in call | nothing |
| `abgemeldet` | No access stored, or the instance rejects it (401/403) | `ai-brain-harness connect <domain>` |
| `nicht erreichbar` | No network, timeout, proxy, restart | wait |

**This costs one request, and only one.** The token comes from storage — a
new one is minted at most once an hour, and only when none is valid anyway.
Everything else (relay, tunnel, scheduler, runs) reads files on this machine.
Measured on 29.10.2026 on the agent machine: **90 ms** per call.

> **Why `relay status --json` still does NOT check reachability:** the tray
> reads it every **two** seconds, and an HTTP request at that rate would be a
> constant load on the instance. `status` is read every 30 seconds (imkr
> plugin), and at that rate the real measurement is affordable. Whoever
> shortens the interval of `status` has to redo this sum.

You do not call `mcp` by hand — Claude Code does. The command holds the device
credentials, uses them to get access tokens, renews them in time and passes
the calls on to the instance.

That is exactly why the CLI exists as a long-running program at all: an
access token lives for one hour, but Claude Code's configuration can only hold
a fixed value. Without something that renews it, the connection would be dead
after an hour.

## Where things are

| File | Content |
|---|---|
| `~/.config/ai-brain-cli/connection.json` | Device credentials, mode `0600` |
| `~/.claude.json` | Entry `mcpServers.ai-brain` |
| `~/.claude.json.vor-companion` | Backup, made before the first entry |
| `~/.local/state/ai-brain-cli/laeufe/` | State of the agent runs |
| `~/.config/systemd/user/ai-brain-daueraufgaben.{service,timer}` | the fetcher |

The name `vor-companion` ("before companion") is historical: until October
2026 the program was called `ai-brain-companion`. The file keeps its name so
that the connected machines do not get a second backup next to the existing
one.

### Moving from `ai-brain-companion`

Nothing to do. On its first start `ai-brain-harness` moves the storage over
from `~/.config/ai-brain-companion/` — the connection, the sync state and the
backed-up versions — and says that it did. Pairing again is **not** needed and
would do harm: `connect` would create a second device access, the same machine
would be listed twice under "My devices", and time tracking would be split
across two names.

Whatever already exists under the new name is left alone. If something could
not be moved, the old folder stays and the program names the reason — storage
moved halfway would be worse than none.

`disconnect` only removes the local storage. The device access stays on the
instance — you revoke it for good under "My devices".

## Requirements on the instance

The instance has to know the pairing client. Run this there once:

```bash
php artisan mcp:companion-client
```

If it is missing, the CLI says exactly that — instead of running into an
OAuth error.

## When something is stuck

| Message | Meaning |
|---|---|
| `command not found` | `~/.local/bin` is missing from `PATH`. Open a new shell or `. ~/.zshrc` |
| `… does not know a companion access yet` | `php artisan mcp:companion-client` is missing on the instance |
| `The code has expired` | Waited too long. Just start `connect` again |
| `Pairing was rejected in the browser` | "Reject" was clicked in the confirmation dialog |
| `The device access was rejected` | The device was revoked under "My devices". Pair again |

If the instance runs with Octane, changes to its PHP code only take effect
after the service restarts — that only concerns you if you work on AI Brain
yourself.

## Security

The pairing client is public and has **no** secret. That is on purpose: a
program that runs on other people's machines cannot keep a secret. The
permission does not come from having the program, but from your confirmation
in the browser.

The token the CLI uses to fetch its device access is **used up** in the
process. A second try with the same token goes nowhere.

Known limit: the device credentials are stored as a file with mode `0600`
instead of in the operating system's keyring. That is on the list.

## License

MIT
