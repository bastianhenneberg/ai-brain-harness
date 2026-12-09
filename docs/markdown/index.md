# Overview

*What this harness is, what it is made of, where the knowledge lives and who can use it.*

These docs answer four questions that came up again and again while building.
They are written for people, not for machines.

## The four questions

| Question | Short answer | Page |
|---|---|---|
| What is a harness, anyway? | Everything between a model and work done. Seven parts. | What is a harness? |
| How is ours built? | Three layers instead of one program. The thinking is rented. | How ours is built |
| Where does the knowledge live? | In AI Brain. Only the tools of the trade stay on the machine. | Where the knowledge lives |
| Can several people use it? | Yes — one device access per account, one shared truth. | Several people |

## In three sentences

**ai-brain-harness** is a frame that runs on your machines and *rents*
the thinking — it starts `claude -p` or `codex exec` and takes care of everything
around it: rights, sessions, logs, jobs, messages, knowledge sync.

**AI Brain** is the memory and the job queue. It never calls out; it puts things down,
and the machines fetch them.

**A device access** connects the two. It belongs to one person, can be revoked on its own,
and everything else follows from it: which jobs a machine sees, which messages it gets,
who a written thought is credited to.

## Get started

```bash
# once per machine
curl -fsSL https://brain.example.com/install.sh | sh
ai-brain-harness connect          # only the first time
ai-brain-harness configure        # register MCP in Claude Code and Codex
ai-brain-harness sync --apply     # skills and agents onto the disk
ai-brain-harness grant add ~/Development

# daily
ai-brain-harness tasks --project ai-brain
ai-brain-harness agent --task 7779 --imkr --write
ai-brain-harness jobs
```

All commands with their flags: [All commands](befehle.md). The German command
and flag names of earlier versions (`aufgaben --projekt`, `--schreibend`, …)
keep working.

> **What these docs are not.** Not a comparison with other harnesses and not an argument for why you need one. They describe what is built, in a way you can check — every number in them was measured, not estimated.
