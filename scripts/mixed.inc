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

#[path = "../core/src/digest.rs"]
mod digest;
static GENERATION: AtomicUsize = AtomicUsize::new(1);
static VISITS: AtomicUsize = AtomicUsize::new(0);
static BYTES: AtomicUsize = AtomicUsize::new(0);
struct Inputs {
    hashes: std::sync::Mutex<BTreeMap<String, [u8; 32]>>,
    paths: BTreeMap<String, PathBuf>,
    reads: AtomicUsize,
    stop: AtomicUsize,
    c: Cancellation,
}
impl WorkspaceFiles for Inputs {
    fn trusted_epoch(&self) -> Option<u64> {
        match GENERATION.load(Relaxed) {
            0 => None,
            x => Some(x as u64),
        }
    }
    fn confirmed_digest(&self, u: &str) -> Result<Option<[u8; 32]>> {
        if std::env::var("PAIR").unwrap() == "holes"
            && (u.contains("Clock") || u.ends_with(".xml") && u.contains("core"))
        {
            return Ok(None);
        }
        Ok(self.hashes.lock().unwrap().get(u).copied())
    }
    fn visit(&self, c: &Cancellation, f: &mut dyn FnMut(&str) -> Result<()>) -> Result<()> {
        for k in self.paths.keys() {
            if c.cancelled() {
                return Err(Error::Cancelled);
            }
            VISITS.fetch_add(1, Relaxed);
            f(k)?;
        }
        Ok(())
    }
    fn read(&self, u: &str) -> Result<Arc<str>> {
        let path = self.paths.get(u).ok_or(Error::Denied)?;
        if self.reads.fetch_add(1, Relaxed) == self.stop.load(Relaxed) {
            self.c.cancel();
        }
        let t = std::fs::read_to_string(path).unwrap();
        BYTES.fetch_add(t.len(), Relaxed);
        Ok(t.into())
    }
}
#[test]
fn scale() {
    let name = std::env::var("CASE").unwrap();

    assert_eq!(name, "hadoop");
    let root = std::fs::canonicalize(format!("target/real/{name}")).unwrap();
    let mut paths = BTreeMap::new();
    for rel in std::fs::read_to_string(format!("target/real/{name}.txt"))
        .unwrap()
        .lines()
    {
        let p = root.join(rel).canonicalize().unwrap();
        assert!(p.starts_with(&root));
        let uri = format!(
            "file:///fixture/{}",
            rel.replace(' ', "%20").replace('#', "%23")
        );
        assert!(paths.insert(uri, p).is_none());
    }
    let mode=std::env::var("PAIR").unwrap();
    paths.retain(|u,_|u.ends_with(".java")||u.ends_with("/pom.xml"));
    assert_eq!(paths.len(),12107);
    if mode=="five" {paths.retain(|u,_|["ResourceManagerAdministrationProtocolPBServiceImpl","ResourceManagerAdministrationProtocol","RefreshQueuesRequestPBImpl","RefreshQueuesRequest","RefreshQueuesResponse"].iter().any(|n|u.ends_with(&format!("/{n}.java")))); assert_eq!(paths.len(),5);}
    let uri=paths.keys().find(|u|u.ends_with("/ResourceManagerAdministrationProtocolPBServiceImpl.java")).unwrap().clone();
    let files = Arc::new(Inputs {
        paths,
        hashes: Default::default(),
        reads: 0.into(),
        stop: usize::MAX.into(),
        c: Cancellation::default(),
    });

    let (budget,rt,java)=if mode=="ready"{
    let db = std::env::current_dir().unwrap().join(format!(
        "target/managed-probe-{}",
        std::env::var("PAIR").unwrap()
    ));
    std::fs::create_dir(&db).unwrap();
    let c = Cancellation::default();
    let started = Instant::now();
    let mode = std::env::var("PAIR").unwrap();
    let before = files.reads.load(Relaxed);
    let open = || {
        let budget = Arc::new(Budget::new(100_000_000));
        let rt = Runtime::open_managed(
            "W",
            "file:///fixture/",
            budget.clone(),
            &db,
            3 * 1024 * 1024 * 1024,
        )
        .unwrap();
        let j = JavaFacts::install(&rt, 4_000_000).unwrap();
        (budget, rt, j)
    };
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
                    text: {
                        let src = files.read(u).unwrap();
                        files
                            .hashes
                            .lock()
                            .unwrap()
                            .insert(u.to_owned(), digest::digest(src.as_bytes()).unwrap());
                        src
                    },
                })
                .collect::<Vec<_>>();
            rt.apply(&changes).unwrap();
            drop(changes);
            let views = chunk
                .iter()
                .filter(|u| {
                    u.ends_with(".java") || (u.ends_with(".xml") && !u.ends_with("/pom.xml"))
                })
                .map(|u| {
                    s.view(
                        if u.ends_with(".java") {
                            j.analysis()
                        } else {
                            j.mapper_analysis()
                        },
                        u,
                    )
                    .unwrap()
                })
                .collect::<Vec<_>>();
            if !views.is_empty() {
                if let Err(e) = s.facts_batch_parallel(&views, &c, 4) {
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
            "MANAGED limit={} active={} failed={failed}",
            stats.database_limit, stats.reserved_bytes
        );
        assert_eq!(failed, 0);
        println!(
            "MIX cold xml={} java={} writes={}",
            j.mapper_extractions(),
            j.parses(),
            stats.writes
        );
        assert_eq!(stats.writes,11992);
    }
    open()
    }else{
    let budget=Arc::new(Budget::new(100_000_000));
    let rt=Runtime::new("W","file:///fixture/",budget.clone()).unwrap();
    let java=JavaFacts::install(&rt,4_000_000).unwrap();
    (budget,rt,java)};
    let mut p=java.provider_with_files(rt.session("S").unwrap(),files.clone());
    let h=p.attach("W",serde_json::Value::Null,4_000_000).unwrap();
    if mode=="ready"{assert!(p.prepare_navigation("S",&Cancellation::default()).unwrap());}
    files.reads.store(0,Relaxed);
    for id in ["first","repeat"]{
        let snap=h.read("S",&uri).unwrap();
        let r:Request=serde_json::from_value(serde_json::json!({"contract":"H1","workspaceId":"W","sessionId":"S","requestId":id,"operation":"definition","revision":snap.revision,"document":{"uri":uri,"version":snap.version},"position":{"line":161,"character":45},"limit":50})).unwrap();
        let encoded=java.full_extractions();let before=java.parses();let now=Instant::now();
        let page=collect(&p,&h,&r,&Cancellation::default());
        println!("MIX {mode} {id} files={} ms={} reads={} parses={} encoded={} held={} {page:?}",files.paths.len(),now.elapsed().as_millis(),files.reads.swap(0,Relaxed),java.parses()-before,java.full_extractions()-encoded,budget.in_use());
        if mode=="ready"{assert_eq!(java.parses(),0); }
        assert_eq!(page.items.len(),1);
        let item=&page.items[0];
        assert!(item.uri.ends_with("/ResourceManagerAdministrationProtocol.java")&&item.range.start.line==78&&item.confidence==Confidence::Exact);
    }
}
