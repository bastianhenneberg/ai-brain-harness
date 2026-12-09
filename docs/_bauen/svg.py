# -*- coding: utf-8 -*-
"""Diagramme als eingebettetes SVG — kein CDN, laeuft im Vault wie im Repo."""

def _t(x, y, s, groesse=13, farbe='var(--ink)', gewicht='400', anker='start'):
    return ('<text x="{}" y="{}" font-family="IBM Plex Sans,sans-serif" font-size="{}" '
            'fill="{}" font-weight="{}" text-anchor="{}">{}</text>').format(x, y, groesse, farbe, gewicht, anker, s)

def _box(x, y, w, h, farbe, titel, zeilen, fuell='var(--surface)'):
    o = ['<rect x="{}" y="{}" width="{}" height="{}" rx="8" fill="{}" stroke="{}" stroke-width="1.5"/>'
         .format(x, y, w, h, fuell, farbe)]
    o.append(_t(x + 14, y + 24, titel, 14, farbe, '700'))
    for i, z in enumerate(zeilen):
        o.append(_t(x + 14, y + 46 + i * 19, z, 12.5, 'var(--muted)'))
    return ''.join(o)

def _pfeil(x1, y1, x2, y2, beschriftung='', farbe='var(--muted)'):
    o = ['<line x1="{}" y1="{}" x2="{}" y2="{}" stroke="{}" stroke-width="1.5" marker-end="url(#spitze)"/>'
         .format(x1, y1, x2, y2, farbe)]
    if beschriftung:
        o.append(_t((x1 + x2) / 2, (y1 + y2) / 2 - 7, beschriftung, 11.5, farbe, '500', 'middle'))
    return ''.join(o)

DEFS = ('<defs><marker id="spitze" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="6" markerHeight="6" '
        'orient="auto-start-reverse"><path d="M0,0 L10,5 L0,10 z" fill="var(--muted)"/></marker></defs>')

def huelle(w, h, inhalt):
    return '<svg viewBox="0 0 {} {}" width="{}" height="{}" role="img">{}{}</svg>'.format(w, h, w, h, DEFS, inhalt)

# ---------------------------------------------------------------- Teile eines Harness
def teile_eines_harness():
    i = [_t(20, 24, 'What lies between a model and work done', 14, 'var(--ink)', '700')]
    teile = [
        ('1 Engine',       ['the model itself',         'claude, codex, …'],      'var(--warn)',  'rented'),
        ('2 Loop',         ['call a tool, read the',    'result, carry on'],      'var(--warn)',  'rented'),
        ('3 Tools',        ['shell, files, MCP'],                                 'var(--cli)',   'ours'),
        ('4 Limits',       ['what a run may',           'touch'],                 'var(--cli)',   'ours'),
        ('5 Session',      ['being able to continue'],                            'var(--warn)',  'rented'),
        ('6 Knowledge',    ['skills, memories,',        'tasks'],                 'var(--brain)', 'AI Brain'),
        ('7 Operation',    ['start, watch, stop,',      'log'],                   'var(--cli)',   'ours'),
    ]
    x, y = 20, 44
    for n, (titel, zeilen, farbe, herkunft) in enumerate(teile):
        sp, ze = n % 4, n // 4
        bx, by = x + sp * 185, y + ze * 112
        i.append(_box(bx, by, 170, 96, farbe, titel, zeilen))
        i.append(_t(bx + 156, by + 88, herkunft, 10.5, farbe, '600', 'end'))
    i.append(_t(20, 290, 'Orange = rented from the tool  ·  Green = in the CLI  ·  Blue = in AI Brain',
                12, 'var(--muted)'))
    return huelle(770, 305, ''.join(i))

# ---------------------------------------------------------------- Drei Schichten
def drei_schichten():
    i = []
    i.append(_box(20, 20, 710, 70, 'var(--muted)', 'Who hands in work',
                  ['Web interface  ·  Avatar  ·  Channels (WhatsApp, mail, …)  ·  Terminal']))
    i.append(_box(20, 120, 710, 96, 'var(--brain)', 'AI Brain — the memory and the jobs',
                  ['Tasks  ·  Bugs  ·  Memories  ·  Wiki  ·  Time  ·  Audit trail  ·  Schedule',
                   'Speaks only MCP. Puts jobs down — never calls out.']))
    i.append(_box(20, 258, 345, 112, 'var(--cli)', 'ai-brain-harness — on your machine',
                  ['Host access: shell, files, SSH', 'device access = one person',
                   'rents claude -p / codex exec']))
    i.append(_box(385, 258, 345, 112, 'var(--nano)', 'NanoClaw — in a container',
                  ['no host access, on purpose', 'one channel = one chat',
                   'its own memory per group']))
    i.append(_pfeil(375, 90, 375, 118, 'hands in'))
    i.append(_pfeil(192, 218, 192, 256, 'fetches'))
    i.append(_pfeil(558, 218, 558, 256, 'receives'))
    i.append(_t(20, 392, 'Each layer can be replaced on its own. That is the difference from a program that does everything itself.',
                12, 'var(--muted)'))
    return huelle(750, 405, ''.join(i))

