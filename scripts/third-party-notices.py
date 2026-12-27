#!/usr/bin/env python3
"""Rebuild THIRD-PARTY-NOTICES.txt from the locked dependencies. Run after changing them, once
`cargo build` has fetched the crates for both platforms (`cargo fetch --locked`):

    python3 scripts/third-party-notices.py . THIRD-PARTY-NOTICES.txt THIRD-PARTY-NOTICES.txt

For the community server, the first argument is `server` and the other two are `server/THIRD-PARTY-NOTICES.txt`.
Everything above the dependency index is kept as it is.
"""
import glob,hashlib,os,re,subprocess,sys,json
tree,old,out=sys.argv[1:]
R=glob.glob(os.path.expanduser('~/.cargo/registry/src/*/'))[0]
pk=set()
for t in ('x86_64-unknown-linux-gnu','x86_64-pc-windows-msvc'):
    o=subprocess.run(['cargo','tree','--locked','-e','normal','--target',t,'--prefix','none','-f','{p}|{l}'],cwd=tree,capture_output=True,text=True,check=True).stdout
    for l in o.splitlines():
        l=l.replace(' (*)','').strip()
        if not l: continue
        p,lic=l.split('|'); n,v=p.split()[:2]
        if n not in ('star-map-companion','star-map-server'): pk.add((n,v[1:],lic))
text=open(old).read(); head=text[:text.index('LOCKED DEPENDENCY INDEX')]
pat=re.compile(r'^(licen[cs]e|copying|copyright|notice|unlicense)',re.I)
rows=[];texts={}
for n,v,lic in sorted(pk):
    d=f'{R}{n}-{v}'; fs=sorted(f for f in os.listdir(d) if pat.match(f) and os.path.isfile(f'{d}/{f}'))
    if not fs: print('NO LICENCE FILE',n,v,lic,[f for f in os.listdir(d)])
    rows.append(f'{n}\t{v}\t{lic}\t{", ".join(fs)}')
    for f in fs:
        b=open(f'{d}/{f}','rb').read(); h=hashlib.sha256(b).hexdigest(); texts.setdefault(h,[b,[]])[1].append(f'Source: {n} {v}: {f}')
body='LOCKED DEPENDENCY INDEX\n\nPackage\tVersion\tDeclared license expression\tIncluded source files\n'+'\n'.join(rows)+'\n\nLICENSE AND NOTICE TEXTS\n'
for i,(h,(b,src)) in enumerate(texts.items(),1):
    body+=f'\n[{i}] SHA-256 {h}\n'+'\n'.join(src)+'\n\n'+'\n'.join(l.rstrip() for l in b.decode().rstrip().splitlines())+'\n\n'
open(out,'w').write((head+body).rstrip()+'\n')
