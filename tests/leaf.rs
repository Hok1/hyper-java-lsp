#![cfg(windows)]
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
        reads: 0.into(),
        stop: usize::MAX.into(),
        c: Cancellation::default(),
    });
    assert_eq!(files.paths.len(), 12509);

    use std::io::{Read, Write};
    let budget = Arc::new(Budget::new(100_000_000));
    let rt = Runtime::new("W", "file:///fixture/", budget.clone()).unwrap();
    let j = JavaFacts::install(&rt, 4_000_000).unwrap();
    let session = rt.session("S").unwrap();
    let h = session.handle_with_files(files.clone());
    let c = Cancellation::default();
    let mut cold = 0;
    let mut bytes = 0;
    let reference = "target/expected.units";
    let initial = std::env::var("FIRST").unwrap() == "yes";
    let mut base =
        (!initial).then(|| std::io::BufReader::new(std::fs::File::open(reference).unwrap()));
    let mut write =
        initial.then(|| std::io::BufWriter::new(std::fs::File::create(reference).unwrap()));
    let mut expected = Vec::new();
    for uri in files.paths.keys().filter(|s| s.ends_with(".java")) {
        let start = Instant::now();
        let blob = h.file_facts("S", j.analysis(), uri, &c).unwrap();
        cold += start.elapsed().as_nanos();
        let data = blob.as_slice();
        bytes += data.len();
        if let Some(w) = &mut write {
            w.write_all(&data.len().to_le_bytes()).unwrap();
            w.write_all(data).unwrap();
        }
        if let Some(r) = &mut base {
            let mut size = [0; 8];
            r.read_exact(&mut size).unwrap();
            assert_eq!(usize::from_le_bytes(size), data.len(), "{uri}");
            expected.resize(data.len(), 0);
            r.read_exact(&mut expected).unwrap();
            assert!(expected == data, "{uri}");
        }
    }
    if let Some(r) = &mut base {
        assert_eq!(r.read(&mut [0]).unwrap(), 0);
    }
    if let Some(w) = &mut write {
        w.flush().unwrap();
    }
    assert_eq!(j.parses(), 11992);
    assert_eq!(bytes, 426074418);
    println!(
        "LEAF parses={} bytes={bytes} cold_us={} lease={} reads={}",
        j.parses(),
        cold / 1000,
        budget.peak(),
        files.reads.load(Relaxed)
    );
}
