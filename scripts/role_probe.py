from pathlib import Path
import os
assert os.environ['GITHUB_ACTIONS']=='true'
p=Path("src/adapter/hosted.rs")
s=p.read_text(encoding="utf8")
s=s.replace('if !unit.parents.is_empty() || !unit.base.is_empty(){keys.insert("E".into());}', '''
        for parent in unit.parents.values().flatten().chain(unit.base.values()){
            keys.insert(format!("P/{parent}"));
        }
''')
s=s.replace('keys.push("E".into());','')
s=s.replace('let mut paths=index.candidates(r.revision,c,&keys)?;', 'let paths=index.candidates(r.revision,c,&keys)?;')
s=s.replace('let paths=index.candidates(r.revision,c,&keys)?;', '''
    let mut paths=index.candidates(r.revision,c,&keys)?.into_iter().collect::<std::collections::BTreeSet<_>>();
    // All saved files were released before binding. Reconsider every session overlay,
    // even where persisted keys contain no match, before expanding inheritance.
    paths.extend(h.list());
    if r.operation==Operation::Implementation {
        // No projection for a file is never evidence that its edges are absent.
        // Expand every wildcard Java URI as well as every parent-key hit.
        if std::env::var("PAIR").unwrap()=="four" {
        let mut todo=vec![format!("P/{}",m.owner)];
        let mut probes=0;let mut expanded=std::collections::BTreeSet::new();
        let mut scan=paths.iter().filter(|uri|uri.ends_with(".java")).cloned().collect::<Vec<_>>();
        loop {
            probes+=todo.len();scan.extend(index.candidates(r.revision,c,&todo)?);
            todo.clear();
            for uri in scan.drain(..) {
                if c.cancelled(){return Err(Error::Cancelled);}
                if !expanded.insert(uri.clone()){continue}
                let row=shared.scan_unit(h,&r.session_id,&uri,c)?;
                paths.insert(uri);
                for child in row.parents.keys().chain(row.base.keys()){
                    todo.push(format!("P/{child}"));
                }
            }
            if todo.is_empty(){break}
            todo.sort_unstable();todo.dedup();
        }
        println!("PROBES broad_keys={probes} files={}",expanded.len());
        }else{
        let mut frontier=vec![m.owner.to_string()];
        let mut known=std::collections::BTreeSet::from([m.owner.to_string()]);
        let mut expanded=std::collections::BTreeSet::new();
        let mut edges=std::collections::BTreeMap::<String,Vec<String>>::new();
        let mut scan=paths.iter().filter(|uri|uri.ends_with(".java")).cloned().collect::<Vec<_>>();
        let mut probes=0;
        while !frontier.is_empty() {
            let todo=frontier.iter().map(|n|format!("P/{n}")).collect::<Vec<_>>();
            probes+=todo.len();
            scan.extend(index.candidates(r.revision,c,&todo)?);
            for uri in scan.drain(..) {
                if c.cancelled(){return Err(Error::Cancelled);}
                if !expanded.insert(uri.clone()){continue}
                let row=shared.scan_unit(h,&r.session_id,&uri,c)?;
                paths.insert(uri);
                for (child,parents) in &row.parents{
                    for parent in parents{
                        edges.entry(parent.clone()).or_default().push(child.clone());
                    }
                }
                for (child,parent) in &row.base{
                    edges.entry(parent.clone()).or_default().push(child.clone());
                }
            }
            // Every uncovered file was included in the initial wildcard set.
            // Later hits can include intermediate classes unrelated to the
            // current owner. Retain edges, but only query reachable parents.
            let mut next=Vec::new();
            for parent in frontier {
                for child in edges.remove(&parent).unwrap_or_default(){
                    if known.insert(child.clone()){next.push(child)}
                }
            }
            frontier=next;
        }
        println!("PROBES owner_keys={probes} files={}",expanded.len());
    }
    }
    let mut paths=paths.into_iter().collect::<Vec<_>>();
''')
s=s.replace('keys.insert(format!("R/{}",site.name));','''keys.insert(format!("R/{}",site.name));
            keys.insert(format!("Q/{}/{}",site.name,site.owner));''')
s=s.replace('for (_,key,_) in unit.accessors.keys()', '''for i in unit.competing_imports.keys(){
            keys.insert(format!("C/{}",unit.sites[*i].name));
        }
        for (_,key,_) in unit.accessors.keys()''')
