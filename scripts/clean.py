from pathlib import Path
p=Path('tests/manifest.rs')
s=p.read_text()
mark='        assert_eq!((stats.hits, stats.misses, stats.writes), (266, 0, 0));'
assert s.count(mark)==1
s=s.replace("        let rt = cache.open();", r"""
        let rt = Runtime::open_cached("W", "file:///fixture/", meter.clone(), &cache.0, 64_000_000).unwrap();
""").replace("    let (rt, java, session) = {", """    let meter=Arc::new(Budget::new(64_000_000));
    #[cfg(all(windows, feature = "persistent"))]
    let (rt, java, session) = {""")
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
    #[cfg(all(windows, feature="persistent"))]
    {
        let live=meter.in_use();
        let peak=meter.peak();
        let stats=rt.cache_stats().unwrap();
        drop((current,session,h,p));
        let idle=meter.in_use();
        assert_eq!(idle,stats.reserved_bytes);
        drop(rt);
        assert_eq!(meter.in_use(),0);
        println!("RESOURCE live={live} peak={peak} idle={idle} released={} hits={}",meter.in_use(),stats.hits);
    }
''' +s[at:])
