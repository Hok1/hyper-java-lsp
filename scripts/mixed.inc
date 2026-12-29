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
static POMS:AtomicUsize=AtomicUsize::new(0);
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
    fn authorized_digest(&self,u:&str,epoch:u64)->Result<Option<[u8;32]>>{
        if self.trusted_epoch()!=Some(epoch){return Err(Error::Stale)}
        self.confirmed_digest(u)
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
        if u.ends_with("/pom.xml"){POMS.fetch_add(1,Relaxed);}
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
    let files = Arc::new(Inputs {
        paths,
        hashes: Default::default(),
        reads: 0.into(),
        stop: usize::MAX.into(),
        c: Cancellation::default(),
    });
    assert_eq!(files.paths.len(), 12509);
    let find = |suffix: &str| {
        files
            .paths
            .keys()
            .find(|p| p.ends_with(suffix))
            .unwrap()
            .clone()
    };
    let (api, caller, imp, method, a, b, d) = {
        (
            find("/hadoop/yarn/util/Clock.java"),
            find("/hadoop/yarn/util/ControlledClock.java"),
            find("/hadoop/yarn/util/SystemClock.java"),
            "getTime",
            31,
            54,
            46,
        )
    };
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
    let imp_pos = at(&imp, d);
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
        assert_eq!(j.mapper_extractions(), 402);
        assert_eq!(stats.writes, 12394);
        assert_eq!(j.parses(), 11992);
        println!(
            "MIX {name} cold failed_files={failed} ms={} parses={} writes={} disk={} peak={} denials={}",
            t.elapsed().as_millis(),
            j.parses(),
            stats.writes,
            stats.database_bytes,
            budget.peak(),
            budget.denials()
        );
    }
    let t = Instant::now();
    let (budget, rt, j) = open();
    let session = rt.session("S").unwrap();
    let attach = || {
        let p = j.provider_with_files(session.clone(), files.clone());
        let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
        (p, h)
    };
    let (mut p, h) = attach();
    println!("MIX {name} reopen us={}", t.elapsed().as_micros());
    let calibrating = Instant::now();
    if mode != "full" {
        assert!(p.prepare_navigation("S", &c).unwrap());
        if mode=="verified"{assert!(p.prepare_symbols("S",&c).unwrap());}
    }
    println!(
        "CALIBRATED mode={mode} ready_ms={} prepare_us={} total_reads={} visits={} lanes=4",
        started.elapsed().as_millis(),
        calibrating.elapsed().as_micros(),
        files.reads.load(Relaxed) - before,
        VISITS.swap(0, Relaxed)
    );
    assert_eq!(files.reads.load(Relaxed) - before, if mode=="verified"{12509+115}else{12509});
    let pom_before=POMS.load(Relaxed);
    let request = |op: &str, u: &str, pos: Position, rev: u64| -> Request {
        serde_json::from_value(serde_json::json!({"contract":"H1","workspaceId":"W","sessionId":"S","requestId":"probe","revision":rev,"operation":op,"document":{"uri":u,"version":1},"position":pos,"includeDeclaration":false,"limit":200})).unwrap()
    };
    let def = request("definition", &caller, caller_pos, h.revision());
    files.stop.store(files.reads.load(Relaxed) + 2, Relaxed);
    let cancelled = collect(&p, &h, &def, &files.c);
    println!(
        "MIX {name} mid_cancel={:?} items={}",
        cancelled.status,
        cancelled.items.len()
    );
    assert_eq!(cancelled.status, Status::Cancelled);
    assert!(cancelled.items.is_empty());
    let run = |p: &hyper_java_lsp::JavaProvider,
               h: &Handle,
               mut r: Request,
               tag: &str,
               target: &str,
               pos: Position| {
        let t = Instant::now();
        let reads = files.reads.load(Relaxed);
        VISITS.store(0, Relaxed);
        BYTES.store(0, Relaxed);
        let old_hits = rt.cache_stats().unwrap().hits;
        let mut hits = 0;
        let mut total = 0;
        let mut test = 0;
        let mut seen = std::collections::BTreeSet::new();
        loop {
            let page = collect(p, h, &r, &c);
            let stats = rt.cache_stats().unwrap();
            println!(
                "RADIUS {tag} visits={} bytes={} fact_hits={}",
                VISITS.load(Relaxed),
                BYTES.load(Relaxed),
                stats.hits - old_hits
            );
            if mode != "full" {
                assert_eq!(VISITS.load(Relaxed), 0);
            }
            println!(
                "RESIDENT {tag} live={} disk_hits={} disk_misses={} writes={} db_cache={} leased_connection={}",
                budget.in_use(),
                stats.hits,
                stats.misses,
                stats.writes,
                stats.page_cache_bytes,
                stats.reserved_bytes
            );
            for i in &page.items {
                let pos = i.range.start;
                assert!(seen.insert((i.uri.clone(), pos.line, pos.character)));
                if i.uri.contains("/src/test/") {
                    test += 1
                }
                println!("ENDPOINT {tag} {} {:?} {:?}", i.uri, i.range, i.confidence);
            }
            hits += page
                .items
                .iter()
                .filter(|i| {
                    i.uri == target
                        && i.range.start == pos
                        && i.range.end.line == pos.line
                        && i.range.end.character == pos.character + method.len() as u32
                        && i.confidence == Confidence::Exact
                })
                .count();
            total += page.items.len();
            println!(
                "MIX {name} {tag} status={:?} complete={} n={total} exact={hits} us={} reads={} parses={} hits={} peak={} denials={} first={:?}",
                page.status,
                page.complete,
                t.elapsed().as_micros(),
                files.reads.load(Relaxed) - reads,
                j.parses(),
                rt.cache_stats().unwrap().hits,
                budget.peak(),
                budget.denials(),
                page.items
                    .first()
                    .map(|i| (&i.uri, i.range.start, i.confidence))
            );
            if page.next_cursor.is_none() {
                println!(
                    "COUNTS total={total} production={} test={test} anchor={hits}",
                    total - test
                );
                assert_eq!(page.status, Status::Ok);
                assert!(page.complete);
                match tag {
                    "definition" => assert_eq!(total, 1),
                    "implementation" => assert_eq!(total, 3),
                    "references" => assert_eq!((total - test, test), (381, 74)),
                    _ => unreachable!(),
                }
                assert_eq!(hits, 1);
                break;
            }
            r.cursor = page.next_cursor;
        }
    };
    run(&p, &h, def, "definition", &api, api_pos);
    run(
        &p,
        &h,
        request("implementation", &api, api_pos, h.revision()),
        "implementation",
        &imp,
        imp_pos,
    );
    run(
        &p,
        &h,
        request("references", &api, api_pos, h.revision()),
        "references",
        &caller,
        caller_pos,
    );

    if mode == "verified" || mode=="navigation" {
        for (op, uri, pos, n) in [
            ("definition", &caller, caller_pos, 1),
            ("implementation", &api, api_pos, 3),
            ("references", &api, api_pos, 200),
        ] {
            let q = request(op, uri, pos, h.revision());
            let mut times = Vec::new();
            let reads = files.reads.load(Relaxed);
            let hits = rt.cache_stats().unwrap().hits;
            VISITS.store(0, Relaxed);
            BYTES.store(0, Relaxed);
            for _ in 0..20 {
                let start = Instant::now();
                let result = collect(&p, &h, &q, &c);
                times.push(start.elapsed().as_micros());
                assert_eq!(result.status, Status::Ok);
                assert!(result.complete);
                assert_eq!(result.items.len(), n);
                assert_eq!(result.next_cursor.is_some(), op == "references");
            }
            let mut sorted = times.clone();
            sorted.sort_unstable();
            println!(
                "RADIUS warm op={op} p95={} times={times:?} calls={} visits={} bytes={} hits={}",
                sorted[18],
                files.reads.load(Relaxed) - reads,
                VISITS.load(Relaxed),
                BYTES.load(Relaxed),
                rt.cache_stats().unwrap().hits - hits
            );
            if mode != "full" {
                assert_eq!(VISITS.load(Relaxed), 0);
            }
        }
    }
    println!(
        "MANAGED parses={} hits={}",
        j.parses(),
        rt.cache_stats().unwrap().hits
    );
    println!("MIX mode={mode} query_pom_reads={}",POMS.load(Relaxed)-pom_before);
    if mode=="verified"{assert_eq!(POMS.load(Relaxed),pom_before);}
    assert_eq!(j.parses(), 0);
    assert_eq!(j.mapper_extractions(), 0);
    let old = request("definition", &caller, caller_pos, h.revision());
    GENERATION.store(0, Relaxed);
    let stale = collect(&p, &h, &old, &c);
    assert!(stale.items.is_empty() && stale.next_cursor.is_none() && !stale.complete);
    assert_eq!(stale.status, Status::Stale);
    GENERATION.store(2, Relaxed);
    assert!(h.read("S", &caller).is_err());
    rt.try_revoke().unwrap();
    assert!(h.read("S", &caller).is_err());
    println!("FENCE loss/regrant/revoke ok");
    drop((p, h, session));
    println!("RESIDENT last={} peak={}", budget.in_use(), budget.peak());

    drop(rt);
    assert_eq!(budget.in_use(), 0);
}
