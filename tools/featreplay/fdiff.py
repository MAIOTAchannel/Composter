import sys,re
def norm(s):
    m=re.match(r'([^\[]+)(?:\[(.*)\])?$',s)
    n,p=m.group(1),m.group(2)
    if not p: return n
    return n+'['+','.join(sorted(p.split(',')))+']'
def load(path,prefix_skip=False):
    w=[];head=''
    started = not prefix_skip
    for line in open(path):
        line=line.rstrip('\n')
        if line.startswith('ours placed') or line.startswith('vanilla placed'):
            head=line; started=True; continue
        if started and line.startswith('w '):
            t=line.split(' ',4); w.append((int(t[1]),int(t[2]),int(t[3]),norm(t[4])))
    return head,w
def before_state(path):
    """Block states of the dumped box before the feature ran."""
    L=open(path).read().split('\n'); i=0; box=None; pal=[]
    while i<len(L):
        t=L[i].split(' ')
        if t[0]=='box': box=list(map(int,t[1:7]))
        if t[0]=='palette':
            n=int(t[1]); pal=[norm(p) for p in L[i+1:i+1+n]]; i+=n
        if t[0]=='data': i+=1; break
        i+=1
    x0,y0,z0,x1,y1,z1=box
    rows=[r.split() for r in L[i:i+(y1-y0+1)]]
    def get(x,y,z):
        if not (x0<=x<=x1 and y0<=y<=y1 and z0<=z<=z1): return None
        return pal[int(rows[y-y0][(z-z0)*(x1-x0+1)+(x-x0)])]
    return get
ho,o=load(sys.argv[1],True); hv,v=load(sys.argv[2])
FINAL=len(sys.argv)>3 and sys.argv[3]=='--final'
print(ho,'|',hv,'| ours',len(o),'vanilla',len(v))
for i in range(0 if FINAL else max(len(o),len(v))):
    a=o[i] if i<len(o) else None; b=v[i] if i<len(v) else None
    if a!=b:
        print('first difference at write',i)
        for j in range(max(0,i-3),min(i+12,max(len(o),len(v)))):
            print(j,'ours',o[j] if j<len(o) else None,' vanilla',v[j] if j<len(v) else None)
        break
else: print('identical' if not FINAL else 'sequence not compared')
# final state compare
fo={};fv={}
_bs=before_state(sys.argv[1])
for x,y,z,s in o:
    if FINAL and _bs(x,y,z)==s and (x,y,z) not in fo: continue
    fo[(x,y,z)]=s
for x,y,z,s in v: fv[(x,y,z)]=s
# --final compares the resulting blocks: a position one side never wrote keeps its box state
# (vanilla templates rewrite unchanged blocks, ours may skip them).
eff=(lambda f,k: f.get(k, _bs(*k))) if FINAL else (lambda f,k: f.get(k))
d=[k for k in set(fo)|set(fv) if eff(fo,k)!=eff(fv,k)]
print('final-state differences',len(d))
for k in sorted(d)[:15]: print(' ',k,'ours',fo.get(k),'vanilla',fv.get(k))
