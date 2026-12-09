# -*- coding: utf-8 -*-
import svg

ARCHITEKTUR = ('''
<p>Hermes was one program that held everything: agent loop, sessions, messengers, schedule,
kanban, memory. With us the same things live on three layers. That is not a copy built with
other means, but a different design.</p>

<figure>''' + svg.drei_schichten() + '''
<figcaption>Who hands in work, where it lives, where it runs. The middle layer
never calls down.</figcaption></figure>

<h2>Why the pull principle</h2>
<p>AI Brain does not deliver. It puts a job down, and the target machine asks on its next
run whether something is waiting for it. Three reasons:</p>
<ul>
<li><strong>No workstation needs an open port.</strong> Trust always flows from
device to instance.</li>
<li><strong>A machine that is switched off is not an error.</strong> The job simply waits.</li>
<li><strong>The sign-in is the same as for everything else.</strong> No second path with
its own secrets.</li>
</ul>

<figure>''' + svg.auftragsweg() + '''
<figcaption>The path of a job. Taking it is atomic — two runs cannot grab the same
job.</figcaption></figure>

<h2>What lives where</h2>
<table>
<tr><th>Part</th><th>Where</th><th>Why there</th></tr>
<tr><td>Agent loop</td><td>rented (claude, codex)</td><td>The oldest piece first; we would
only build it worse.</td></tr>
<tr><td>Host access</td><td>ai-brain-harness</td><td>Only here is there real shell and file access.
NanoClaw does not have it, on purpose.</td></tr>
<tr><td>Jobs, knowledge, time</td><td>AI Brain</td><td>So that it outlives the machine and
is shared between people.</td></tr>
<tr><td>Channels (WhatsApp, mail)</td><td>NanoClaw</td><td>Container, one channel = one chat.
Left alone on purpose while building the CLI.</td></tr>
<tr><td>Interface</td><td>imkr, terminal, web</td><td>Replaceable. imkr is an interface
in front, not part of the harness.</td></tr>
</table>

<h2>How a run goes</h2>
<pre><code>ai-brain-harness agent --task 7779 --project ai-brain --imkr --write</code></pre>
<ol>
<li>Fetch the task text from AI Brain (via MCP, with the device access).</li>
<li>Check whether the working directory is granted — otherwise the run keeps asking.</li>
<li>Assign an ID and enter it in the register before anything starts.</li>
<li>Start <code>claude -p</code>, with <code>--imkr</code> in a pane of its own.</li>
<li>The run works and writes its result to AI Brain itself — memories, time, status.</li>
<li>The register remembers how it ended. <code>agents</code>, <code>logs</code>, <code>stop</code>
read it.</li>
</ol>

<div class="warn"><p><strong>A limit you need to know.</strong> The harness does not know whether
the <em>work</em> is done — only whether the <em>run</em> went through. That is why a
successful run does not close the task. That stays a decision a person makes,
or the agent makes explicitly via <code>complete-task-tool</code>.</p></div>

<h2>What can be swapped</h2>
<p>Each layer on its own. Another model: one flag. Another interface: docks on
via MCP. Another machine: one more device access. What cannot be swapped is
AI Brain itself — it is the place where the truth lives, and that is exactly the point.</p>
''')

GEDAECHTNIS = ('''
<p>This was the question that stayed open longest. Hermes was a single-user program and kept its
memory on the disk — under the account it ran as. For one person at
one machine that is right. For several it is a dead end.</p>

<figure>''' + svg.gedaechtnis() + '''
<figcaption>Left the old cut, right ours. The difference is not the technology,
but who owns the knowledge.</figcaption></figure>

<h2>What stays on the machine</h2>
<p>Under <code>~/.config/ai-brain-cli/</code> — and this is <em>all</em> of it:</p>
<table>
<tr><th>File</th><th>What</th><th>Loss if gone?</th></tr>
<tr><td><code>connection.json</code></td><td>The device's credentials (0600)</td><td>Pair again.</td></tr>
<tr><td><code>token.json</code></td><td>Access token, valid for one hour</td><td>Nothing, it is fetched again.</td></tr>
<tr><td><code>sync-state.json</code></td><td>Which state was synced last</td><td>The next sync compares files instead of checksums.</td></tr>
<tr><td><code>freigaben.json</code></td><td>Which directories may do more</td><td>Runs ask before every action again.</td></tr>
<tr><td><code>gesicherte-fassungen/</code></td><td>What <code>--force</code> overwrote</td><td>The backup copies.</td></tr>
<tr><td><code>…/state/ai-brain-cli/laeufe/</code></td><td>Run register and logs</td><td>The list of past runs.</td></tr>
</table>
<p>The program used to be called <code>ai-brain-cli</code>. The directories keep the old
name so existing pairings and grants keep working.</p>
<p><strong>No thought, no note, nothing learned.</strong> None of it is knowledge — it is
the tools of the trade. Whoever deletes the directory loses no content.</p>

<h2>Where the knowledge goes</h2>
<p>Everything a run learns it writes to AI Brain via MCP. There it lives twice:
as a Markdown file in <code>~/knowledge-base/</code> and as a row in the database for search.
The file is the source, the database the index.</p>
<table>
<tr><th>Kind</th><th>Tool</th><th>Lives under</th><th>Reach</th></tr>
<tr><td>Project knowledge</td><td><code>add-memory-tool</code></td><td><code>projekte/&lt;slug&gt;/memories/</code></td><td>one project</td></tr>
<tr><td>Cross-project</td><td><code>add-wiki-tool</code></td><td><code>wiki/</code></td><td>all projects</td></tr>
<tr><td>Bugs</td><td><code>create-bug-tool</code></td><td><code>projekte/&lt;slug&gt;/bugs/</code></td><td>one project</td></tr>
<tr><td>Tasks, time, audit trail</td><td>their own tools</td><td>database</td><td>all</td></tr>
</table>
<p>Measured on 15.10.2026: <strong>4239 entries</strong> across <strong>47 projects</strong>.
4227 of them carry the person who wrote them.</p>

<h2>A third memory that is not ours</h2>
<div class="merk"><p>The database also holds <code>agent_memories</code> with about 8600
rows. That belongs to <strong>NanoClaw</strong>, not the CLI: it is the memory of the
containers, separated per channel group — <code>avatar-3</code>, <code>email_alice</code> and so
on. Whoever searches there searches in the wrong place.</p></div>

<h2>The difference in one sentence</h2>
<p>With Hermes the memory belonged to the <em>machine</em>. With us it belongs to the
<em>project</em> — and every entry knows which person contributed it.</p>

<h2>What that means in practice</h2>
<ul>
<li>A run on the laptop and one on the desktop write into the same project knowledge.</li>
<li>A second person at the same machine writes there too — under their own name.</li>
<li>A freshly set up machine is up to date right after <code>connect</code> and <code>sync</code>.</li>
<li>What an agent learned yesterday is in context today — no matter where it ran.</li>
</ul>
''')
