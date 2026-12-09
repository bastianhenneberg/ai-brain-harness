# Changelog

All notable changes to this project are documented in this file.

## Unreleased

## 0.12.6 — 2026-12-10

- The relay calls `imkr remote page|state|send`: imkr 0.21.152 renamed `imkr web` to
  `imkr remote`. Needs imkr 0.21.152 or newer; the old name still works there for one release.

## 0.12.5 — 2026-12-09

- Linux tray: at login it waits up to a minute for the bar's StatusNotifier watcher instead of
  quitting at once. The Omarchy shell registers its watcher a moment after the tray starts, so
  the tray was gone for the whole session.

## 0.12.4 — 2026-12-09

- The tray no longer starts processes on its 2-second tick (30 per minute before, 0 now): it reads
  the relay's state file itself and checks the process without spawning (`/proc` on Linux,
  `proc_pidpath` on macOS, `OpenProcess` on Windows instead of `tasklist`). The harness itself is
  asked only at start, when the connection changes, and every 10 minutes.
- `relay status` uses the same spawn-free check; its output is unchanged.

## 0.12.3 — 2026-12-09

- Release: both macOS targets are built in one job. The 0.12.2 release lacks the Intel Mac
  programs in its checksum list because a second macOS job never got a runner.

## 0.12.2 — 2026-12-09

- Code structure: English module and item names, `relay` split into a module directory, the long
  functions (`sync`, `select`, pairing, agent start, chat screen) in named steps, one `now()` and
  one `home_dir()` in the platform crate. Files on disk, JSON and CLI words are unchanged.

## 0.12.1 — 2026-12-09

- Code: one set of workspace lints with clippy::pedantic; unsafe code is denied outside the
  platform crate's getuid(2). Comments and internal names are English, without ticket numbers,
  dates or names.
- Sizes and times that could overflow now saturate or fail instead of wrapping.

## 0.12.0 — 2026-12-09

- Output, help texts, prompts and errors are in English; so are the README and the docs.
  Words that other programs read (JSON keys and values, status words the tray compares,
  file names) stay as they were.
- `sync` asks keep/overwrite/diff with k/o/d; the select prompt and yes/no questions take
  the English and the German answers.
- `usage hook install|remove` (German `ein|aus` still works).
- `tunnel` understands an older remote harness that answers in German.

## 0.11.0 — 2026-12-09

- English command line: `setup`, `message send --from --to`, `notice send --kind --machine
  --session --window`, `keepers sync --machine --folder`, `relay on|off`, `scheduler
  --install`, `select --add|--remove|--set|--all`, `sync --prune --yes`, and the rest
  (see `ai-brain-harness help`). The German names keep working.
- The top-level help is in English.

## 0.10.2 — 2026-12-09

- First release from the open-source repository `bastianhenneberg/ai-brain-harness`;
  `install.sh` and `install.ps1` download from there.
- `tunnel start`: an empty `AI_BRAIN_TUNNEL_NACH` no longer hides the `tunnel-nach` file.

## 0.10.1 — 2026-12-09

- `tunnel start` at the screen (also the MCP tool `tunnel-start`) takes its target from
  `--nach`, else `AI_BRAIN_TUNNEL_NACH`, else `~/.config/ai-brain-cli/tunnel-nach`, and
  stops with a hint when none is set; there is no built-in host name any more.
- `install.sh` skips the tray on a machine that has `~/.config/ai-brain-cli/kein-tray`.
- Private data removed from code, docs and examples; LICENSE, SECURITY.md,
  CONTRIBUTING.md added.

## 0.10.0 — 2026-12-09

### Added

- `nachricht senden <person> -` reads the message text from stdin, so longer
  or multi-line messages no longer have to pass through the shell.
- CI runs `cargo fmt`, `clippy`, the test suite, `cargo deny` and
  `cargo shear` on every push and pull request; `cargo-deny` configuration
  added.

### Security

- Secret files are created with mode `0600` from the start instead of being
  tightened after writing.
- `Debug` output redacts `client_secret`.
- Discovery enforces `https` and requires all endpoints to share the
  instance's origin (plain `http` only for localhost).
- All HTTP requests have timeouts.
- The process check verifies the running binary, not only the command line
  (`leitung aus` only signals a PID that is still this program).
- Windows opens addresses with `explorer` instead of `cmd /C start`.
- The screenshot target is fixed to a private directory.
- The mask refuses tools that change state unless the device has the
  required permission.
