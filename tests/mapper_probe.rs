use hyper_java_lsp::JavaFacts;
use hyper_lsp_core::{
    hosted::*,
    shared::{Runtime, WorkspaceFiles},
    *,
};
use std::sync::Arc;

#[test]
fn ruoyi_mapper_bound_files() {
    use std::{
        collections::BTreeMap,
        path::{Path, PathBuf},
    };
    #[derive(Default)]
    struct Inventory(BTreeMap<String, PathBuf>);
    impl Inventory {
        fn add(&mut self, root: &Path, dir: &Path) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let entry = entry.unwrap();
                let path = entry.path();
                let ty = entry.file_type().unwrap();
                if ty.is_dir() {
                    self.add(root, &path)
                } else if ty.is_file()
                    && (path.extension().is_some_and(|e| e == "java" || e == "xml")
                        || hyper_java_lsp::is_application_config(
                            path.file_name().unwrap().to_str().unwrap(),
                        ))
                {
                    let rel = path
                        .strip_prefix(root)
                        .unwrap()
                        .to_str()
                        .unwrap()
                        .replace('\\', "/");
                    self.0.insert(format!("file:///fixture/{rel}"), path);
                }
            }
        }
    }
    impl WorkspaceFiles for Inventory {
        fn visit(&self, c: &Cancellation, f: &mut dyn FnMut(&str) -> Result<()>) -> Result<()> {
            for uri in self.0.keys() {
                if c.cancelled() {
                    return Err(Error::Cancelled);
                }
                f(uri)?;
            }
            Ok(())
        }
        fn read(&self, uri: &str) -> Result<Arc<str>> {
            Ok(
                std::fs::read_to_string(self.0.get(uri).ok_or(Error::Denied)?)
                    .unwrap()
                    .into(),
            )
        }
    }
    let root = Path::new("target/real/RuoYi-Vue-e7e155063cfd8d6993625835b5bd3910260cc981");
    let mut files = Inventory::default();

    files.add(root, root);
    println!("MAPPER inputs={}", files.0.len());
    assert_eq!(files.0.len(), 297);
    let db = std::env::temp_dir().join(format!("xml-durable-{}", std::process::id()));
    std::fs::create_dir(&db).unwrap();
    let files = Arc::new(files);
    let c = Cancellation::default();
    let budget = Arc::new(Budget::new(64_000_000));
    let open =
        || Runtime::open_cached("W", "file:///fixture/", budget.clone(), &db, 100_000_000).unwrap();
    let xml = files
        .0
        .keys()
        .filter(|u| u.ends_with(".xml") && !u.ends_with("/pom.xml"))
        .count();
    println!("INVENTORY XML_non_pom={xml}");
    for cold in [true, false] {
        let rt = open();
        let java = JavaFacts::install(&rt, 4000000).unwrap();
        let session = rt.session("S").unwrap();
        if cold {
            for chunk in files
                .0
                .keys()
                .map(String::as_str)
                .filter(|u| {
                    u.ends_with(".java") || (u.ends_with(".xml") && !u.ends_with("/pom.xml"))
                })
                .collect::<Vec<_>>()
                .chunks(32)
            {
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
                    .map(|u| {
                        session
                            .view(
                                if u.ends_with(".java") {
                                    java.analysis()
                                } else {
                                    java.mapper_analysis()
                                },
                                u,
                            )
                            .unwrap()
                    })
                    .collect::<Vec<_>>();
                session.facts_batch(&views, &c).unwrap();
                drop(views);
                rt.release_saved(&session, session.revision(), chunk, &c)
                    .unwrap();
            }
        }
        let p = java.provider_with_files(session.clone(), files.clone());
        let h = p.attach("W", serde_json::Value::Null, 4000000).unwrap();
        let j =
            "file:///fixture/ruoyi-system/src/main/java/com/ruoyi/system/mapper/SysUserMapper.java";
        let x = "file:///fixture/ruoyi-system/src/main/resources/mapper/system/SysUserMapper.xml";
        let c = Cancellation::default();
        let mut n = 0;
        for (src, dst) in [(j, x), (x, j)] {
            let req = |op: &str, l: u32, k: u32| -> Request {
                serde_json::from_value(serde_json::json!({"contract":"H1","operation":op,"requestId":"test","workspaceId":"W","sessionId":"S","revision":h.revision(),"document":{"uri":src,"version":1},"position":{"line":l,"character":k},"limit":200})).unwrap()
            };
            let symbols = collect(&p, &h, &req("documentSymbol", 0, 0), &c);
            println!(
                "MAPPER symbols {:?} {} {:?}",
                symbols.status,
                symbols.items.len(),
                symbols.items.iter().find(|i| i.name == "selectUserList")
            );
            for (name, jp, xp) in [
                ("selectUserList", (20, 25), (59, 16)),
                ("selectUserById", (52, 19), (128, 13)),
                ("selectUserByUserName", (44, 19), (123, 13)),
                ("deleteUserById", (113, 15), (215, 13)),
            ] {
                let ((l, k), (a, b)) = if src == j { (jp, xp) } else { (xp, jp) };
                let page = collect(&p, &h, &req("definition", l, k), &c);
                println!(
                    "MAPPER {name} {l}:{k} {:?} complete={} {:?}",
                    page.status, page.complete, page.items
                );
                if page.status == Status::Ok
                    && page.complete
                    && page.next_cursor.is_none()
                    && page.items.len() == 1
                    && page.items[0].uri == dst
                    && page.items[0].confidence == Confidence::Exact
                    && page.items[0].range.start.line == a
                    && page.items[0].range.start.character == b
                    && page.items[0].range.end.character == b + name.len() as u32
                {
                    n += 1;
                }
            }
        }
        assert_eq!(n, 8);
        let stats = rt.cache_stats().unwrap();
        println!(
            "DURABLE cold={cold} java={} xml={} writes={} hits={} disk={} peak={}",
            java.parses(),
            java.mapper_extractions(),
            stats.writes,
            stats.hits,
            stats.database_bytes,
            budget.peak()
        );
        assert_eq!(java.parses(), if cold { 266 } else { 0 });
        assert_eq!(java.mapper_extractions(), if cold { xml } else { 0 });
        assert_eq!(stats.writes as usize, if cold { 266 + xml } else { 0 });
    }
    assert_eq!(budget.in_use(), 0);
}
