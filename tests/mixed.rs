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
    let name = "hadoop";
    let full = std::env::var("SCOPE").unwrap() == "full";
    let root = std::fs::canonicalize(format!("target/real/{name}")).unwrap();
    let mut paths = BTreeMap::new();
    for rel in std::fs::read_to_string(format!("target/real/{name}.txt"))
        .unwrap()
        .lines()
    {
        if !full
            && rel.ends_with(".java")
            && !rel.ends_with("/hadoop/yarn/util/Clock.java")
            && !rel.ends_with("/hadoop/yarn/util/ControlledClock.java")
        {
            continue;
        }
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
        reads: 0.into(),
        stop: usize::MAX.into(),
        c: Cancellation::default(),
    });
    assert_eq!(files.paths.len(), if full { 12509 } else { 519 });
    let find = |suffix: &str| {
        files
            .paths
            .keys()
            .find(|p| p.ends_with(suffix))
            .unwrap()
            .clone()
    };
    let api = find("/hadoop/yarn/util/Clock.java");
    let caller = find("/hadoop/yarn/util/ControlledClock.java");
    let method = "getTime";
    let (a, b) = (31, 54);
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
    let budget = Arc::new(Budget::new(100_000_000));
    let rt = Runtime::new("W", "file:///fixture/", budget.clone()).unwrap();
    let j = JavaFacts::install(&rt, 4_000_000).unwrap();
    let s = rt.session("S").unwrap();
    let c = Cancellation::default();
    let p = j.provider_with_files(s.clone(), files.clone());
    let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
    let q:Request=serde_json::from_value(serde_json::json!({"contract":"H1","workspaceId":"W","sessionId":"S","requestId":"probe","revision":h.revision(),"operation":"definition","document":{"uri":caller,"version":1},"position":caller_pos,"limit":200})).unwrap();
    let mut times = vec![];
    for idx in 0..=if full { 0 } else { 20 } {
        let n = files.reads.load(Relaxed);
        let t = Instant::now();
        let page = collect(&p, &h, &q, &c);
        let elapsed = t.elapsed().as_micros();
        assert_eq!(page.status, Status::Ok);
        assert!(page.complete && page.next_cursor.is_none());
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].uri, api);
        assert_eq!(page.items[0].range.start, api_pos);
        assert_eq!(page.items[0].confidence, Confidence::Exact);
        if idx == 0 || idx == 20 {
            println!(
                "DEF full={full} i={idx} inputs={} us={elapsed} reads={} parses={} peak={}",
                files.paths.len(),
                files.reads.load(Relaxed) - n,
                j.parses(),
                budget.peak()
            );
        }
        if idx > 0 {
            times.push(elapsed);
        }
    }
    if !full {
        times.sort_unstable();
        println!("XML P95={} raw={times:?}", times[18]);
    }
    let mut ws = q.clone();
    ws.operation = Operation::WorkspaceSymbol;
    ws.document = None;
    ws.position = None;
    ws.query = Some(if full { "FSNamesystem" } else { "" }.to_string());
    let t = Instant::now();
    let page = collect(&p, &h, &ws, &c);
    println!(
        "SYMBOL full={full} us={} n={} status={:?} complete={}",
        t.elapsed().as_micros(),
        page.items.len(),
        page.status,
        page.complete
    );
    if full {
        assert_eq!(page.items.len(), 28);
    }
    for i in page.items {
        println!(
            "OUT full={full} {} {} {:?} {:?}",
            i.uri, i.name, i.range, i.confidence
        );
    }
    let bad = Cancellation::default();
    bad.cancel();
    assert_eq!(collect(&p, &h, &q, &bad).status, Status::Cancelled);
    rt.revoke();
    assert!(collect(&p, &h, &q, &c).items.is_empty());
}
