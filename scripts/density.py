# Isolated size experiment. Never part of the production codec or Core.
import sys, json, struct, subprocess, zlib, sqlite3, collections, tempfile, pathlib
def var(out, x):
    assert x >= 0
    while x >= 128:
        out.append(128 | (x & 127))
        x >>= 7
    out.append(x)

def pack(items, uri):
    names={uri:0}
    out=bytearray()
    def enc(x):
        if x is None: out.append(0)
        elif type(x)==bool: out.append(1+int(x))
        elif type(x)==int: var(out,x*8+3)
        elif type(x)==str:
            if x in names: var(out, names[x]*8+4)
            else:
                b=x.encode()
                names[x]=len(names)
                var(out,len(b)*8+5)
                out.extend(b)
        elif type(x)==list:
            var(out,len(x)*8+6)
            for v in x: enc(v)
        elif type(x)==dict:
            var(out,len(x)*8+7)
            for k,v in x.items(): enc(k); enc(v)
        else: raise TypeError()
    enc(items)
    return zlib.compress(out,6)

def unpack(data, uri):
    names=[uri]
    b=iter(zlib.decompress(data))
    def dec():
        v=shift=0
        while True:
            n=next(b)
            v|=(n&127)<<shift
            if n<128: break
            shift+=7
        n,tag=divmod(v,8)
        if tag<3: return (None,False,True)[tag]
        if tag==3: return n
        if tag==4: return names[n]
        if tag==5:
            names.append(bytes(next(b) for _ in range(n)).decode())
            return names[-1]
        if tag==6: return [dec() for _ in range(n)]
        return {dec():dec() for _ in range(n)}
    got=dec()
    assert next(b,None) is None
    return got

def strings(x):
    if isinstance(x,str): yield x
    elif isinstance(x,list):
        for v in x: yield from strings(v)
    elif isinstance(x,dict):
        for v in x.values(): yield from strings(v)

def canonical(x):
    return json.dumps(x,ensure_ascii=False,separators=(',',':')).encode()

stats=collections.Counter()
with tempfile.TemporaryDirectory() as t:
    db=sqlite3.connect(pathlib.Path(t)/'trial.db')
    db.execute('PRAGMA page_size=8192')
    db.execute('CREATE TABLE trial(uri TEXT,provider TEXT,version INTEGER,config TEXT,source BLOB,payload BLOB,checksum BLOB,PRIMARY KEY(uri,provider)) WITHOUT ROWID')
    p=subprocess.Popen([sys.argv[1],'scale','--exact','--nocapture'],stdout=subprocess.PIPE)
    pipe=p.stdout
    while line:=pipe.readline():
        if not line.startswith(b'FACT '): continue
        _,uri,size=line.decode().split()
        data=pipe.read(int(size))
        assert len(data)==int(size)
        end,r=struct.unpack('<II',data[:8])
        sections=[data[8:r],data[r:end],data[end:]]
        parsed=[json.loads(s) for s in sections]
        common=set(strings(parsed[1])) & set(strings(parsed[2]))
        stats['shared_string_bytes_once_per_file']+=sum(len(x.encode()) for x in common)
        whole=pack(parsed,uri)
        assert [canonical(x) for x in unpack(whole,uri)]==sections
        parts=[pack(v,uri) for v in parsed]
        for part,raw in zip(parts,sections):
            assert canonical(unpack(part,uri))==raw
        stats.update(files=1,json=len(data),deflate=len(zlib.compress(data)),whole=len(whole),split=sum(map(len,parts))+8,unit=len(parts[1]),structure=len(parts[2]))
        db.execute("insert into trial values(?, 'java', 11, 'java:tree-sitter-java-0.23.5:null',zeroblob(32),?,zeroblob(32))",(uri,whole))
        if stats['files']%32==0:
            db.commit()
            if db.execute('pragma page_count').fetchone()[0]*8192<=33333333:
                stats['last_fitting_prefix']=stats['files']
    assert p.wait()==0
    db.commit()
    stats['sqlite_payload_table']=db.execute('pragma page_count').fetchone()[0]*8192
    db.close()
    print('CAPACITY',dict(stats))
    assert stats['files']==11992
