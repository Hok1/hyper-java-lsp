"""Generate measurement manifests from a pinned, read-only Hadoop checkout."""
from pathlib import Path
import hashlib, json, re, sys, subprocess
from collections import Counter, defaultdict

sha = "4d7825309348956336b8f06a08322b78422849b1"

def scan(root):
    if root.name in ("hadoop","ruoyi"):
        def git(*args):
            return subprocess.check_output(['git','-C',root,*args])
        assert git('rev-parse','HEAD').decode().strip()==(sha if root.name=="hadoop" else "e7e155063cfd8d6993625835b5bd3910260cc981")
        names=sorted(x.decode() for x in git('ls-files','-z').split(b'\0') if x)
    rows=[]; stamps=bytearray()
    stats=defaultdict(Counter)
    coords=set()
    known=set()
    for name in names:
        p=root/name
        if p.suffix=='.java': k='java'
        elif p.name=='pom.xml': k='pom'
        elif p.suffix=='.xml': k='xml'
        elif re.fullmatch(r'application(?:-.*)?\.(?:properties|ya?ml)',p.name): k='config'
        else: continue
        assert not p.is_symlink() and p.resolve().is_relative_to(root.resolve())
        data=p.read_bytes()
        try: text=data.decode('utf-8')
        except UnicodeError:
            print("SKIP invalid UTF8",name)
            continue
        rows.append(name);stamps.extend(hashlib.sha256(data).digest())
        stats[k].update(files=1,bytes=len(data),lines=data.count(b'\n')+int(bool(data and not data.endswith(b'\n'))))
        if k=='pom':
            def value(block,tag):
                m=re.search('<'+tag+'>([^<]+)</'+tag+'>',block)
                return m[1].strip() if m else ''
            clean=re.sub('<!--.*?-->','',text,flags=re.S)
            direct=re.sub('<parent>.*?</parent>','',clean,flags=re.S).split('<dependencies>')[0]
            known.add(value(direct,'artifactId'))
            for d in re.findall('<dependency>(.*?)</dependency>',clean,re.S):
                coords.add((value(d,'groupId'),value(d,'artifactId')))
        if name.endswith(('/util/Clock.java','/util/SystemClock.java','/util/ControlledClock.java','/s/Account.java','/s/ZImpl.java','/s/YCaller.java')):
            for i,line in enumerate(text.splitlines()):
                if re.search(r'\b(Clock|SystemClock|ControlledClock|getTime|find)\b',line):
                    print("ANCHOR",name,i+1,line.strip()[:120])
    ext=[x for x in coords if x[1] and x[1] not in known and '$' not in ''.join(x)]
    manifest='\n'.join(rows)+'\n'
    print('STATS',root.name,len(rows),dict(stats),'uniquePomArtifactIds',len(known-{''}),'literalNonlocalGA',len(ext),'unresolvedGA',sum('$' in ''.join(x) for x in coords),'externalLoaded=0')
    print('TAIL',rows[-3:],hashlib.sha256(manifest.encode()).hexdigest())
    if root.name=="hadoop": assert len(rows)==12509
    (root.parent/(root.name+".bin")).write_bytes(stamps)
    (root.parent/(root.name+'.txt')).write_text(manifest,encoding='utf8',newline='\n')

for key in sys.argv[1:]:
    scan(Path('target/real')/key)
