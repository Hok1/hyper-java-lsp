"""Generate measurement manifests from a pinned, read-only Hadoop checkout or synthetic stress input."""
from pathlib import Path
import hashlib, json, re, sys, subprocess
from collections import Counter, defaultdict

sha = "4d7825309348956336b8f06a08322b78422849b1"

def stress(root):
    def put(rel, text):
        p=root/rel
        p.parent.mkdir(parents=True,exist_ok=True)
        p.write_text(text,encoding='utf8',newline='\n')
    put('pom.xml','<project><modelVersion>4.0.0</modelVersion><groupId>scale</groupId><artifactId>java</artifactId><version>1</version></project>')
    put('src/main/resources/application.properties','sample.enabled=true\n')
    put('src/main/resources/mapper/Account.xml','<mapper namespace="s.Account"><select id="find">select 1</select></mapper>')
    for i in range(29994):
        n=f"T{i:05}"
        put(f'src/main/java/s/{n}.java',f'package s;\nclass {n} {{ int value{i}; }}\n')
    put('src/main/java/s/Account.java','package s;\ninterface Account { void find(Long id); }\n')
    put('src/main/java/s/YCaller.java','package s;\nclass YCaller { Account api; void f(Long id) { api.find(id); } }\n')
    put('src/main/java/s/ZImpl.java','package s;\nclass ZImpl implements Account { public void find(Long id) {} }\n')

def scan(root,synthetic):
    if synthetic:
        root.mkdir(parents=True,exist_ok=False)
        stress(root)
        names=sorted(p.relative_to(root).as_posix() for p in root.rglob('*') if p.is_file())
    else:
        def git(*args):
            return subprocess.check_output(['git','-C',root,*args])
        assert git('rev-parse','HEAD').decode().strip()==sha
        names=sorted(x.decode() for x in git('ls-files','-z').split(b'\0') if x)
    rows=[]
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
        rows.append(name)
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
    assert len(rows)==30000 if synthetic else len(rows)>10000
    (root.parent/(root.name+'.txt')).write_text(manifest,encoding='utf8',newline='\n')

for key in sys.argv[1:]:
    scan(Path('target/real')/key,key=='stress')
