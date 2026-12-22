"""One-off: split a single-file ROADMAP.md into spec/roadmap/. Usage: split.py SOURCE SPEC_DIR

Kept only until PR 102, which rewrites the single file, is on main. Then:
1. merge main here, taking main's ROADMAP.md, and copy that file aside as SOURCE;
2. delete spec/roadmap/, run this, then `task spec:roadmap`;
3. put the printed notes under "Config keys by roadmap feature" in spec/tech/config.md;
4. run `verify.py SOURCE` from the repository root; it must report nothing missing;
5. point scripts/spec-lint.py at spec/roadmap/ and add the roadmap check to `task invariants`;
6. delete this directory.
"""
import re, sys
from pathlib import Path
src, spec = Path(sys.argv[1]).read_text(), Path(sys.argv[2])
SLUG = dict(E1='core',E2='cli',E3='tui',E4='execution',E5='plugins',E6='evals',E7='desktop',E8='web',E9='editor',E10='release',E11='sdk',E12='review-remediation')
def section(name, nxt):
    return src.split(f'\n{name}\n',1)[1].split(f'\n{nxt}\n',1)[0].strip('\n')
howto=section('## How to read this','## Milestones'); miles=section('## Milestones','## Deliverables')
deliv=section('## Deliverables','### Configuration ownership notes'); notes=section('### Configuration ownership notes','## Deferred')
deferred=section('## Deferred','## Boundaries'); bounds=src.split('\n## Boundaries\n',1)[1].strip('\n')
def relink(t, up):
    def f(m):
        u=m[1]
        if '://' in u: return m[0]
        if u.startswith('#'): return f']({up}ROADMAP.md{u})'
        return f']({up}{u})'
    return re.sub(r'\]\(([^)\s]+)\)', f, t)
def front(title, desc):
    return f'---\ntype: Roadmap\ntitle: "{title}"\ndescription: "{desc}"\ntags: [spec, roadmap]\nstatus: draft\ngenerated: {{ by: "claude-code/1.0", at: "2026-12-22T00:00:00Z" }}\n---\n\n'
R=spec/'roadmap'
for d in ('open','delivered'): (R/d).mkdir(parents=True,exist_ok=True)
(R/'milestones.md').write_text(front('Servo milestones','What each milestone requires, and the exit gates that close it.')+'# Milestones\n\n**Index**: [Roadmap](../ROADMAP.md)\n\n'+relink(miles,'../')+'\n')
epics=[]; block=None
for l in deliv.split('\n'):
    if m:=re.match(r'- \[[ x]\] \*\*(E\d+) — (.*)\*\*$',l): epics.append((m[1],m[2],{'open':[],'delivered':[]})); block=None; continue
    if not l.strip(): continue
    assert l.startswith('  '), l
    if m:=re.match(r'  - \[([ x])\] \*\*F',l): block=[]; epics[-1][2]['delivered' if m[1]=='x' else 'open'].append(block)
    block.append(l[2:])
for i,name,st in epics:
    fn=f'e{int(i[1:]):02}-{SLUG[i]}.md'
    for s,o in (('open','delivered'),('delivered','open')):
        if not st[s]: continue
        head=front(f'{i} {name}: {s}',f'{"Unfinished" if s=="open" else "Finished"} features and slices of the {name} epic.')
        other=f' · **{o.capitalize()}**: [{fn}](../{o}/{fn})' if st[o] else ''
        body='\n'.join('\n'.join(b) for b in st[s])
        (R/s/fn).write_text(f'{head}# {i} — {name}: {s}\n\n**Index**: [Roadmap](../../ROADMAP.md){other}\n\n{relink(body,"../../")}\n')
(R/'index.md').write_text('''# Roadmap files

The text behind the [roadmap index](../ROADMAP.md), which names the file each open
feature and each epic is in. Read the index first, then one file.

* [Milestones](milestones.md) - What each milestone requires, and the exit gates that close it.
* `open/` - Unfinished features and their slices, one file per epic.
* `delivered/` - Finished features and the evidence for them, one file per epic.
''')
a=howto.index('- **Structure.**'); b=howto.index('- **Milestones**')
structure='''- **Structure.** Deliverables are **Epic → Feature → Slice**, in one file per epic
  under `roadmap/open/` and `roadmap/delivered/`. A slice is checked when the
  checkout holds its evidence; a feature is checked when all its slices are, and an
  epic is complete when it has no open features.
'''
howto=howto[:a]+structure+howto[b:]
idx=f'''---
type: Roadmap
title: Servo roadmap
description: "The delivery index: every open feature, the milestones, and the file that holds each epic's features and slices."
tags: [spec, roadmap]
status: draft
generated: {{ by: "copilot-cli/1.0.124-3", at: "2026-12-13T05:30:00Z" }}
---

# Servo roadmap

This is the delivery index. The [PRD](PRD.md) owns outcomes and scope, the
[architecture](ARCHITECTURE.md) and [topic specs](tech/index.md) own contracts,
the [feature requirements](product/requirements.md) own acceptance criteria, and
the [ADRs](adr/index.md) record decisions.

## Find what you need

- **Work to pick up:** the [open features](#deliverables) table, then the one file
  its ID links to.
- **One ID, open or delivered:** `grep -rn 'F49' spec/roadmap`.
- **What closes a milestone:** [roadmap/milestones.md](roadmap/milestones.md).

Do not read `roadmap/delivered/` through: it is evidence for finished work, and the
[topic specs](tech/index.md) own how that work behaves.

## Update it

- **Finish a feature:** check its slices and its box, then move its whole block from
  `roadmap/open/` to the same file name under `roadmap/delivered/`. A partly
  finished feature stays whole in `open/`.
- **Add an item:** `task spec:roadmap` prints the next free IDs in this checkout.
  Other branches may already hold them, so check again after merging `main`.
- **After any edit under `roadmap/`:** run `task spec:roadmap`. It rewrites the three
  tables below from those files, so never edit a table by hand, and settle a merge
  conflict in one by running it. `task spec:validate` fails on a stale table.

## How to read this

{howto}

## Milestones

The `Requires` lists and exit gates are in [roadmap/milestones.md](roadmap/milestones.md).

<!-- generated:milestones -->
<!-- /generated:milestones -->

## Deliverables

Every open feature, by priority:

<!-- generated:open -->
<!-- /generated:open -->

The file for each epic, by the number of features in it:

<!-- generated:epics -->
<!-- /generated:epics -->

## Deferred

{deferred}

## Boundaries

{bounds}
'''
(spec/'ROADMAP.md').write_text(idx)
print(notes)
