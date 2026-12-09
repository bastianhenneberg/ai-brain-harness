# All commands

*Eighteen commands, sorted by purpose, with the flags you really need.*

The full list is in the program itself — `ai-brain-harness help` shows it.
The German command and flag names of earlier versions (`einrichten`,
`leitung an`, `--schreibend`, …) keep working.

## Setting up

| Command | What |
|---|---|
| `setup` | The whole machine in one command: connect, sync skills and MCP servers, register MCP in Claude Code, Codex, `pi` and the imkr accounts, sync the memory, offer the relay service and the tray — and a summary that checks instead of claiming. Already connected? Then step 1 is skipped. |
| `connect [domain]` | Connect the machine to an instance. Without a domain the instance the program came from. |
| `status [--json]` | Is this machine stuck? Measured for real — a short signed-in call to the instance, three seconds timeout — plus relay, tunnel, scheduler and runs. `grund` is one of three words: `ok`, `abgemeldet` (signed out), `nicht erreichbar` (unreachable). They stay German because the imkr plugin's status line reads them every 30 seconds. |
| `configure` | Registers the MCP server in Claude Code and Codex. |
| `disconnect` | Removes the local connection. |
| `grant [add <path>]` | Directories where runs may do more than ask. |
| `memories [--apply]` | Sync this directory's memory with AI Brain. Without `--apply` it only shows what would move. When applied, nothing is overwritten: what changed on both sides stays put until `--here-wins` or `--there-wins` decides; nothing is ever deleted. |

## Working

| Command | What |
|---|---|
| `agent [...]` | Start a run here. |
| `agents` | Which runs are running here. |
| `logs <id>` | What a run wrote. |
| `stop <id>` | Stop a run. |

Flags for `agent`:

| Flag | Effect |
|---|---|
| `"…"` (free words) | The job in words. |
| `--task <no>` | Fetch a task from AI Brain. |
| `--project <slug>` | Project to work in. |
| `--model claude\|codex` | Default is `claude`. |
| `--write`, `--full-access` | More rights — only in granted directories. |
| `--dir <path>` | Where the run works. |
| `--imkr` | Start in an imkr pane of its own. |
| `--continue`, `--session <id>` | Continue a session. |
| `--timeout <s>` | Default 3600 seconds. |
| `--dry-run` | Shows what would start, without starting it. |

## Tasks and jobs

> **Two words that look alike and mean different things.** A **task** is an entry from the project list that someone picks. A **job** is something AI Brain has put down for exactly this machine.

| Command | What |
|---|---|
| `tasks [--project <slug>] [--json]` | Open tasks to pick from. Without a project across all projects. |
| `jobs` | What AI Brain has queued for this machine. |
| `job <no>` | Take it and work through it. Takes the flags of `agent`. |
| `job-report <no> <status>` | Report the result afterwards, if reporting it automatically failed. |

## Messages

| Command | What |
|---|---|
| `message contacts` | Whom this machine can reach. |
| `message send <person> <text>` | With `--from` and `--to` for imkr addresses. At most 8 KB. |
| `message fetch` | What is waiting for this machine. |
| `message confirm <no>` | Queued — it does not come again. |

## Syncing knowledge

| Command | What |
|---|---|
| `sync [--apply]` | Fetch skills and agents from the repository, register MCP servers chosen one by one in Claude Code and Codex. Without `--apply` it only shows. |
| `publish <name>` | Give a local entry back. |
| `select` | Choose which entries this machine gets. MCP servers only one by one, never through “all”. |
| `select --add a,b / --remove a,b` | Add or remove without a terminal; the mode stays. Names as `type/slug` (`mcp/playwright`) or a unique slug; ambiguous or unknown aborts without saving. |
| `select --set a,b` | Switches to choice mode and replaces the whole list. A machine on “all” loses every other entry with it — to add, use `--add`. |

More flags for `sync`: `--only`, `--force`,
`--prune`, `--yes`.

## Live relay

| Command | What |
|---|---|
| `relay on [--duration 30m]` | Switch on by hand, at most 8 h. Lifts an earlier `off`. |
| `relay off` | Hang up — until the next switch-on, not until the next heartbeat. The *service* hangs up and keeps running, so that a later `relay on` works without signing in again. |
| `relay status [--json]` | Switch, reason, process, connection. |
| `relay service` | Holds the relay and switches it itself, after the grant in AI Brain. |
| `relay autostart` | Start the service at login. `no-autostart` cancels it. |
| `relay run` | Hold the relay in the foreground, without the service. |

The relay shows an imkr pane of this machine in AI Brain and takes keystrokes from
there. The machine connects **outbound**; AI Brain never calls anything here.

**Three states, and the order is the rule.** A *veto* (from
`relay off` or the check mark in the tray menu) beats everything and has no time limit —
otherwise “off” would be a request, not an order. Below it the manual switch applies with
its remaining time, below that the automatic relay. It has no time limit but a condition:
at least one channel must have granted this machine in AI Brain. If the grant goes,
it hangs up by itself within a minute. Without a grant it stays off.

**This moves no lock.** Whether an agent may do something is checked by AI Brain on every
call against the grant per channel and device. An open relay without a grant is useless,
not allowed.

The jobs of a channel's imkr tools come over the same relay. Each is a kind
of its own, and the machine builds its command line itself: `sitzungen` runs
`imkr ls --json` (filtered, without screen contents), `lesen` runs
`imkr read`, and only `befehl` runs a text that was sent along —
and depends on a grant of its own. (These kind names are protocol values and stay German.)

## As an MCP server

```bash
ai-brain-harness mcp
```

Runs as an MCP server and gives Claude Code and Codex all AI Brain tools. It is registered by
`configure`; you rarely call it by hand.
