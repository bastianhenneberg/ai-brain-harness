# -*- coding: utf-8 -*-
import sys, pathlib, re, html as H
sys.path.insert(0, '/tmp/doku')
import stil, inhalt1, inhalt2, inhalt3

LEAD = {
 'index': 'What this harness is, what it is made of, where the knowledge lives and who can use it.',
 'was-ist-ein-harness': 'The word is used as if its meaning were clear. Here are the seven parts — and which of them we build ourselves.',
 'architektur': 'Three layers instead of one program. Why AI Brain never calls out, and what lives where.',
 'gedaechtnis': 'Hermes remembered things on the disk. We remember them in AI Brain — with the person who wrote them attached.',
 'mehrbenutzer': 'Yes, but the question is too coarse. Three meanings, we can do two of them.',
 'befehle': 'Eighteen commands, sorted by purpose, with the flags you really need.',
}
BODY = {
 'index': inhalt1.INDEX, 'was-ist-ein-harness': inhalt1.HARNESS,
 'architektur': inhalt2.ARCHITEKTUR, 'gedaechtnis': inhalt2.GEDAECHTNIS,
 'mehrbenutzer': inhalt3.MEHRBENUTZER, 'befehle': inhalt3.BEFEHLE,
}

def to_markdown(title, lead, body):
    t = body
    t = re.sub(r'<figure>.*?<figcaption>(.*?)</figcaption></figure>',
               lambda m: '\n> **Diagram:** ' + re.sub(r'\s+', ' ', m.group(1)).strip()
                         + '\n> (in the HTML version of this page)\n', t, flags=re.S)
    t = re.sub(r'<div class="(merk|warn)">\s*<p>(.*?)</p>\s*</div>',
               lambda m: '\n> ' + re.sub(r'\s+', ' ', m.group(2)).strip() + '\n', t, flags=re.S)
    t = re.sub(r'<pre><code>(.*?)</code></pre>',
               lambda m: '\n```bash\n' + re.sub(r'<[^>]+>', '', m.group(1)).strip() + '\n```\n', t, flags=re.S)
    # Tables
    def table(m):
        rows = re.findall(r'<tr>(.*?)</tr>', m.group(1), flags=re.S)
        out, header = [], True

        # Translate the markup INSIDE the cell first, then strip the rest.
        # Before, both were lost because the strip below takes every tag: a
        # command in a table came out as bare text in the Markdown version.
        # befehle.md had its backticks added by hand, and the documented
        # build command would have removed them again.
        def cell(c):
            c = re.sub(r'<code>(.*?)</code>', r'`\1`', c, flags=re.S)
            c = re.sub(r'<strong>(.*?)</strong>', r'**\1**', c, flags=re.S)
            c = re.sub(r'<em>(.*?)</em>', r'*\1*', c, flags=re.S)
            # A pipe in the text would break the table.
            c = re.sub(r'<[^>]+>', '', c).replace('|', '\\|')
            return re.sub(r'\s+', ' ', c).strip()

        for row in rows:
            cells = [cell(c) for c in re.findall(r'<t[hd]>(.*?)</t[hd]>', row, flags=re.S)]
            out.append('| ' + ' | '.join(cells) + ' |')
            if header:
                out.append('|' + '---|' * len(cells)); header = False
        return '\n' + '\n'.join(out) + '\n'
    t = re.sub(r'<table>(.*?)</table>', table, t, flags=re.S)
    t = re.sub(r'<h2>(.*?)</h2>', r'\n## \1\n', t)
    t = re.sub(r'<h3>(.*?)</h3>', r'\n### \1\n', t)
    t = re.sub(r'<li>(.*?)</li>', r'- \1', t, flags=re.S)
    t = re.sub(r'</?[uo]l>', '', t)
    t = re.sub(r'<p>(.*?)</p>', r'\1\n', t, flags=re.S)
    t = re.sub(r'<strong>(.*?)</strong>', r'**\1**', t, flags=re.S)
    t = re.sub(r'<em>(.*?)</em>', r'*\1*', t, flags=re.S)
    t = re.sub(r'<code>(.*?)</code>', r'`\1`', t, flags=re.S)
    t = re.sub(r'<a href="([a-z-]+)\.html">(.*?)</a>', r'[\2](\1.md)', t, flags=re.S)
    t = re.sub(r'<a href="([^"]+)">(.*?)</a>', r'[\2](\1)', t, flags=re.S)
    t = re.sub(r'<[^>]+>', '', t)
    t = H.unescape(t)
    t = re.sub(r'\n{3,}', '\n\n', t).strip()
    return '# {}\n\n*{}*\n\n{}\n'.format(title, lead, t)

out_html = pathlib.Path(sys.argv[1]); out_md = pathlib.Path(sys.argv[2])
out_html.mkdir(parents=True, exist_ok=True); out_md.mkdir(parents=True, exist_ok=True)

for page, title in stil.SEITEN:
    (out_html / (page + '.html')).write_text(
        stil.seite(page, title, LEAD[page], BODY[page]), encoding='utf-8')
    (out_md / (page + '.md')).write_text(
        to_markdown(title, LEAD[page], BODY[page]), encoding='utf-8')

print('  HTML:', ', '.join(sorted(p.name for p in out_html.glob('*.html'))))
print('  MD:  ', ', '.join(sorted(p.name for p in out_md.glob('*.md'))))
