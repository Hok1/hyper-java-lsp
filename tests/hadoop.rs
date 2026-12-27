use hyper_java_lsp::JavaFacts;
use hyper_lsp_core::{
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
};

struct Inventory {
    paths: BTreeMap<String, PathBuf>,
    reads: AtomicUsize,
}
impl WorkspaceFiles for Inventory {
    fn visit(&self, c: &Cancellation, f: &mut dyn FnMut(&str) -> Result<()>) -> Result<()> {
        for uri in self.paths.keys() {
            if c.cancelled() {
                return Err(Error::Cancelled);
            }
            f(uri)?;
        }
        Ok(())
    }
    fn read(&self, uri: &str) -> Result<Arc<str>> {
        let path = self.paths.get(uri).ok_or(Error::Denied)?;
        self.reads.fetch_add(1, Relaxed);
        Ok(std::fs::read_to_string(path)
            .unwrap_or_else(|e| panic!("{path:?} {e}"))
            .into())
    }
}

#[test]
#[ignore = "Apache Hadoop 3.4.1 Java source checkout only"]
fn hadoop() {
    let root = std::fs::canonicalize("target/real/hadoop").unwrap();
    let mut dirs = vec![root.clone()];
    let mut files = Inventory {
        paths: BTreeMap::new(),
        reads: AtomicUsize::new(0),
    };
    let mut bytes = 0;
    while let Some(dir) = dirs.pop() {
        for e in std::fs::read_dir(dir).unwrap() {
            let e = e.unwrap();
            let ty = e.file_type().unwrap();
            if ty.is_symlink() || e.file_name() == ".git" {
                continue;
            }
            let p = e.path().canonicalize().unwrap();
            let relative = p.strip_prefix(&root).unwrap();
            if ty.is_dir() {
                dirs.push(p);
            } else if ty.is_file() && p.extension().is_some_and(|ext| ext == "java") {
                bytes += e.metadata().unwrap().len();
                let uri = format!(
                    "file:///fixture/{}",
                    relative.to_str().unwrap().replace('\\', "/")
                );
                assert!(files.paths.insert(uri, p).is_none());
            }
        }
    }
    let count = files.paths.len();
    println!("SCALE files={count} bytes={bytes}");
    assert_eq!(
        count, 11_992,
        "expected all tracked Java sources at 4d782530"
    );
    let files = Arc::new(files);
    let budget = Arc::new(Budget::new(100_000_000));
    let rt = Runtime::new("W", "file:///fixture/", budget.clone()).unwrap();
    let java = JavaFacts::install(&rt, 4_000_000).unwrap();
    let session = rt.session("S").unwrap();
    let p = java.provider_with_files(session.clone(), files.clone());
    let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
    let c = Cancellation::default();
    for (name, suffix, expected) in [
        (
            "FSNamesystem",
            "/org/apache/hadoop/hdfs/server/namenode/FSNamesystem.java",
            28,
        ),
        (
            "ResourceManagerAdministrationProtocol",
            "/org/apache/hadoop/yarn/server/api/ResourceManagerAdministrationProtocol.java",
            7,
        ),
    ] {
        let before = java.parses();
        let reads = files.reads.load(Relaxed);
        let mut r: Request = serde_json::from_value(serde_json::json!({
            "contract":"H1","workspaceId":"W","revision":h.revision(),"requestId":name,
            "sessionId":"S","operation":"workspaceSymbol","query":name,"limit":200
        }))
        .unwrap();
        let start = std::time::Instant::now();
        let mut matches = 0;
        let mut total = 0;
        loop {
            let page = collect(&p, &h, &r, &c);
            let hits = page
                .items
                .iter()
                .filter(|item| {
                    item.uri.ends_with(suffix)
                        && item.name == name
                        && matches!(item.kind.as_str(), "class" | "interface")
                        && item.confidence == Confidence::Exact
                })
                .count();
            matches += hits;
            total += page.items.len();
            println!(
                "SCALE {name} status={:?} complete={} total={total} hits={matches} us={} parses={} reads={} peak={} held={} denials={}",
                page.status,
                page.complete,
                start.elapsed().as_micros(),
                java.parses() - before,
                files.reads.load(Relaxed) - reads,
                budget.peak(),
                budget.in_use(),
                budget.denials()
            );
            assert_eq!(page.status, Status::Ok);
            assert!(page.complete);
            if page.next_cursor.is_none() {
                break;
            }
            r.cursor = page.next_cursor;
        }
        assert_eq!(total, expected);
        assert_eq!(matches, 1);
        assert!(files.reads.load(Relaxed) - reads >= count);
        assert!(session.handle().list().is_empty());
    }
}
