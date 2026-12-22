"""One-off: prove the split kept every line, feature, and slice of SOURCE. Usage: verify.py SOURCE"""
import re,os,sys,collections,glob
def norm(line,base):
    def f(m):
        u=m[1]
        if '://' in u: return m[0]
        p,_,h=u.partition('#')
        return ']('+os.path.normpath(os.path.join(base,p or 'ROADMAP.md'))+'#'+h+')'
    return re.sub(r'\]\(([^)\s]+)\)',f,line.rstrip())
old=open(sys.argv[1]).read().split('\n')
s=old.index('## Milestones'); 
O=collections.Counter(); indent={}
sec=None
for l in old[s:]:
    if l.startswith('## ') or l.startswith('### '): sec=l; continue
    if not l.strip(): continue
    if sec=='## Deliverables':
        if re.match(r'- \[.\] \*\*E',l): continue
        l=l[2:]
    O[norm(l,'spec')]+=1
N=collections.Counter()
for p in glob.glob('spec/roadmap/**/*.md',recursive=True)+['spec/ROADMAP.md','spec/tech/config.md']:
    for l in open(p).read().split('\n'):
        if l.strip(): N[norm(l,os.path.dirname(p))]+=1
miss=O-N
print('old lines',sum(O.values()),'missing',len(miss)); [print('  ',k[:160]) for k in miss]
# structure: each feature owns the same slices, in the right epic
def tree(lines,ep=None,off=0):
    t={};f=None
    for l in lines:
        if m:=re.match(r'(?:- \[.\] \*\*|# )(E\d+) — ',l): ep=m[1]
        elif m:=re.match(' '*off+r'- \[(.)\] \*\*(F\d+)',l): f=m[2];t[f]=(ep,m[1],[])
        elif f and (m:=re.match(' '*(off+2)+r'- \[(.)\] \*\*(S\d+)',l)): t[f][2].append(m[1]+m[2])
    return t
a=tree(old[old.index('## Deliverables'):old.index('## Deferred')],off=2); b={}
for p in glob.glob('spec/roadmap/*/*.md'): b|=tree(open(p).read().split('\n'))
print('features',len(a),len(b),'slices',sum(len(v[2]) for v in a.values()),'tree equal',a==b)
bad=0
for p in glob.glob('spec/**/*.md',recursive=True)+['AGENTS.md','evals/benchmark/README.md']:
    for l in open(p):
        for u in re.findall(r'\]\(([^)\s]+)\)',l):
            if '://' in u or u.startswith(('mailto','#')): continue
            f,_,h=u.partition('#'); q=os.path.join(os.path.dirname(p),f)
            if not os.path.exists(q): bad+=1;print('BROKEN',p,u)
            elif h and ('ROADMAP' in u or 'config-keys' in u):
                heads=[re.sub(r'[^\w\- ]','',x.lstrip('#').strip().lower()).replace(' ','-') for x in open(q) if x.startswith('#')]
                if h not in heads: bad+=1;print('ANCHOR',p,u)
print('bad links',bad)