s=s.replace('keys.push(format!("R/{}",m.name));','''let pos=r.position.as_ref().unwrap();
            let (i,site)=super::site_at(&unit,pos.line,pos.character as usize).unwrap();
            if std::env::var("PAIR").unwrap()=="baseline" || site.call || unit.competing_imports.contains_key(&i){
                keys.push(format!("R/{}",m.name));
            } else {
                keys.push(format!("Q/{}/{}",m.name,m.owner));
                keys.push(format!("C/{}",m.name));
            }''')
assert 'Q/{}/{}' in s and 'C/{}' in s
assert 'P/{parent}' in s and 'P/{child}' in s and 'keys.push("E"' not in s
p.write_text(s,encoding="utf8")
p=Path('scripts/mixed.inc')
s=p.read_text().replace('    println!("MANAGED parses=', '''
    if mode!="holes" {
        for (op,uri,pos,n) in [
            ("definition",&caller,caller_pos,1),
            ("implementation",&api,api_pos,3),
            ("references",&api,api_pos,200)
        ] {
            let q=request(op,uri,pos,h.revision());
            let mut times=Vec::new();
            let reads=files.reads.load(Relaxed);
            let hits=rt.cache_stats().unwrap().hits;
            VISITS.store(0,Relaxed);BYTES.store(0,Relaxed);
            for _ in 0..20 {
                let start=Instant::now();
                let result=collect(&p,&h,&q,&c);
                times.push(start.elapsed().as_micros());
                assert_eq!(result.status,Status::Ok);
                assert!(result.complete);
                assert_eq!(result.items.len(),n);
                assert_eq!(result.next_cursor.is_some(),op=="references");
            }
            let mut sorted=times.clone();sorted.sort_unstable();
            println!("RADIUS warm op={op} p95={} times={times:?} calls={} visits={} bytes={} hits={}",sorted[18],files.reads.load(Relaxed)-reads,VISITS.load(Relaxed),BYTES.load(Relaxed),rt.cache_stats().unwrap().hits-hits);
            assert_eq!(VISITS.load(Relaxed),0);
        }
    }
    println!("MANAGED parses=''')
assert 'RADIUS warm' in s
s=s.replace('if mode=="baseline"{GENERATION.store(0,Relaxed);}', '')
p.write_text(s)
# Use the same Java key extractor for split calibration and cold batches.
p=Path("src/adapter/hosted/shared.rs")
s=p.read_text(encoding="utf8")
s=s[:s.index('fn inline_keys(')]+Path('scripts/direct_keys.inc').read_text()+s[s.index('pub(crate) fn extra()'):]
s=s.replace('out.candidate_keys(&inline_keys(&unit)?)?;', '''if uri.contains("Clock") && std::env::var("PAIR").unwrap()=="holes" {
                    out.candidate_keys(&["*".into()])?;
                } else {
                    out.candidate_keys(&inline_keys(&unit)?)?;
                }''')
s=s.replace('let row = crate::mybatis::MapperFacts::extract(text);','''let row = crate::mybatis::MapperFacts::extract(text);
            if out.wants_candidate_keys() && std::env::var("PAIR").unwrap()!="split" {
                if text.contains("<mapper") || text.contains(":mapper") {out.candidate_keys(&["*".into()])?;}
                else {out.candidate_keys(&[])?;}
            }''')
p.write_text(s,encoding="utf8")
p=Path("src/adapter/hosted.rs")
s=p.read_text(encoding="utf8")
s=s[:s.index('if unit.syntax_gap{return Ok(vec!["*".into()])}')]+"""shared::inline_keys(&unit)
"""+s[s.index('    })?;',s.index('let unit=shared::decode_projection')):]
s=s.replace('keys.push(format!("R/{}",m.name));','return Ok(None);')
s=s.replace(' || text.contains("<mapper") || text.contains(":mapper") {',' {')
assert 'P/{child}' in s and 'shared::inline_keys' in s
p.write_text(s,encoding="utf8")
p=Path("scripts/mixed.inc")
s=p.read_text().replace('"four"=>4','"four"|"holes"|"reach"|"split"=>4').replace('JavaFacts::install(&rt, 4_000_000)','JavaFacts::install_configured(&rt, 4_000_000,"direct-test-1")')
p.write_text(s)
p=Path("src/adapter/hosted.rs")
s=p.read_text(encoding="utf8")
s=s.replace('c:&Cancellation,holes:bool)','c:&Cancellation,holes:bool,session_id:&str)').replace('h.read("S",uri)','h.read(session_id,uri)').replace('h.read_cached_facts("S",shared','h.read_cached_facts(session_id,shared')
p.write_text(s,encoding="utf8")
