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
s=s.replace('let paths=index.candidates(r.revision,c,&keys)?;', '''
    let mut paths=index.candidates(r.revision,c,&keys)?.into_iter().collect::<std::collections::BTreeSet<_>>();
    if r.operation==Operation::Implementation {
        // No projection for a file is never evidence that its edges are absent.
        // Expand every wildcard Java URI as well as every parent-key hit.
        let mut todo=vec![format!("P/{}",m.owner)];
        let mut expanded=std::collections::BTreeSet::new();
        let mut scan=paths.iter().filter(|uri|uri.ends_with(".java")).cloned().collect::<Vec<_>>();
        loop {
            scan.extend(index.candidates(r.revision,c,&todo)?);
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
    }
    let paths=paths.into_iter().collect::<Vec<_>>();
''')
s=s.replace('c:&Cancellation,holes:bool)','c:&Cancellation,holes:bool,session_id:&str)').replace('h.read("S",uri)','h.read(session_id,uri)').replace('h.read_cached_facts("S",shared','h.read_cached_facts(session_id,shared')
assert 'P/{parent}' in s and 'P/{child}' in s and 'keys.push("E"' not in s
p.write_text(s,encoding="utf8")
p=Path('scripts/mixed.inc')
s=p.read_text().replace('    println!("MANAGED parses=', '''
    if mode=="projected" {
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
p.write_text(s)
