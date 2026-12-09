# -*- coding: utf-8 -*-
import svg

INDEX = ('''
<p>These docs answer four questions that came up again and again while building.
They are written for people, not for machines.</p>

<h2>The four questions</h2>
<table>
<tr><th>Question</th><th>Short answer</th><th>Page</th></tr>
<tr><td>What is a harness, anyway?</td>
    <td>Everything between a model and work done. Seven parts.</td>
    <td><a href="was-ist-ein-harness.html">What is a harness?</a></td></tr>
<tr><td>How is ours built?</td>
    <td>Three layers instead of one program. The thinking is rented.</td>
    <td><a href="architektur.html">How ours is built</a></td></tr>
<tr><td>Where does the knowledge live?</td>
    <td>In AI Brain. Only the tools of the trade stay on the machine.</td>
    <td><a href="gedaechtnis.html">Where the knowledge lives</a></td></tr>
<tr><td>Can several people use it?</td>
    <td>Yes — one device access per account, one shared truth.</td>
    <td><a href="mehrbenutzer.html">Several people</a></td></tr>
</table>

<h2>In three sentences</h2>
<p><strong>ai-brain-harness</strong> is a frame that runs on your machines and <em>rents</em>
the thinking — it starts <code>claude -p</code> or <code>codex exec</code> and takes care of everything
around it: rights, sessions, logs, jobs, messages, knowledge sync.</p>
<p><strong>AI Brain</strong> is the memory and the job queue. It never calls out; it puts things down,
and the machines fetch them.</p>
<p><strong>A device access</strong> connects the two. It belongs to one person, can be revoked on its own,
and everything else follows from it: which jobs a machine sees, which messages it gets,
who a written thought is credited to.</p>

<h2>Get started</h2>
<pre><code><span class="d"># once per machine</span>
curl -fsSL https://brain.example.com/install.sh | sh
ai-brain-harness connect          <span class="d"># only the first time</span>
ai-brain-harness configure        <span class="d"># register MCP in Claude Code and Codex</span>
ai-brain-harness sync --apply     <span class="d"># skills and agents onto the disk</span>
ai-brain-harness grant add ~/Development

<span class="d"># daily</span>
ai-brain-harness tasks --project ai-brain
ai-brain-harness agent --task 7779 --imkr --write
ai-brain-harness jobs</code></pre>
<p>All commands with their flags: <a href="befehle.html">All commands</a>. The German command
and flag names of earlier versions (<code>aufgaben --projekt</code>, <code>--schreibend</code>, …)
keep working.</p>

<div class="merk"><p><strong>What these docs are not.</strong> Not a comparison with other harnesses
and not an argument for why you need one. They describe what is built, in a way you can
check — every number in them was measured, not estimated.</p></div>
''')

HARNESS = ('''
<p>The word is used as if its meaning were clear. It is not. The closest fit is the image of a
horse's harness: the harness is not the horse. It is what connects the horse to the cart,
so that strength becomes work.</p>

<p>A language model answers. For that to become <em>work</em> — changing files, running tests,
finishing a task — it needs seven things around it. Their sum is the harness.</p>

<figure>''' + svg.teile_eines_harness() + '''
<figcaption>The seven parts. What matters is not that they exist, but who provides
them — and whether each can be swapped on its own.</figcaption></figure>

<h2>The seven parts, one by one</h2>

<h3>1. The engine</h3>
<p>The model. With us it can be swapped via <code>--model claude</code> or <code>codex</code>.
Nothing in the harness depends on it.</p>

<h3>2. The loop</h3>
<p>The core: read the task, call a tool, read the result, carry on until done.
<strong>We do not build this part.</strong> <code>claude -p</code> and <code>codex exec</code> bring
it along. That is the most important decision in the whole design — see below.</p>

<h3>3. Tools</h3>
<p>What the run can touch. Shell and files come from the engine; everything AI Brain can do
comes in via MCP — tasks, memories, calendar, servers, time tracking.</p>

<h3>4. Limits</h3>
<p>Without a grant a run asks before every action. <code>--write</code> and <code>--full-access</code>
only work in directories that were granted beforehand. That is a lock in the harness,
not in the model.</p>

<h3>5. Session and history</h3>
<p>A run must be resumable. The engine provides that too; the harness only remembers
<em>which</em> session belonged to which run.</p>

<h3>6. Knowledge</h3>
<p>What the agent knows before it starts — skills, things learned earlier, the state of the project.
With us all of that lives in AI Brain. It has its own page:
<a href="gedaechtnis.html">Where the knowledge lives</a>.</p>

<h3>7. Operation</h3>
<p>Start, see what runs, stop, read up. <code>agents</code>, <code>logs</code>,
<code>stop</code> — and a register on disk that survives a crash too.</p>

<h2>The decision that shapes everything else</h2>
<div class="merk"><p><strong>We do not build the loop, we rent it.</strong> That is why the
harness is small enough to understand. Our own agent core would have been the biggest piece
of work in the whole project — and the piece that ages fastest.</p></div>
<p>The numbers show the result: Hermes had more than seventy commands, our CLI has eighteen.
That is not a shortfall. Everything that sat in one process there lives with us in a layer
that can be touched on its own.</p>

<h2>How to spot a bad harness</h2>
<ul>
<li><strong>It knows only one model.</strong> Then the engine is not a part but the foundation.</li>
<li><strong>Its memory lives on the disk.</strong> Then the knowledge ends at the machine.</li>
<li><strong>Its limits are in the prompt.</strong> A request is not a lock.</li>
<li><strong>It reports success without checking.</strong> The most common mistake, and the most expensive.</li>
</ul>
''')
