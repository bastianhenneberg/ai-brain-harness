# -*- coding: utf-8 -*-
import svg

MEHRBENUTZER = ('''
<p>The short answer: <strong>yes</strong>, but the question is too coarse. Multi-user
can mean three things, and we are two of them.</p>

<figure>''' + svg.mehrbenutzer() + '''
<figcaption>Measured on 15.10.2026 on the real instance: two accesses on this machine,
one on the laptop.</figcaption></figure>

<h2>The three meanings</h2>
<table>
<tr><th>What it can mean</th><th>Can we?</th><th>How</th></tr>
<tr><td>Several <strong>machines</strong> on one instance</td><td>yes</td>
    <td>One device access per machine. Each sees only its own jobs.</td></tr>
<tr><td>Several <strong>accounts</strong> on one machine</td><td>yes</td>
    <td>The storage lives in the home directory. Each account pairs itself.</td></tr>
<tr><td>Two <strong>people under one account</strong></td><td>no</td>
    <td>Then both act as the same person. That is a real limit.</td></tr>
</table>

<h2>What the identity hangs on</h2>
<p>On exactly one thing: the <strong>device access</strong>. It is an OAuth client of its own,
created while pairing via the device flow, with one person as its owner. Under
&ldquo;My devices&rdquo; it can be revoked on its own.</p>
<p>Everything else follows from it, without being written down twice anywhere:</p>
<ul>
<li>which jobs this machine can fetch,</li>
<li>which messages it gets (and which it never gets — its own),</li>
<li>which repository entries land on it,</li>
<li>who a written thought, a time entry, an audit trail entry belongs to.</li>
</ul>

<h2>Shared or separate?</h2>
<table>
<tr><th>Separate per device</th><th>Shared across all</th></tr>
<tr><td>Credentials and token</td><td>Project knowledge and wiki</td></tr>
<tr><td>Repository selection</td><td>Tasks and bugs</td></tr>
<tr><td>Run register and logs</td><td>Time tracking (assigned per person)</td></tr>
<tr><td>Directory grants</td><td>Audit trail</td></tr>
</table>

<div class="warn"><p><strong>A trap when pairing.</strong> The device name is built as
<code>$USER@hostname</code>. Omarchy names every machine <code>omarchy</code> by default — so two
machines with the same user name produce the same name. Give a name of your own when pairing,
or two accesses with the same name end up in the list and nobody knows any more
which is which.</p></div>

<h2>What a second person has to do</h2>
<pre><code><span class="d"># in their own account, on the same or another machine</span>
curl -fsSL https://brain.example.com/install.sh | sh
ai-brain-harness connect
<span class="d"># confirms in the browser with THEIR AI Brain account</span>
ai-brain-harness sync --apply</code></pre>
<p>From then on they write into the same project knowledge as everyone else, and every entry carries
their name. They see the tasks they may see, and their time goes to their account.</p>

<h2>Where it still sticks</h2>
<ul>
<li><strong>One account, two people</strong> cannot be told apart. Whoever needs that needs
separate system accounts.</li>
<li><strong>Addressing messages to one exact machine</strong> does not exist yet — a
message goes to a person, and the first of their machines to fetch gets it.</li>
<li><strong>Two fetchers per machine</strong> share one access and cannot be told apart by AI Brain.
A hold period of five minutes prevents double delivery,
but the instance cannot make the distinction itself.</li>
</ul>
''')

