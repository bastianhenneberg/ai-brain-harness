# What is a harness?

*The word is used as if its meaning were clear. Here are the seven parts — and which of them we build ourselves.*

The word is used as if its meaning were clear. It is not. The closest fit is the image of a
horse's harness: the harness is not the horse. It is what connects the horse to the cart,
so that strength becomes work.

A language model answers. For that to become *work* — changing files, running tests,
finishing a task — it needs seven things around it. Their sum is the harness.

> **Diagram:** The seven parts. What matters is not that they exist, but who provides them — and whether each can be swapped on its own.
> (in the HTML version of this page)

## The seven parts, one by one

### 1. The engine

The model. With us it can be swapped via `--model claude` or `codex`.
Nothing in the harness depends on it.

### 2. The loop

The core: read the task, call a tool, read the result, carry on until done.
**We do not build this part.** `claude -p` and `codex exec` bring
it along. That is the most important decision in the whole design — see below.

### 3. Tools

What the run can touch. Shell and files come from the engine; everything AI Brain can do
comes in via MCP — tasks, memories, calendar, servers, time tracking.

### 4. Limits

Without a grant a run asks before every action. `--write` and `--full-access`
only work in directories that were granted beforehand. That is a lock in the harness,
not in the model.

### 5. Session and history

A run must be resumable. The engine provides that too; the harness only remembers
*which* session belonged to which run.

### 6. Knowledge

What the agent knows before it starts — skills, things learned earlier, the state of the project.
With us all of that lives in AI Brain. It has its own page:
[Where the knowledge lives](gedaechtnis.md).

### 7. Operation

Start, see what runs, stop, read up. `agents`, `logs`,
`stop` — and a register on disk that survives a crash too.

## The decision that shapes everything else

> **We do not build the loop, we rent it.** That is why the harness is small enough to understand. Our own agent core would have been the biggest piece of work in the whole project — and the piece that ages fastest.

The numbers show the result: Hermes had more than seventy commands, our CLI has eighteen.
That is not a shortfall. Everything that sat in one process there lives with us in a layer
that can be touched on its own.

## How to spot a bad harness

- **It knows only one model.** Then the engine is not a part but the foundation.
- **Its memory lives on the disk.** Then the knowledge ends at the machine.
- **Its limits are in the prompt.** A request is not a lock.
- **It reports success without checking.** The most common mistake, and the most expensive.
