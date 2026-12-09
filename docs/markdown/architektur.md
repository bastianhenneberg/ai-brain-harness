# How ours is built

*Three layers instead of one program. Why AI Brain never calls out, and what lives where.*

Hermes was one program that held everything: agent loop, sessions, messengers, schedule,
kanban, memory. With us the same things live on three layers. That is not a copy built with
other means, but a different design.

> **Diagram:** Who hands in work, where it lives, where it runs. The middle layer never calls down.
> (in the HTML version of this page)

## Why the pull principle

AI Brain does not deliver. It puts a job down, and the target machine asks on its next
run whether something is waiting for it. Three reasons:

- **No workstation needs an open port.** Trust always flows from
device to instance.
- **A machine that is switched off is not an error.** The job simply waits.
- **The sign-in is the same as for everything else.** No second path with
its own secrets.

> **Diagram:** The path of a job. Taking it is atomic — two runs cannot grab the same job.
> (in the HTML version of this page)

## What lives where

| Part | Where | Why there |
|---|---|---|
| Agent loop | rented (claude, codex) | The oldest piece first; we would only build it worse. |
| Host access | ai-brain-harness | Only here is there real shell and file access. NanoClaw does not have it, on purpose. |
| Jobs, knowledge, time | AI Brain | So that it outlives the machine and is shared between people. |
| Channels (WhatsApp, mail) | NanoClaw | Container, one channel = one chat. Left alone on purpose while building the CLI. |
| Interface | imkr, terminal, web | Replaceable. imkr is an interface in front, not part of the harness. |

## How a run goes

```bash
ai-brain-harness agent --task 7779 --project ai-brain --imkr --write
```

- Fetch the task text from AI Brain (via MCP, with the device access).
- Check whether the working directory is granted — otherwise the run keeps asking.
- Assign an ID and enter it in the register before anything starts.
- Start `claude -p`, with `--imkr` in a pane of its own.
- The run works and writes its result to AI Brain itself — memories, time, status.
- The register remembers how it ended. `agents`, `logs`, `stop`
read it.

> **A limit you need to know.** The harness does not know whether the *work* is done — only whether the *run* went through. That is why a successful run does not close the task. That stays a decision a person makes, or the agent makes explicitly via `complete-task-tool`.

## What can be swapped

Each layer on its own. Another model: one flag. Another interface: docks on
via MCP. Another machine: one more device access. What cannot be swapped is
AI Brain itself — it is the place where the truth lives, and that is exactly the point.
