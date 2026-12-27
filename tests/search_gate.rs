use hyper_java_lsp::JavaFacts;
use hyper_lsp_core::{
    shared::{Runtime, WorkspaceFiles},
    *,
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering::Relaxed},
    },
    time::Instant,
};
struct Manifest {
    paths: Vec<String>,
    first: Arc<str>,
    reads: AtomicUsize,
}
impl WorkspaceFiles for Manifest {
    fn visit(&self, c: &Cancellation, f: &mut dyn FnMut(&str) -> Result<()>) -> Result<()> {
        for key in &self.paths {
            if c.cancelled() {
                return Err(Error::Cancelled);
            }
            f(key)?;
        }
        Ok(())
    }
    fn read(&self, u: &str) -> Result<Arc<str>> {
        self.reads.fetch_add(1, Relaxed);
        match u {
"file:///fixture/A.java"=>Ok(self.first.clone()),
"file:///fixture/Y.xml"=>Ok(r#"<mapper namespace="d.Dao"><select id="mapFindA">select 1</select><select id="mapFindB">select 2</select></mapper>"#.into()),
"file:///fixture/Z.java"=>Ok("class TailAnchor {}".into()),
_ if self.paths.binary_search_by(|s|s.as_str().cmp(u)).is_ok()=>Ok(format!("class {} {{}}",&u[16..u.len()-5]).into()),
_=>Err(Error::Denied)
}
    }
}
#[test]
fn hot() {
    let mut first = String::from("class A {\nvoid loadIt(Long id){}\nvoid loadIt(String id){}\n");
    for i in 0..201 {
        first.push_str(&format!("int fHit{i:03};\n"));
    }
    first.push('}');
    let mut paths = vec!["file:///fixture/A.java".to_string()];
    paths.extend((0..9997).map(|i| format!("file:///fixture/F{i:04}.java")));
    paths.extend([
        "file:///fixture/Y.xml".to_string(),
        "file:///fixture/Z.java".to_string(),
    ]);
    assert_eq!(paths.len(), 10000);
    let files = Arc::new(Manifest {
        paths,
        first: first.into(),
        reads: 0.into(),
    });
    let budget = Arc::new(Budget::new(100_000_000));
    let rt = Runtime::new("W", "file:///fixture/", budget.clone()).unwrap();
    let j = JavaFacts::install(&rt, 4_000_000).unwrap();
    let s = rt.session("S").unwrap();
    let p = j.provider_with_files(s.clone(), files.clone());
    let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
    let c = Cancellation::default();
    let request = |name: &str, n: usize| -> Request {
        serde_json::from_value(serde_json::json!({"contract":"H1","workspaceId":"W","sessionId":"S","requestId":"bench","operation":"workspaceSymbol","query":name,"limit":n,"revision":h.revision()})).unwrap()
    };
    let mut wall = vec![];
    let mut all = vec![];
    let warm = collect(&p, &h, &request("TailAnchor", 20), &c);
    assert_eq!(warm.items.len(), 1);
    for limit in [1, 20, 128, 200] {
        for (name, count) in [
            ("TailAnchor", 1usize),
            ("noSuchHit", 0),
            ("loadIt", 2),
            ("mapFind", 2),
            ("fHit", 201),
        ] {
            let mut r = request(name, limit);
            let t = Instant::now();
            let reads = files.reads.load(Relaxed);
            let parses = j.parses();
            let mut pages = 0;
            let mut items = 0;
            loop {
                let page = collect(&p, &h, &r, &c);
                pages += 1;
                if pages == 1 {
                    wall.push(t.elapsed().as_micros());
                }
                if name == "mapFind" {
                    assert_eq!(page.status, Status::Partial);
                    assert!(!page.complete && page.reason.is_some());
                } else {
                    assert_eq!(page.status, Status::Ok);
                    assert!(page.complete);
                }
                assert_eq!(page.items.len(), limit.min(count - items));
                for it in page.items {
                    match name {
                        "TailAnchor" => {
                            assert_eq!(it.name, name);
                            assert_eq!(it.uri, "file:///fixture/Z.java");
                        }
                        "loadIt" => {
                            assert_eq!(it.name, name);
                            assert_eq!(it.range.start.line, 1 + items as u32);
                        }
                        "mapFind" => assert_eq!(it.name, ["mapFindA", "mapFindB"][items]),
                        "fHit" => assert_eq!(it.name, format!("fHit{items:03}")),
                        _ => panic!(),
                    }
                    assert_eq!(
                        it.confidence,
                        if name == "mapFind" {
                            Confidence::Inferred
                        } else {
                            Confidence::Exact
                        }
                    );
                    items += 1;
                }
                assert_eq!(page.next_cursor.is_some(), items < count);
                if page.next_cursor.is_none() {
                    break;
                }
                r.cursor = page.next_cursor;
            }
            all.push(t.elapsed().as_micros());
            println!(
                "HOT {name} limit={limit} pages={pages} n={items} first_us={} all_us={} reads={} parses={} peak={} held={}",
                wall.last().unwrap(),
                all.last().unwrap(),
                files.reads.load(Relaxed) - reads,
                j.parses() - parses,
                budget.peak(),
                budget.in_use()
            );
        }
    }
    drop(h);
    drop(p);
    drop(s);
    drop(rt);
    wall.sort_unstable();
    all.sort_unstable();
    println!(
        "HOT p95_us={} full_p95_us={} samples={} close={}",
        wall[18],
        all[18],
        wall.len(),
        budget.in_use()
    );
    assert_eq!(budget.in_use(), 0);
    assert!(wall[18] <= 300000, "300ms first batch exceeded");
}