BEFEHLE = ('''
<p>The full list is in the program itself — <code>ai-brain-harness help</code> shows it.
The German command and flag names of earlier versions (<code>einrichten</code>,
<code>leitung an</code>, <code>--schreibend</code>, …) keep working.</p>

<h2>Setting up</h2>
<table>
<tr><th>Command</th><th>What</th></tr>
<tr><td><code>setup</code></td><td>The whole machine in one command: connect, sync skills and
MCP servers, register MCP in Claude Code, Codex, <code>pi</code> and the imkr accounts,
sync the memory, offer the relay service and the tray &mdash; and a summary that
checks instead of claiming. Already connected? Then step 1 is skipped.</td></tr>
<tr><td><code>connect [domain]</code></td><td>Connect the machine to an instance. Without a domain
the instance the program came from.</td></tr>
<tr><td><code>status [--json]</code></td><td>Is this machine stuck? Measured for real &mdash; a
short signed-in call to the instance, three seconds timeout &mdash; plus relay, tunnel,
scheduler and runs. <code>grund</code> is one of three words: <code>ok</code>,
<code>abgemeldet</code> (signed out), <code>nicht erreichbar</code> (unreachable). They stay German
because the imkr plugin's status line reads them every 30 seconds.</td></tr>
<tr><td><code>configure</code></td><td>Registers the MCP server in Claude Code and Codex.</td></tr>
<tr><td><code>disconnect</code></td><td>Removes the local connection.</td></tr>
<tr><td><code>grant [add &lt;path&gt;]</code></td><td>Directories where runs may do more
than ask.</td></tr>
<tr><td><code>memories [--apply]</code></td><td>Sync this directory's memory with AI
Brain. Without <code>--apply</code> it only shows what would move. When applied, nothing
is overwritten: what changed on both sides stays put until
<code>--here-wins</code> or <code>--there-wins</code> decides; nothing is ever deleted.</td></tr>
</table>

<h2>Working</h2>
<table>
<tr><th>Command</th><th>What</th></tr>
<tr><td><code>agent [...]</code></td><td>Start a run here.</td></tr>
<tr><td><code>agents</code></td><td>Which runs are running here.</td></tr>
<tr><td><code>logs &lt;id&gt;</code></td><td>What a run wrote.</td></tr>
<tr><td><code>stop &lt;id&gt;</code></td><td>Stop a run.</td></tr>
</table>
<p>Flags for <code>agent</code>:</p>
<table>
<tr><th>Flag</th><th>Effect</th></tr>
<tr><td><code>&quot;…&quot;</code> (free words)</td><td>The job in words.</td></tr>
<tr><td><code>--task &lt;no&gt;</code></td><td>Fetch a task from AI Brain.</td></tr>
<tr><td><code>--project &lt;slug&gt;</code></td><td>Project to work in.</td></tr>
<tr><td><code>--model claude|codex</code></td><td>Default is <code>claude</code>.</td></tr>
<tr><td><code>--write</code>, <code>--full-access</code></td><td>More rights — only in
granted directories.</td></tr>
<tr><td><code>--dir &lt;path&gt;</code></td><td>Where the run works.</td></tr>
<tr><td><code>--imkr</code></td><td>Start in an imkr pane of its own.</td></tr>
<tr><td><code>--continue</code>, <code>--session &lt;id&gt;</code></td><td>Continue a session.</td></tr>
<tr><td><code>--timeout &lt;s&gt;</code></td><td>Default 3600 seconds.</td></tr>
<tr><td><code>--dry-run</code></td><td>Shows what would start, without starting it.</td></tr>
</table>

<h2>Tasks and jobs</h2>
<div class="merk"><p><strong>Two words that look alike and mean different things.</strong>
A <strong>task</strong> is an entry from the project list that someone picks.
A <strong>job</strong> is something AI Brain has put down for exactly this machine.</p></div>
<table>
<tr><th>Command</th><th>What</th></tr>
<tr><td><code>tasks [--project &lt;slug&gt;] [--json]</code></td><td>Open tasks to
pick from. Without a project across all projects.</td></tr>
<tr><td><code>jobs</code></td><td>What AI Brain has queued for this machine.</td></tr>
<tr><td><code>job &lt;no&gt;</code></td><td>Take it and work through it. Takes the flags of
<code>agent</code>.</td></tr>
<tr><td><code>job-report &lt;no&gt; &lt;status&gt;</code></td><td>Report the result afterwards, if
reporting it automatically failed.</td></tr>
</table>

<h2>Messages</h2>
<table>
<tr><th>Command</th><th>What</th></tr>
<tr><td><code>message contacts</code></td><td>Whom this machine can reach.</td></tr>
<tr><td><code>message send &lt;person&gt; &lt;text&gt;</code></td><td>With <code>--from</code> and
<code>--to</code> for imkr addresses. At most 8 KB.</td></tr>
<tr><td><code>message fetch</code></td><td>What is waiting for this machine.</td></tr>
<tr><td><code>message confirm &lt;no&gt;</code></td><td>Queued — it does not come again.</td></tr>
</table>

<h2>Syncing knowledge</h2>
<table>
<tr><th>Command</th><th>What</th></tr>
<tr><td><code>sync [--apply]</code></td><td>Fetch skills and agents from the repository, register
MCP servers chosen one by one in Claude Code and Codex. Without <code>--apply</code> it only
shows.</td></tr>
<tr><td><code>publish &lt;name&gt;</code></td><td>Give a local entry back.</td></tr>
<tr><td><code>select</code></td><td>Choose which entries this machine gets. MCP servers
only one by one, never through &ldquo;all&rdquo;.</td></tr>
<tr><td><code>select --add a,b / --remove a,b</code></td><td>Add or remove without a terminal;
the mode stays. Names as <code>type/slug</code> (<code>mcp/playwright</code>) or a unique
slug; ambiguous or unknown aborts without saving.</td></tr>
<tr><td><code>select --set a,b</code></td><td>Switches to choice mode and replaces
the whole list. A machine on &ldquo;all&rdquo; loses every other entry with it &mdash;
to add, use <code>--add</code>.</td></tr>
</table>
<p>More flags for <code>sync</code>: <code>--only</code>, <code>--force</code>,
<code>--prune</code>, <code>--yes</code>.</p>

<h2>Live relay</h2>
<table>
<tr><th>Command</th><th>What</th></tr>
<tr><td><code>relay on [--duration 30m]</code></td><td>Switch on by hand, at most 8 h. Lifts
an earlier <code>off</code>.</td></tr>
<tr><td><code>relay off</code></td><td>Hang up &mdash; until the next switch-on,
not until the next heartbeat. The <em>service</em> hangs up and keeps running, so that a
later <code>relay on</code> works without signing in again.</td></tr>
<tr><td><code>relay status [--json]</code></td><td>Switch, reason, process, connection.</td></tr>
<tr><td><code>relay service</code></td><td>Holds the relay and switches it itself, after the
grant in AI Brain.</td></tr>
<tr><td><code>relay autostart</code></td><td>Start the service at login.
<code>no-autostart</code> cancels it.</td></tr>
<tr><td><code>relay run</code></td><td>Hold the relay in the foreground, without the service.</td></tr>
</table>
<p>The relay shows an imkr pane of this machine in AI Brain and takes keystrokes from
there. The machine connects <strong>outbound</strong>; AI Brain never calls anything here.</p>
<p><strong>Three states, and the order is the rule.</strong> A <em>veto</em> (from
<code>relay off</code> or the check mark in the tray menu) beats everything and has no time limit &mdash;
otherwise &ldquo;off&rdquo; would be a request, not an order. Below it the manual switch applies with
its remaining time, below that the automatic relay. It has no time limit but a condition:
at least one channel must have granted this machine in AI Brain. If the grant goes,
it hangs up by itself within a minute. Without a grant it stays off.</p>
<p><strong>This moves no lock.</strong> Whether an agent may do something is checked by AI Brain on every
call against the grant per channel and device. An open relay without a grant is useless,
not allowed.</p>
<p>The jobs of a channel's imkr tools come over the same relay. Each is a kind
of its own, and the machine builds its command line itself: <code>sitzungen</code> runs
<code>imkr ls --json</code> (filtered, without screen contents), <code>lesen</code> runs
<code>imkr read</code>, and only <code>befehl</code> runs a text that was sent along &mdash;
and depends on a grant of its own. (These kind names are protocol values and stay German.)</p>

<h2>As an MCP server</h2>
<pre><code>ai-brain-harness mcp</code></pre>
<p>Runs as an MCP server and gives Claude Code and Codex all AI Brain tools. It is registered by
<code>configure</code>; you rarely call it by hand.</p>
''')
