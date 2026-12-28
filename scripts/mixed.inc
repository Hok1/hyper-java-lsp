#![cfg(all(windows, feature = "persistent"))]
use hyper_java_lsp::JavaFacts;
use hyper_lsp_core::{
    editor::{Action, Editor, Scope},
    shared::{Runtime, WorkspaceFiles},
    *,
};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering::Relaxed},
    },
    time::Instant,
};

struct Inputs {
    paths: BTreeMap<String, PathBuf>,
    reads: AtomicUsize,
    stop: AtomicUsize,
    c: Cancellation,
}
impl WorkspaceFiles for Inputs {
    fn visit(&self, c: &Cancellation, f: &mut dyn FnMut(&str) -> Result<()>) -> Result<()> {
        for k in self.paths.keys() {
            if c.cancelled() {
                return Err(Error::Cancelled);
            }
            f(k)?;
        }
        Ok(())
    }
    fn read(&self, u: &str) -> Result<Arc<str>> {
        let path = self.paths.get(u).ok_or(Error::Denied)?;
        if self.reads.fetch_add(1, Relaxed) == self.stop.load(Relaxed) {
            self.c.cancel();
        }
        Ok(std::fs::read_to_string(path).unwrap().into())
    }
}
#[test]
fn scale() {
    let name = std::env::var("CASE").unwrap();

    let (dir,method,caller,api,b,a,count)=if name=="mall" {
        ("mall-dcaa93b3150352e5044708d7211b5bed0af4509f","listAllBrand","PmsBrandController.java","PmsBrandService.java",32,17,648)
    }else{
        ("RuoYi-Vue-e7e155063cfd8d6993625835b5bd3910260cc981","selectUserList","SysUserController.java","ISysUserService.java",64,20,297)
    };
    let root=std::fs::canonicalize(format!("target/real/{dir}")).unwrap();
    let mut paths=BTreeMap::new();
    let mut dirs=vec![root.clone()];
    while let Some(dir)=dirs.pop(){
        for e in std::fs::read_dir(dir).unwrap(){
            let e=e.unwrap();
            if e.file_type().unwrap().is_symlink(){continue}
            let path=e.path().canonicalize().unwrap();
            assert!(path.starts_with(&root));
            if path.is_dir(){dirs.push(path);continue}
            if path.is_file() && (matches!(path.extension().and_then(|x|x.to_str()),Some("java"|"xml")) || hyper_java_lsp::is_application_config(path.file_name().unwrap().to_str().unwrap())){
                let rel=path.strip_prefix(&root).unwrap().to_str().unwrap().replace(char::from(92),"/");
                paths.insert(format!("file:///fixture/{rel}"),path);
            }
        }
    }
    let files = Arc::new(Inputs {
        paths,
        reads: 0.into(),
        stop: usize::MAX.into(),
        c: Cancellation::default(),
    });
    assert_eq!(files.paths.len(), count);
    let find = |suffix: &str| {
        files
            .paths
            .keys()
            .find(|p| p.ends_with(suffix))
            .unwrap()
            .clone()
    };
    let caller=find(&format!("/{caller}"));
    let api=find(&format!("/{api}"));
    let at = |u: &str, n: usize| {
        let text = files.read(u).unwrap();
        let line = text.lines().nth(n - 1).unwrap();
        Position {
            line: (n - 1) as u32,
            character: line[..line.find(method).unwrap()].encode_utf16().count() as u32,
        }
    };
    let api_pos = at(&api, a);
    let caller_pos = at(&caller, b);
    let db = std::env::temp_dir().join(format!("mixed-{name}-{}-{}",std::env::var("PAIR").unwrap(), std::process::id()));
    std::fs::create_dir(&db).unwrap();
    let c = Cancellation::default();
    let open = || {
        let budget = Arc::new(Budget::new(100_000_000));
        let rt = Runtime::open_cached("W", "file:///fixture/", budget.clone(), &db, 100_000_000)
            .unwrap();
        let j = JavaFacts::install(&rt, 4_000_000).unwrap();
        (budget, rt, j)
    };
    let check=|budget:&Arc<Budget>,rt:&Runtime,j:&JavaFacts,tag:&str| {
        let s=rt.session("Q").unwrap();
        let p=j.provider_with_files(s.clone(),files.clone());
        let h=p.attach("W",serde_json::Value::Null,4000000).unwrap();
        let r:Request=serde_json::from_value(serde_json::json!({"contract":"H1","workspaceId":"W","sessionId":"Q","requestId":"probe","revision":h.revision(),"operation":"definition","document":{"uri":caller,"version":1},"position":caller_pos,"limit":200})).unwrap();
        let mut times=vec![];
        for i in 0..=20 {
            let before=rt.cache_stats().unwrap();
            let prior=j.parses();
            let reads=files.reads.load(Relaxed);
            let t=Instant::now();
            let page=collect(&p,&h,&r,&c);
            let elapsed=t.elapsed().as_micros();
            if i!=0{times.push(elapsed);}
            let stats=rt.cache_stats().unwrap();
            if i==0 || i==20 {println!("CLICK {name} {tag} i={i} us={elapsed} parses={} reads={} hits={} misses={} writes={} live={} peak={} status={:?}",j.parses()-prior,files.reads.load(Relaxed)-reads,stats.hits-before.hits,stats.misses-before.misses,stats.writes-before.writes,budget.in_use(),budget.peak(),page.status);}
            assert_eq!(page.items.len(),1,"{page:?}");
            assert_eq!(page.items[0].uri,api);
            assert_eq!(page.items[0].range.start,api_pos);
            assert_eq!(page.items[0].confidence,Confidence::Exact);
            assert!(page.complete);
        }
        times.sort();println!("HOT {name} {tag} p95us={} totalparses={}",times[18],j.parses());
    };
    {
        let budget=Arc::new(Budget::new(100000000));
        let empty=db.with_extension("empty");
        std::fs::create_dir(&empty).unwrap();
        let rt=Runtime::open_cached("W","file:///fixture/",budget.clone(),&empty,100000000).unwrap();
        let j=JavaFacts::install(&rt,4000000).unwrap();
        check(&budget,&rt,&j,"no-index");
    }
    {
        let t = Instant::now();
        let (budget, rt, j) = open();
        let s = rt.session("S").unwrap();
        let inputs = files.paths.keys().map(String::as_str).collect::<Vec<_>>();
        let mut failed = 0;
        for chunk in inputs.chunks(32) {
            let changes = chunk
                .iter()
                .map(|&u| Change::Saved {
                    uri: u.into(),
                    text: files.read(u).unwrap(),
                })
                .collect::<Vec<_>>();
            rt.apply(&changes).unwrap();
            drop(changes);
            let views = chunk
                .iter()
                .filter(|u| u.ends_with(".java"))
                .map(|u| s.view(j.analysis(), u).unwrap())
                .collect::<Vec<_>>();
            if !views.is_empty() {
                if let Err(e) = s.facts_batch(&views, &c) {
                    if failed == 0 {
                        println!(
                            "MIX {name} durable batch denied {e:?} at parse {}",
                            j.parses()
                        );
                    }
                    failed += views.len();
                }
            }
            drop(views);
            rt.release_saved(&s, s.revision(), chunk, &c).unwrap();
        }
        assert!(s.handle().list().is_empty());
        let stats = rt.cache_stats().unwrap();
        println!(
            "MIX {name} cold failed_files={failed} ms={} parses={} writes={} disk={} peak={} denials={}",
            t.elapsed().as_millis(),
            j.parses(),
            stats.writes,
            stats.database_bytes,
            budget.peak(),
            budget.denials()
        );
        check(&budget,&rt,&j,"indexed");
    }
    let t=Instant::now();
    let (budget,rt,j)=open();
    println!("OPEN {name} us={}",t.elapsed().as_micros());
    check(&budget,&rt,&j,"reopened");
    let original=files.read(&api).unwrap();
    let edited=original.replacen("interface ","interface\t",1);
    assert_ne!(original.as_ref(),edited);assert_eq!(original.len(),edited.len());
    rt.apply(&[Change::Saved{uri:api.clone(),text:edited.into()}]).unwrap();
    check(&budget,&rt,&j,"same-length");
    drop(rt);
    assert_eq!(budget.in_use(),0);
}
