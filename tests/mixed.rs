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
    let stress = name == "stress";
    assert!(stress || name == "hadoop");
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
        reads: 0.into(),
        stop: usize::MAX.into(),
        c: Cancellation::default(),
    });
    assert_eq!(files.paths.len(), if stress { 30000 } else { 12509 });

    let rt = Runtime::new("W", "file:///fixture/", Arc::new(Budget::new(100_000_000))).unwrap();
    let j = JavaFacts::install(&rt, 4_000_000).unwrap();
    let s = rt.session("S").unwrap();
    let handle = s.handle_with_files(files.clone());
    let c = Cancellation::default();
    use std::io::Write;
    let mut out = std::io::stdout().lock();
    for uri in files.paths.keys().filter(|k| k.ends_with(".java")) {
        let data = handle.file_facts("S", j.analysis(), uri, &c).unwrap();
        let bytes = data.as_slice();
        writeln!(out, "FACT {uri} {}", bytes.len()).unwrap();
        out.write_all(bytes).unwrap();
    }
    assert_eq!(j.parses(), 11992);
}
