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
    let budget=Arc::new(Budget::new(100_000_000));
    let rt=Runtime::new("W","file:///fixture/",budget.clone()).unwrap();
    let j=JavaFacts::install(&rt,4_000_000).unwrap();
    let s=rt.session("S").unwrap();
    let c=Cancellation::default();
    let mut elapsed=0;
    for uri in files.paths.keys().filter(|u|u.ends_with(".java")){
        rt.apply(&[Change::Saved{uri:uri.clone(),text:files.read(uri).unwrap()}]).unwrap();
        let t=Instant::now();
        let v=s.view(j.analysis(),uri).unwrap();
        let f=s.facts(&v,&c).unwrap();
        elapsed+=t.elapsed().as_micros();
        let alphabet=b"0123456789abcdef";
        let hex:Vec<u8>=f.as_slice().iter().flat_map(|&x|[alphabet[(x>>4) as usize],alphabet[(x&15)as usize]]).collect();
        println!("ROW {} {}",uri,std::str::from_utf8(&hex).unwrap());
        drop((v,f));
        rt.release_saved(&s,s.revision(),&[uri.as_str()],&c).unwrap();
    }
    println!("FACTS parsed={} extractor_us={} lease_peak={}", j.parses(),elapsed,budget.peak());
    assert_eq!(j.parses(),11992);
}
