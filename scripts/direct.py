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
p.write_text(s,encoding="utf8")
