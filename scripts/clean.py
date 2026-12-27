from pathlib import Path
p=Path('tests/manifest.rs')
s=p.read_text()
mark='        assert_eq!(rt.cache_stats().unwrap().hits, 1064);'
assert s.count(mark)==1
at=s.index('\n}',s.index(mark))
p.write_text(s[:at]+'''
    let mut current=session.clone();
    let count=java.parses();
    let mut times=Vec::new();
    for _ in 0..20 {
        let old=current.handle_with_files(files.clone());
        let start=std::time::Instant::now();
        current=current.replace_clean(old.revision(),&c).unwrap();
        assert!(old.read("S",api).is_err());
        let provider=java.provider_with_files(current.clone(),files.clone());
        let handle=provider.attach("W",serde_json::Value::Null,4_000_000).unwrap();
        let mut req=request(&handle,"references",51,19);
        req.document.as_mut().unwrap().uri=api.to_string();
        req.limit=Some(20);
        let page=collect(&provider,&handle,&req,&c);
        times.push(start.elapsed().as_micros());
        assert_eq!(page.status, Status::Ok,"{page:?}");
        assert!(page.complete && page.next_cursor.is_none());
        assert_eq!(page.items.len(),3);
        for (item,(file,line,col)) in page.items.iter().zip([("/SysProfileController.java",98,35),("/SysUserController.java",107,42),("/SysUserController.java",225,35)]){
            assert!(item.uri.ends_with(file));
            assert_eq!(item.confidence,Confidence::Exact);
            assert_eq!(item.range.start,Position{line,character:col});
            assert_eq!(item.range.end,Position{line,character:col+14});
        }
        assert_eq!(java.parses(),count);
    }
    times.sort_unstable();
    println!("CLEAN refs=3 replacements=20 extra_parses={} p95_us={} times={times:?}",java.parses()-count,times[18]);
''' +s[at:])
