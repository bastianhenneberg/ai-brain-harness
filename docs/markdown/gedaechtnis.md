# Where the knowledge lives

*Hermes remembered things on the disk. We remember them in AI Brain — with the person who wrote them attached.*

This was the question that stayed open longest. Hermes was a single-user program and kept its
memory on the disk — under the account it ran as. For one person at
one machine that is right. For several it is a dead end.

> **Diagram:** Left the old cut, right ours. The difference is not the technology, but who owns the knowledge.
> (in the HTML version of this page)

## What stays on the machine

Under `~/.config/ai-brain-cli/` — and this is *all* of it:

| File | What | Loss if gone? |
|---|---|---|
| `connection.json` | The device's credentials (0600) | Pair again. |
| `token.json` | Access token, valid for one hour | Nothing, it is fetched again. |
| `sync-state.json` | Which state was synced last | The next sync compares files instead of checksums. |
| `freigaben.json` | Which directories may do more | Runs ask before every action again. |
| `gesicherte-fassungen/` | What `--force` overwrote | The backup copies. |
| `…/state/ai-brain-cli/laeufe/` | Run register and logs | The list of past runs. |

The program used to be called `ai-brain-cli`. The directories keep the old
name so existing pairings and grants keep working.

**No thought, no note, nothing learned.** None of it is knowledge — it is
the tools of the trade. Whoever deletes the directory loses no content.

## Where the knowledge goes

Everything a run learns it writes to AI Brain via MCP. There it lives twice:
as a Markdown file in `~/knowledge-base/` and as a row in the database for search.
The file is the source, the database the index.

| Kind | Tool | Lives under | Reach |
|---|---|---|---|
| Project knowledge | `add-memory-tool` | `projekte/<slug>/memories/` | one project |
| Cross-project | `add-wiki-tool` | `wiki/` | all projects |
| Bugs | `create-bug-tool` | `projekte/<slug>/bugs/` | one project |
| Tasks, time, audit trail | their own tools | database | all |

Measured on 15.10.2026: **4239 entries** across **47 projects**.
4227 of them carry the person who wrote them.

## A third memory that is not ours

> The database also holds `agent_memories` with about 8600 rows. That belongs to **NanoClaw**, not the CLI: it is the memory of the containers, separated per channel group — `avatar-3`, `email_alice` and so on. Whoever searches there searches in the wrong place.

## The difference in one sentence

With Hermes the memory belonged to the *machine*. With us it belongs to the
*project* — and every entry knows which person contributed it.

## What that means in practice

- A run on the laptop and one on the desktop write into the same project knowledge.
- A second person at the same machine writes there too — under their own name.
- A freshly set up machine is up to date right after `connect` and `sync`.
- What an agent learned yesterday is in context today — no matter where it ran.
