# Several people

*Yes, but the question is too coarse. Three meanings, we can do two of them.*

The short answer: **yes**, but the question is too coarse. Multi-user
can mean three things, and we are two of them.

> **Diagram:** Measured on 15.10.2026 on the real instance: two accesses on this machine, one on the laptop.
> (in the HTML version of this page)

## The three meanings

| What it can mean | Can we? | How |
|---|---|---|
| Several **machines** on one instance | yes | One device access per machine. Each sees only its own jobs. |
| Several **accounts** on one machine | yes | The storage lives in the home directory. Each account pairs itself. |
| Two **people under one account** | no | Then both act as the same person. That is a real limit. |

## What the identity hangs on

On exactly one thing: the **device access**. It is an OAuth client of its own,
created while pairing via the device flow, with one person as its owner. Under
“My devices” it can be revoked on its own.

Everything else follows from it, without being written down twice anywhere:

- which jobs this machine can fetch,
- which messages it gets (and which it never gets — its own),
- which repository entries land on it,
- who a written thought, a time entry, an audit trail entry belongs to.

## Shared or separate?

| Separate per device | Shared across all |
|---|---|
| Credentials and token | Project knowledge and wiki |
| Repository selection | Tasks and bugs |
| Run register and logs | Time tracking (assigned per person) |
| Directory grants | Audit trail |

> **A trap when pairing.** The device name is built as `$USER@hostname`. Omarchy names every machine `omarchy` by default — so two machines with the same user name produce the same name. Give a name of your own when pairing, or two accesses with the same name end up in the list and nobody knows any more which is which.

## What a second person has to do

```bash
# in their own account, on the same or another machine
curl -fsSL https://brain.example.com/install.sh | sh
ai-brain-harness connect
# confirms in the browser with THEIR AI Brain account
ai-brain-harness sync --apply
```

From then on they write into the same project knowledge as everyone else, and every entry carries
their name. They see the tasks they may see, and their time goes to their account.

## Where it still sticks

- **One account, two people** cannot be told apart. Whoever needs that needs
separate system accounts.
- **Addressing messages to one exact machine** does not exist yet — a
message goes to a person, and the first of their machines to fetch gets it.
- **Two fetchers per machine** share one access and cannot be told apart by AI Brain.
A hold period of five minutes prevents double delivery,
but the instance cannot make the distinction itself.
