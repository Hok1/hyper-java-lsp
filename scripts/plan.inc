#![cfg(all(windows, feature = "persistent"))]
use crate::JavaFacts;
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
use super::{Provider, SymbolPage, inventory, method_target};
#[test]
fn production() {
    let name = std::env::var("CASE").unwrap();
    assert_eq!(name, "hadoop");
    let root = std::fs::canonicalize(format!("target/real/{name}")).unwrap();
    let mut paths = BTreeMap::new();
    for rel in std::fs::read_to_string(format!("target/real/{name}.txt"))
        .unwrap()
        .lines()
    {
        if !rel.ends_with("pom.xml")
            && !(rel.ends_with(".java")
                && [
                    "/hadoop-yarn-common/src/main/java/",
                    "/hadoop-yarn-server-resourcemanager/src/main/java/",
                ]
                .iter()
                .any(|prefix| rel.contains(prefix)))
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
    let java = files.paths.keys().filter(|s| s.ends_with(".java")).count();
    println!(
        "CORPUS files={} java={java} bytes={}",
        files.paths.len(),
        files
            .paths
            .values()
            .map(|p| p.metadata().unwrap().len())
            .sum::<u64>()
    );
    assert!(java > 100);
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
            find("/hadoop/yarn/util/Clock.java"),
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

    let imp_pos = at(&imp, d);
    let budget = Arc::new(Budget::new(100_000_000));
    let rt = Runtime::new("W", "file:///fixture/", budget.clone()).unwrap();
    let j = JavaFacts::install(&rt, 4_000_000).unwrap();
    let s = rt.session("S").unwrap();
    let p = j.provider_with_files(s, files.clone());
    let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
    let c = Cancellation::default();
    let revision = h.revision();
    let request = |op: &str, u: &str, pos: Position| -> Request {
        serde_json::from_value(serde_json::json!({"contract":"H1","workspaceId":"W","sessionId":"S","requestId":"probe","revision":revision,"operation":op,"document":{"uri":u,"version":1},"position":pos,"includeDeclaration":false,"limit":200})).unwrap()
    };
    let q = request("implementation", &api, api_pos);
    let mut times = vec![];
    for i in 0..21 {
        let t = Instant::now();
        let page = collect(&p, &h, &q, &c);
        let us = t.elapsed().as_micros();
        assert_eq!(page.items.len(), 3, "{page:?}");
        assert!(
            page.items
                .iter()
                .any(|v| v.uri == imp && v.range.start == imp_pos)
        );
        assert!(page.complete && page.next_cursor.is_none());
        if i == 0 {
            println!("COLD elapsed_us={us} parses={}", j.parses());
            for v in page.items {
                println!(
                    "REAL implementation {} {:?} {:?}",
                    v.uri, v.range, v.confidence
                );
            }
        } else {
            times.push(us);
        }
    }
    times.sort_unstable();
    println!(
        "WARM p95={} p50={} parses={} lease={} reads={} raw={times:?}",
        times[18],
        times[9],
        j.parses(),
        budget.peak(),
        files.reads.load(Relaxed)
    );
    assert_eq!(java, j.parses());
}
