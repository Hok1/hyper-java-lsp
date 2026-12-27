import sys,subprocess,struct,zlib,json,time,sqlite3,re,pathlib
def start():
    db=sqlite3.connect(':memory:')
    db.execute("pragma page_size=4096")
    db.execute("pragma max_page_count=8138")
    db.execute("create table shared_facts_v1(uri TEXT NOT NULL,provider TEXT NOT NULL,version INTEGER NOT NULL,config TEXT NOT NULL,source BLOB NOT NULL,payload BLOB NOT NULL,checksum BLOB NOT NULL,PRIMARY KEY(uri,provider)) WITHOUT ROWID")
    return db
keys='kind name owner line col end call args symbol_id parent_id range selection signature parameter_types return_type start character doc uri version pkg imports rows parents bounds vars eligible unreliable gap arguments top_level self_calls inheritable syntax_gap competing_imports uses builders nested base chains types qualified_generic_sites wildcard_scopes beans injections accessors routes sites method class field interface boolean void int long String java.lang.String java.lang.Object java.lang.Long'.split()
shapes=[tuple(keys[:8]),tuple(keys[8:10]+keys[1::-1]+keys[10:15]),('start','end'),('line','character'),('line','col','end')]
def codec(strings):
    out=bytearray()
    ids=dict(zip(strings,range(len(strings))))
    def put(n):
        while n>=128:
            out.append(n&127|128)
            n>>=7
        out.append(n)
    def encode(x):
        if x is None:out.append(0)
        elif type(x)==bool:out.append(1+int(x))
        elif type(x)==int:
            assert x>=0
            put(12+2*x)
        elif type(x)==str:
            i=ids.get(x)
            if i is not None:put(13+2*i)
            else:
                ids[x]=len(ids)
                v=x.encode()
                out.append(3)
                put(len(v))
                out.extend(v)
        elif type(x)==list:
            out.append(4)
            put(len(x))
            for v in x: encode(v)
        else:
            assert type(x)==dict
            ks=tuple(x)
            if ks in shapes:
                out.append(6+shapes.index(ks))
                for v in x.values():encode(v)
            else:
                out.append(5)
                put(len(x))
                for k,v in x.items():encode(k);encode(v)
    return encode,out
def unpack(raw,strings):
    pos=0
    table=strings.copy()
    def get():
        nonlocal pos
        n=0
        s=0
        while True:
            b=raw[pos];pos+=1
            n|=(b&127)<<s
            if b<128:return n
            s+=7
    def dec():
        nonlocal pos
        n=get()
        if n>=12:return table[(n-13)//2] if n&1 else (n-12)//2
        if n<3:return (None,False,True)[n]
        if n==3:
            l=get()
            v=raw[pos:pos+l].decode()
            pos+=l
            table.append(v)
            return v
        if n==4:return [dec() for _ in range(get())]
        if n==5:return {dec():dec() for _ in range(get())}
        return {k:dec() for k in shapes[n-6]}
    obj=dec()
    assert pos==len(raw)
    return obj
def restore(obj):
    route,u,file=[json.dumps(x,ensure_ascii=False,separators=(',',':')).encode() for x in obj]
    return struct.pack('<II',8+len(route)+len(u),8+len(route))+route+u+file
def tiny(x):
    z=zlib.compressobj(6,zlib.DEFLATED,-15)
    return z.compress(x)+z.flush()
variants=['deflate','compact','source']
db={k:start() for k in variants}
sizes={k:0 for k in variants}
ns={k:0 for k in variants}
counts={k:0 for k in variants}
full=set()
total=0
rows=0
mx=0
proc=subprocess.Popen([sys.argv[1],'scale','--exact','--nocapture'],stdout=subprocess.PIPE)
for line in proc.stdout:
    if b'ROW ' not in line:
        if line.startswith(b'FACTS'):print(line.decode().strip())
        continue
    _,uri,h=line[line.index(b"ROW "):].split()
    uri=uri.decode()
    buf=bytes.fromhex(h.decode())
    total+=len(buf)
    mx=max(mx,len(buf))
    a,b=struct.unpack_from('<II',buf)
    obj=[json.loads(buf[8:b]),json.loads(buf[b:a]),json.loads(buf[a:])]
    source=(pathlib.Path('target/real/hadoop')/uri.removeprefix('file:///fixture/').replace('%20',' ').replace('%23','#')).read_bytes()
    def dictionary():
        return list(dict.fromkeys(keys+[uri]+re.findall('[a-zA-Z_$][a-zA-Z_$0-9]*',source.decode())))
    rows+=1
    for k in variants:
        if k=='deflate': data=tiny(buf)
        else:
            encode,out=codec(keys if k=='compact' else dictionary())
            encode(obj)
            data=tiny(out)
        t=time.perf_counter_ns()
        unpacked=zlib.decompress(data,-15)
        value=unpacked if k=='deflate' else unpack(unpacked,keys if k=='compact' else dictionary())
        ns[k]+=time.perf_counter_ns()-t
        assert (value if k=='deflate' else restore(value))==buf,rows
        sizes[k]+=len(data)
        if k not in full:
            try:
                db[k].execute("INSERT INTO shared_facts_v1 VALUES (?,?,?,?,?,?,?)",(uri,'java',11,'java:tree-sitter-java-0.23.5:null',bytes(32),data,bytes(32)))
                db[k].commit()
                counts[k]+=1
            except sqlite3.OperationalError as err:
                if err.sqlite_errorcode!=sqlite3.SQLITE_FULL:raise
                full.add(k)
    if rows%2000==0:print('PROGRESS',rows,sizes,counts,flush=True)
assert proc.wait()==0 and rows==11992
print('TOTAL',rows,total,mx,sqlite3.sqlite_version)
for k in variants:
    assert counts[k]==db[k].execute('select count(*) from shared_facts_v1').fetchone()[0]
    print('CODEC',k,'bytes',sizes[k],'roundtrip',rows,'decode_ns',ns[k],'written',counts[k],'db_bytes',4096*db[k].execute('pragma page_count').fetchone()[0])
