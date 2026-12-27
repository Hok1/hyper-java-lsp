from pathlib import Path
p=Path('target/app/src/adapter/hosted/plan.rs')
s=p.read_text(encoding="utf8")
def patch(a,b):
    global s
    assert s.count(a)==1,a
    s=s.replace(a,b)
patch('let start = Instant::now();','let light=std::env::var("EXTRACT").unwrap()=="direct";let mut input_stamps=Stamps::new();let start=Instant::now();')
patch('let unit=crate::java::from_tree(&tree,&snap.text);','let unit=if light{crate::java::field_candidates(&tree,&snap.text)}else{crate::java::from_tree(&tree,&snap.text)};')
for a in ['let snap=h.read("S",&u).unwrap();','let snap = h.read("S", &u).unwrap();']:
    patch(a,a+'input_stamps.insert(u.clone(),digest(snap.text.as_bytes()).unwrap());')
patch('store(&rows,&pool,&files)','store(&rows,&pool,&input_stamps)')
patch('    files: &Inputs,','    input_stamps: &Stamps,')
patch('digest(files.read(uri).unwrap().as_bytes()).unwrap()','input_stamps[uri]')
for tail in ['','-journal']:
    s=s.replace('"target/fields.sqlite'+tail+'"','format!("target/{}-fields.sqlite'+tail+'",std::env::var("EXTRACT").unwrap())')
patch('drop(db);','drop(db);let reopen=Instant::now();')
patch('    (db, stamps, kinds, restored)','    println!("FIELDS reopen_verify_us={}",reopen.elapsed().as_micros());(db, stamps, kinds, restored)')
patch('    let pool=restored;','    if !light{return;} let pool=restored;')
# Stream at most 32 projected records to the shared-schema experiment.
def cut(a,b):
    i=s.index(a)
    return s[i:s.index(b,i)]
start=cut('    let mut db = open_db();','    let mut it = rows.iter()')
flush=cut('    let mut it = rows.iter()', '    let mut dict = vec![];')
finish=cut('    let mut dict = vec![];', '    let first = rows.keys()')
finish=finish.replace('t.elapsed().as_micros()', 'write_us+t.elapsed().as_micros()')
finish=finish.replace('for (uri, expected) in rows {','for uri in stamps.keys() {')
finish=finish.replace(cut('            assert_eq!(\n                &fetch(raw, uri,','        }\n        assert!(cursor.next()'), '            fetch(raw, uri, &stamps, &restored, &kinds).unwrap();\n')
guard=s[s.index('    let first = rows.keys()'):s.index('(db, stamps, kinds, restored)\n}')]
guard=guard.replace('rows.keys().next().unwrap()', '&files.paths.keys().next().unwrap().clone()').replace('rows.len()', 'stamps.len()')
s=s[:s.index('fn store(\n')]
patch('    for u in paths {',start+'''
    let mut tail=None;
    let mut gaps=0usize;
    let mut write_us=0u128;
    let mut dirs=0usize;
    let total_inputs=paths.len();
    for u in paths {''')
patch('        rows.insert(u, record(&mut pool, unit, &mut sizes));','''
        let row=record(&mut pool, unit, &mut sizes);
        if let Some(d)=row.decls.last(){tail=Some(pool.v[d.0 as usize].clone());}
        gaps+=row.gap as usize;
        dirs+=1+size(row.decls.len() as u32)+size(row.names.len() as u32)+size(row.parents.len() as u32)+size(row.base.len() as u32);
        rows.insert(u,row);
        assert!(rows.len()<=32);
        if rows.len()==32 || visited==total_inputs {
            let t=Instant::now();
            let pool=&pool;
'''+flush+'''
            rows.clear();
            input_stamps.clear();
            write_us+=t.elapsed().as_micros();
        }''')
patch(cut('    let dirs: usize = rows','    let uris: usize'), '    assert!(rows.is_empty());\n')
patch('let uris: usize = rows.keys()', 'let uris: usize = stamps.keys()')
patch('        rows.len(),\n        rows.values().filter(|r| r.gap).count(),','        stamps.len(),gaps,')
patch('    let (db, stamps, kinds, restored)=store(&rows,&pool,&input_stamps);','    let t=Instant::now();\n'+finish+guard)
patch(cut('    let tail = rows','    let absent = '),'    let tail=tail.unwrap();\n')
patch('    let mut verified=0;', '    std::fs::write(format!("target/{}.ready",std::env::var("EXTRACT").unwrap()),b"done").unwrap();let mut verified=0;')
patch('    let mut chunks=vec![];','    let mut counts=vec![0usize;restored.v.len()];let mut chunks=vec![];')
patch('            if oracle_pool.v[name as usize]', '            counts[name as usize]+=1;if oracle_pool.v[name as usize]')
patch(cut('        rows.values().flat_map','    }).collect();\n    drop(rows);'), '        pool.v.iter().zip(&counts).filter(|(k,_)|k.to_lowercase().contains(&key)).map(|(_,n)|*n).sum::<usize>()\n')
p.write_text(s,encoding="utf8")
