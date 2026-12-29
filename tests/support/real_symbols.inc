use hyper_lsp_core::{Budget,Change,collect,shared::{Runtime as SharedRuntime, WorkspaceFiles}};
use std::{sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst},time::Instant,io::{Write,BufRead}};
struct Manifest(BTreeMap<String, [u8; 32]>, AtomicBool, String, AtomicUsize, AtomicUsize, AtomicUsize);
impl WorkspaceFiles for Manifest {
    fn visit(&self, c: &Cancellation, f: &mut dyn FnMut(&str) -> Result<()>) -> Result<()> {
        self.5.fetch_add(1,SeqCst);for u in self.0.keys() {
            if c.cancelled() {
                return Err(Error::Cancelled);
            }
            f(u)?;
        }
        Ok(())
    }
    fn read(&self, u: &str) -> Result<Arc<str>> {
        assert!(self.1.load(SeqCst) && self.0.contains_key(u));
        let t=std::fs::read_to_string(format!("{}/{}",self.2,u.strip_prefix("file:///fixture/").unwrap())).unwrap();
        self.3.fetch_add(1,SeqCst);self.4.fetch_add(t.len(),SeqCst);Ok(t.into())
    }
    fn confirmed_digest(&self,u:&str)->Result<Option<[u8;32]>>{self.authorized_digest(u,1)}
    fn trusted_epoch(&self) -> Option<u64> {
        self.1.load(SeqCst).then_some(1)
    }
    fn authorized_digest(&self, u: &str, e: u64) -> Result<Option<[u8; 32]>> {
        if self.trusted_epoch() != Some(e) {
            return Err(Error::Stale);
        }
        Ok(Some(*self.0.get(u).ok_or(Error::Denied)?))
    }
}
#[test]
#[ignore]
fn symbol_projection_real() {
    let name = std::env::var("CASE").unwrap();
    let root = format!("target/real/{name}");
    let path = std::env::current_dir()
        .unwrap()
        .join(format!("target/db-{name}"));
    std::fs::create_dir(&path).unwrap();
    let stamps = std::fs::read(format!("{root}.bin")).unwrap();
    let inputs = std::fs::read_to_string(format!("{root}.txt")).unwrap();
    assert_eq!(inputs.lines().count() * 32, stamps.len());
    let files = Arc::new(Manifest(
        inputs
            .lines()
            .zip(stamps.chunks_exact(32))
            .map(|(p, d)| (format!("file:///fixture/{p}"), d.try_into().unwrap()))
            .collect(),
        true.into(),root.clone(),0.into(),0.into(),0.into(),
    ));

    let c=Cancellation::default();
    let queries=["fsnamesystem","sysuser","__no_such_symbol__","a","get","","FSNameSystem"];
    let oracle=path.parent().unwrap().join(format!("oracle-{name}"));
    std::fs::create_dir(&oracle).unwrap();
    {
        let mut parser=Parser::new();
        parser.set_language(&tree_sitter_java::LANGUAGE.into()).unwrap();
        let mut outs=(0..queries.len()).map(|i|std::io::BufWriter::new(std::fs::File::create(oracle.join(i.to_string())).unwrap())).collect::<Vec<_>>();
        for u in files.0.keys(){
            let text=files.read(u).unwrap();
            let unit=source(&mut parser,u,&text);
            for site in unit.sites.iter().filter(|s|!s.call){
                let value=super::super::super::symbol_value(u,site);
                let n=site.name.to_lowercase();
                for (q,w) in queries.iter().zip(&mut outs){
                    if n.contains(&q.to_lowercase()){writeln!(w,"{value}").unwrap();}
                }
            }
        }
    }
    for cold in [true,false]{
        let begin=Instant::now();
        let budget=Arc::new(Budget::new(100_000_000));
        let rt=SharedRuntime::open_managed("W","file:///fixture/",budget.clone(),&path,3*1024*1024*1024).unwrap();
        let java=JavaFacts::install(&rt,2_000_000).unwrap();
        let s=rt.session("S").unwrap();
        if cold{
            for (id,is_java) in [(java.analysis(),true),(java.mapper_analysis(),false)]{
                let urls=files.0.keys().filter(|u|if is_java{u.ends_with(".java")}else{selection::mapper_uri(u)}).map(String::as_str).collect::<Vec<_>>();
                for group in urls.chunks(16){
                    let changes=group.iter().map(|u|Change::Saved{uri:u.to_string(),text:files.read(u).unwrap()}).collect::<Vec<_>>();
                    rt.apply(&changes).unwrap();
                    drop(changes);
                    let requests=group.iter().map(|u|s.view(id,u).unwrap()).collect::<Vec<_>>();
                    s.facts_batch(&requests,&c).unwrap();
                    drop(requests);
                    rt.release_saved(&s,s.revision(),group,&c).unwrap();
                }
            }
        }
        let st=rt.cache_stats().unwrap();
        println!("MIX cold={cold} ms={} writes={} bytes={} parses={} mapper={} lease_peak={}",begin.elapsed().as_millis(),st.writes,st.database_bytes,java.parses(),java.mapper_extractions(),budget.peak());
        if cold{continue}
        let mut provider=java.provider_with_files(s,files.clone());
        assert!(provider.prepare_navigation("S",&c).unwrap());
        assert!(provider.prepare_symbols("S",&c).unwrap());
        let h=provider.attach("W",serde_json::Value::Null,4_000_000).unwrap();
        println!("MIX ready_ms={}",begin.elapsed().as_millis());
        for (i,q) in queries.iter().enumerate(){
            let mut expected=std::io::BufReader::new(std::fs::File::open(oracle.join(i.to_string())).unwrap()).lines();
            let mut r=request(q,if i%2==0{150}else{100});
            r.revision=h.revision();
            files.3.store(0,SeqCst);files.4.store(0,SeqCst);files.5.store(0,SeqCst);
            let mut n=0;let mut elapsed=0;let mut times=vec![];
            loop{
                let start=Instant::now();
                let page=collect(&provider,&h,&r,&c);
                let us=start.elapsed().as_micros();times.push(us);elapsed+=us;
                assert!(matches!(page.status,Status::Ok|Status::Partial),"{:?} {:?}",page.status,page.reason);
                for item in &page.items{
                    let want:Value=serde_json::from_str(&expected.next().unwrap().unwrap()).unwrap();
                    let got=serde_json::to_value(item).unwrap();
                    for k in ["uri","name","kind","range","detail"]{assert_eq!(got[k],want[k],"{q} {n} {k}");}
                    n+=1;
                }
                r.cursor=page.next_cursor;
                if r.cursor.is_none(){break}
            }
            assert!(expected.next().is_none());
            println!("MIX q={q:?} n={n} pages={} first_us={} last_us={} all_us={elapsed} reads={} bytes={} visits={} hits={} parse={} lease_peak={}",times.len(),times[0],times.last().unwrap(),files.3.load(SeqCst),files.4.load(SeqCst),files.5.load(SeqCst),rt.cache_stats().unwrap().hits,java.parses(),budget.peak());
            assert_eq!(files.5.load(SeqCst),0);
            assert_eq!(java.parses(),0);
        }
    }
}