# ---------------------------------------------------------------- Gedaechtnis: Hermes vs. wir
def gedaechtnis():
    i = [_t(20, 20, 'Hermes', 15, 'var(--warn)', '700'),
         _t(400, 20, 'ai-brain-harness', 15, 'var(--cli)', '700')]
    i.append(_box(20, 34, 330, 86, 'var(--warn)', 'One machine, one person',
                  ['Memory lay on the disk,', 'under its own account.']))
    i.append(_box(20, 136, 330, 104, 'var(--warn)', 'The consequences',
                  ['Nobody else saw it.', 'Second person = second memory.',
                   'Machine gone = knowledge gone.']))
    i.append(_box(400, 34, 330, 86, 'var(--cli)', 'Only the tools of the trade stay local',
                  ['Credentials, token, sync state,', 'grants, run logs.']))
    i.append(_box(400, 136, 330, 104, 'var(--brain)', 'Knowledge goes to AI Brain',
                  ['Memories per project  ·  Wiki global', 'Tasks  ·  Bugs  ·  Time',
                   'with the person who wrote it attached.']))
    i.append(_pfeil(565, 120, 565, 134, '', 'var(--brain)'))
    i.append(_t(20, 268, 'The same machine, two people: two accesses, one shared project knowledge — each entry says who wrote it.',
                12, 'var(--muted)'))
    return huelle(750, 282, ''.join(i))

# ---------------------------------------------------------------- Mehrbenutzer
def mehrbenutzer():
    i = [_t(20, 20, 'One machine can hold several accesses — one per account', 14, 'var(--ink)', '700')]
    i.append(_box(20, 36, 215, 92, 'var(--cli)', 'Account agent-host',
                  ['~/.config/ai-brain-cli/', 'Access 587364a4', 'Owner: Alice']))
    i.append(_box(255, 36, 215, 92, 'var(--cli)', 'Account alice',
                  ['/home/alice/.config/…', 'Access 85649ea1', 'Owner: Alice']))
    i.append(_box(490, 36, 240, 92, 'var(--cli)', 'Laptop, account alice',
                  ['Access a53112c7', 'Owner: Alice', 'own selection, own runs']))
    i.append(_box(20, 186, 710, 92, 'var(--brain)', 'AI Brain — one truth for everyone',
                  ['Every access belongs to a PERSON. What a run writes carries that person.',
                   'Shared: project knowledge, tasks, wiki.   Per device: repository selection, run list, grants.']))
    for x in (127, 362, 610):
        i.append(_pfeil(x, 130, x, 184))
    return huelle(750, 292, ''.join(i))

# ---------------------------------------------------------------- Weg eines Auftrags
def auftragsweg():
    i = []
    stationen = [
        (20,  'Person', ['create a task', 'UI, avatar, channel']),
        (205, 'AI Brain', ['put down a job', 'for ONE machine']),
        (390, 'Machine', ['jobs / job', 'take it, atomically']),
        (575, 'Run', ['claude -p / codex', 'with host access']),
    ]
    for x, titel, zeilen in stationen:
        i.append(_box(x, 30, 155, 86, 'var(--brain)' if titel == 'AI Brain' else 'var(--cli)', titel, zeilen))
    for x in (175, 360, 545):
        i.append(_pfeil(x, 73, x + 29, 73))
    i.append(_pfeil(652, 120, 652, 150))
    i.append(_box(390, 152, 340, 68, 'var(--brain)', 'Result back',
                  ['completed or failed  ·  audit trail']))
    i.append(_pfeil(388, 186, 290, 186, 'reports'))
    i.append(_t(20, 244, 'AI Brain never calls out. The machine asks — so no workstation needs an open port.',
                12, 'var(--muted)'))
    return huelle(750, 258, ''.join(i))
