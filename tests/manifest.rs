use hyper_java_lsp::JavaFacts;
use hyper_lsp_core::{
    hosted::*,
    shared::{Runtime, WorkspaceFiles},
    *,
};
use std::sync::Arc;

struct Files;
const API: &str = "file:///fixture/Api.java";
const IMPL: &str = "file:///fixture/Z.java";
impl WorkspaceFiles for Files {
    fn visit(&self, _: &Cancellation, f: &mut dyn FnMut(&str) -> Result<()>) -> Result<()> {
        f(API)?;
        f("file:///fixture/Caller.java")?;
        for i in 0..513 {
            f(&format!("file:///fixture/F{i:03}.java"))?;
        }
        f(IMPL)
    }
    fn read(&self, uri: &str) -> Result<Arc<str>> {
        match uri {
            API => Ok("interface Api {void run(Long id);}".into()),
            "file:///fixture/Caller.java" => {
                Ok("class Caller {Api api;void f(Long id){api.run(id);api.run(id);}}".into())
            }
            IMPL => Ok("class Z implements Api {public void run(Long id){} }".into()),
            u if u.starts_with("file:///fixture/F") => Ok("".into()),
            _ => Err(Error::Denied),
        }
    }
}
#[test]
fn nonresident_interface_arrows() {
    let rt = Runtime::new("W", "file:///fixture/", Arc::new(Budget::new(16_000_000))).unwrap();
    let session = rt.session("S").unwrap();
    let bound = session.handle_with_files(Arc::new(Files));
    assert!(bound.list().is_empty());
    let p = JavaFacts::install(&rt, 4_000_000)
        .unwrap()
        .provider_with_files(session.clone(), Arc::new(Files));
    let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
    let epoch = || h.revision();
    let v = Hosted::new(&h, "S", &epoch, Some(&p));
    let q = v.query(
        "tail",
        Document {
            uri: API.into(),
            version: 1,
        },
        None,
        20,
    );
    let c = Cancellation::default();
    let page = v.relations(&q, &c);
    assert_eq!(page.items.len(), 2, "{page:?}");
    assert!(page.items.iter().all(|i| i.target.document.uri == IMPL));
    assert!(session.handle().list().is_empty());
}

#[test]
fn manifest_h1_reverse_queries() {
    let rt = Runtime::new("W", "file:///fixture/", Arc::new(Budget::new(16_000_000))).unwrap();
    let session = rt.session("S").unwrap();
    let p = JavaFacts::install(&rt, 4_000_000)
        .unwrap()
        .provider_with_files(session.clone(), Arc::new(Files));
    let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
    let c = Cancellation::default();
    for op in ["implementation", "references"] {
        let r = request(&h, op, 0, 20);
        let page = collect(&p, &h, &r, &c);
        assert_eq!(page.items.len(), 1, "{op} {page:?}");
        if op == "implementation" {
            assert_eq!(page.items[0].uri, IMPL);
        } else {
            assert!(page.items[0].uri.ends_with("/Caller.java"));
            let mut next = r.clone();
            next.cursor = page.next_cursor;
            assert!(next.cursor.is_some());
            let second = collect(&p, &h, &next, &c);
            assert_ne!(second.items[0].range, page.items[0].range);
            assert!(second.next_cursor.is_none());
            rt.apply(&[Change::Saved {
                uri: API.into(),
                text: "interface Api {}".into(),
            }])
            .unwrap();
            assert_eq!(collect(&p, &h, &next, &c).status, Status::Stale);
        }
    }
}

#[test]
fn editor_sees_nonresident_signature() {
    use hyper_lsp_core::editor::*;
    let rt = Runtime::new("W", "file:///fixture/", Arc::new(Budget::new(16_000_000))).unwrap();
    let java = hyper_java_lsp::JavaFacts::install(&rt, 4_000_000).unwrap();
    let session = rt.session("S").unwrap();
    let p = java.provider_with_files(session.clone(), Arc::new(Files));
    let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
    let epoch = || h.revision();
    let editor = Editor::new(&h, "S", &epoch, Some(&p));
    let doc = Document {
        uri: "file:///fixture/Caller.java".into(),
        version: 1,
    };
    let src = Files.read(&doc.uri).unwrap();
    let position = position(&src, src.find("run(").unwrap() + 4).unwrap();
    let page = editor.run(
        editor.query("sig", Some(doc), Action::SignatureHelp(position), 20),
        &Cancellation::default(),
    );
    assert!(
        matches!(&page.items[..],[Entry::SignatureHelp{signatures,..}] if signatures==&["run(Long)"]),
        "{:?}",
        page.status
    );
    assert!(session.handle().list().is_empty());
}

struct Broken(bool);
impl WorkspaceFiles for Broken {
    fn visit(&self, _: &Cancellation, f: &mut dyn FnMut(&str) -> Result<()>) -> Result<()> {
        if self.0 {
            f("file:///fixture/README.md")?;
        }
        Err(Error::Unavailable)
    }
    fn read(&self, uri: &str) -> Result<Arc<str>> {
        Files.read(uri)
    }
}

fn request(h: &Handle, op: &str, line: u32, character: u32) -> Request {
    serde_json::from_value(serde_json::json!({
        "contract":"H1","operation":op,"workspaceId":"W","sessionId":"S",
        "revision":h.revision(),"requestId":"x","document":{"uri":API,"version":1},
        "position":{"line":line,"character":character},"limit":1,"includeDeclaration":false
    }))
    .unwrap()
}

#[test]
fn broken_inventory_never_reports_resident_subset() {
    let rt = Runtime::new("W", "file:///fixture/", Arc::new(Budget::new(16_000_000))).unwrap();
    let java = JavaFacts::install(&rt, 4_000_000).unwrap();
    let session = rt.session("S").unwrap();
    for partial in [false, true] {
        let p = java.provider_with_files(session.clone(), Arc::new(Broken(partial)));
        let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
        let page = collect(
            &p,
            &h,
            &request(&h, "implementation", 0, 20),
            &Cancellation::default(),
        );
        assert_eq!(page.status, Status::Error, "{page:?}");
    }
}

#[test]
#[ignore = "requires authorized local RuoYi source"]
fn ruoyi_manifest_navigation() {
    struct Project;
    impl WorkspaceFiles for Project {
        fn visit(&self, _: &Cancellation, f: &mut dyn FnMut(&str) -> Result<()>) -> Result<()> {
            f(API)?;
            f("file:///fixture/Caller.java")?;
            f(IMPL)
        }
        fn read(&self, uri: &str) -> Result<Arc<str>> {
            let root = std::path::Path::new(
                "target/real/RuoYi-Vue-e7e155063cfd8d6993625835b5bd3910260cc981",
            );
            let path = match uri {
                API => "ruoyi-system/src/main/java/com/ruoyi/system/service/ISysUserService.java",
                IMPL => {
                    "ruoyi-system/src/main/java/com/ruoyi/system/service/impl/SysUserServiceImpl.java"
                }
                "file:///fixture/Caller.java" => {
                    "ruoyi-admin/src/main/java/com/ruoyi/web/controller/system/SysUserController.java"
                }
                _ => return Err(Error::Denied),
            };
            Ok(std::fs::read_to_string(root.join(path)).unwrap().into())
        }
    }
    let rt = Runtime::new("W", "file:///fixture/", Arc::new(Budget::new(16_000_000))).unwrap();
    let p = JavaFacts::install(&rt, 4_000_000)
        .unwrap()
        .provider_with_files(rt.session("S").unwrap(), Arc::new(Project));
    let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
    for (op, expected) in [
        ("implementation", vec![(IMPL, 126, 19)]),
        (
            "references",
            vec![
                ("file:///fixture/Caller.java", 107, 42),
                ("file:///fixture/Caller.java", 225, 35),
            ],
        ),
    ] {
        let mut r = request(&h, op, 51, 19);
        for (uri, line, character) in expected {
            let page = collect(&p, &h, &r, &Cancellation::default());
            assert_eq!(page.items.len(), 1, "{page:?}");
            let item = &page.items[0];
            assert_eq!(
                (
                    &*item.uri,
                    item.range.start.line,
                    item.range.start.character
                ),
                (uri, line, character)
            );
            r.cursor = page.next_cursor;
        }
        assert!(r.cursor.is_none());
    }
}

#[test]
#[ignore = "requires authorized local RuoYi source"]
fn ruoyi_batches() {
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
                } else if ty.is_file() && path.extension().is_some_and(|e| e == "java") {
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
    for module in [
        "admin",
        "common",
        "framework",
        "generator",
        "quartz",
        "system",
    ] {
        files.add(root, &root.join(format!("ruoyi-{module}/src/main/java")));
    }
    assert_eq!(files.0.len(), 266);
    let files = Arc::new(files);
    #[cfg(all(windows, feature = "persistent"))]
    let cache = Disk::new();
    #[cfg(all(windows, feature = "persistent"))]
    let rt = cache.open();
    #[cfg(not(all(windows, feature = "persistent")))]
    let rt = Runtime::new("W", "file:///fixture/", Arc::new(Budget::new(64_000_000))).unwrap();
    let java = JavaFacts::install(&rt, 4_000_000).unwrap();
    let session = rt.session("S").unwrap();
    let c = Cancellation::default();
    let paths = files.0.keys().map(String::as_str).collect::<Vec<_>>();
    for batch in paths.chunks(32) {
        let changes = batch
            .iter()
            .map(|&uri| Change::Saved {
                uri: uri.into(),
                text: files.read(uri).unwrap(),
            })
            .collect::<Vec<_>>();
        rt.apply(&changes).unwrap();
        drop(changes);
        #[cfg(all(windows, feature = "persistent"))]
        {
            let views = batch
                .iter()
                .map(|uri| session.view(java.analysis(), uri).unwrap())
                .collect::<Vec<_>>();
            session.facts_batch(&views, &c).unwrap();
        }
        rt.release_saved(&session, session.revision(), batch, &c)
            .unwrap();
    }
    assert!(session.handle().list().is_empty());
    #[cfg(all(windows, feature = "persistent"))]
    let (rt, java, session) = {
        assert_eq!(java.parses(), 266);
        drop((session, java, rt));
        let rt = cache.open();
        let java = JavaFacts::install(&rt, 4_000_000).unwrap();
        let session = rt.session("S").unwrap();
        (rt, java, session)
    };
    let p = java.provider_with_files(session.clone(), files.clone());
    let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
    let api = paths
        .iter()
        .find(|s| s.ends_with("/ISysUserService.java"))
        .unwrap();
    for (op, expected) in [
        (
            "implementation",
            vec![(
                "file:///fixture/ruoyi-system/src/main/java/com/ruoyi/system/service/impl/SysUserServiceImpl.java",
                126,
                19,
            )],
        ),
        (
            "references",
            vec![
                (
                    "file:///fixture/ruoyi-admin/src/main/java/com/ruoyi/web/controller/system/SysProfileController.java",
                    98,
                    35,
                ),
                (
                    "file:///fixture/ruoyi-admin/src/main/java/com/ruoyi/web/controller/system/SysUserController.java",
                    107,
                    42,
                ),
                (
                    "file:///fixture/ruoyi-admin/src/main/java/com/ruoyi/web/controller/system/SysUserController.java",
                    225,
                    35,
                ),
            ],
        ),
    ] {
        let mut r = request(&h, op, 51, 19);
        r.document.as_mut().unwrap().uri = api.to_string();
        let start = std::time::Instant::now();
        let mut found = Vec::new();
        loop {
            let page = collect(&p, &h, &r, &c);
            assert_eq!(page.items.len(), 1, "{page:?}");
            let item = &page.items[0];
            assert_eq!(item.confidence, Confidence::Exact, "{page:?}");
            assert_eq!(page.status, Status::Ok, "{page:?}");
            if page.next_cursor.is_none() {
                assert!(page.complete);
            }
            found.push((
                item.uri.clone(),
                item.range.start.line,
                item.range.start.character,
            ));
            r.cursor = page.next_cursor;
            if r.cursor.is_none() {
                break;
            }
            assert!(found.len() < expected.len());
        }
        eprintln!(
            "{op} {:?}, cumulative parses {}",
            start.elapsed(),
            java.parses()
        );
        assert_eq!(
            found,
            expected
                .into_iter()
                .map(|(u, l, c)| (u.to_string(), l, c))
                .collect::<Vec<_>>()
        );
    }
    assert!(session.handle().list().is_empty());
    #[cfg(all(windows, feature = "persistent"))]
    {
        assert_eq!(java.parses(), 0);
        assert_eq!(rt.cache_stats().unwrap().hits, 1064);
        let profile = paths
            .iter()
            .copied()
            .find(|path| path.ends_with("/SysProfileController.java"))
            .unwrap();
        let user = paths
            .iter()
            .copied()
            .find(|path| path.ends_with("/SysUserController.java"))
            .unwrap();
        let clean = rt.session("clean").unwrap();
        let check = |id: &str, shift: u32| {
            let start = std::time::Instant::now();
            let view = if id == "S" {
                session.clone()
            } else {
                clean.clone()
            };
            let p = java.provider_with_files(view, files.clone());
            let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
            let mut r = request(&h, "references", 51, 19);
            r.document.as_mut().unwrap().uri = api.to_string();
            r.session_id = id.into();
            r.limit = Some(20);
            let page = collect(&p, &h, &r, &c);
            assert_eq!(page.status, Status::Ok, "{page:?}");
            assert!(page.complete && page.next_cursor.is_none());
            assert_eq!(page.items.len(), 3);
            for (item, (uri, line, col)) in
                page.items
                    .iter()
                    .zip([(profile, 98 + shift, 35), (user, 107, 42), (user, 225, 35)])
            {
                assert_eq!(item.uri, uri);
                assert_eq!(item.confidence, Confidence::Exact);
                assert_eq!(
                    item.range.start,
                    Position {
                        line,
                        character: col
                    }
                );
                assert_eq!(
                    item.range.end,
                    Position {
                        line,
                        character: col + 14
                    }
                );
            }
            eprintln!(
                "references session={id} shift={shift} elapsed_us={} parses={} hits={}",
                start.elapsed().as_micros(),
                java.parses(),
                rt.cache_stats().unwrap().hits
            );
            assert_eq!(java.parses(), 1);
        };
        rt.apply(&[Change::Edit {
            session: "S".into(),
            document: Document {
                uri: profile.into(),
                version: 2,
            },
            text: format!("\n{}", files.read(profile).unwrap()).into(),
        }])
        .unwrap();
        assert!(matches!(
            h.file_facts("S", java.analysis(), profile, &c),
            Err(Error::Stale)
        ));
        check("S", 1);
        check("clean", 0);
        rt.apply(&[Change::Close {
            session: "S".into(),
            uri: profile.into(),
        }])
        .unwrap();
        check("S", 0);
        assert!(session.handle().list().is_empty());
    }
}

#[cfg(all(windows, feature = "persistent"))]
struct Disk(std::path::PathBuf);
#[cfg(all(windows, feature = "persistent"))]
impl Disk {
    fn new() -> Self {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "java-manifest-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::create_dir(&dir).unwrap();
        Self(dir)
    }
    fn open(&self) -> Runtime {
        Runtime::open_cached(
            "W",
            "file:///fixture/",
            Arc::new(Budget::new(64_000_000)),
            &self.0,
            64_000_000,
        )
        .unwrap()
    }
}
#[cfg(all(windows, feature = "persistent"))]
impl Drop for Disk {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn bound_draft_is_private_and_revocable() {
    let rt = Runtime::new("W", "file:///fixture/", Arc::new(Budget::new(32_000_000))).unwrap();
    let java = JavaFacts::install(&rt, 4_000_000).unwrap();
    let a = rt.session("A").unwrap();
    let b = rt.session("B").unwrap();
    let c = Cancellation::default();
    let read = |id: &str, version| {
        let p = java.provider_with_files(
            if id == "A" { a.clone() } else { b.clone() },
            Arc::new(Files),
        );
        let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
        assert!(h.has_manifest());
        let epoch = || h.revision();
        let v = Hosted::new(&h, id, &epoch, Some(&p));
        let q = v.query(
            "doc",
            Document {
                uri: API.into(),
                version,
            },
            None,
            20,
        );
        let page = v.structure(&q, &c);
        assert_eq!(page.status, Status::Ok);
        page.items[1].signature.clone().unwrap()
    };
    let old = java.provider_with_files(a.clone(), Arc::new(Files));
    let h = old.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
    let cancel = Cancellation::default();
    cancel.cancel();
    assert!(matches!(
        h.file_facts("A", java.analysis(), API, &cancel),
        Err(Error::Cancelled)
    ));
    assert!(matches!(
        h.file_facts("B", java.analysis(), API, &c),
        Err(Error::Denied)
    ));
    rt.apply(&[Change::Edit {
        session: "A".into(),
        document: Document {
            uri: API.into(),
            version: 2,
        },
        text: "interface Api {void run(String id);}".into(),
    }])
    .unwrap();
    assert!(matches!(
        h.file_facts("A", java.analysis(), API, &c),
        Err(Error::Stale)
    ));
    assert_eq!(read("A", 2), "run(String)");
    assert_eq!(read("B", 1), "run(Long)");
    rt.apply(&[Change::Close {
        session: "A".into(),
        uri: API.into(),
    }])
    .unwrap();
    assert_eq!(read("A", 1), "run(Long)");
    let p = java.provider_with_files(a.clone(), Arc::new(Files));
    let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
    rt.revoke();
    assert!(h.file_facts("A", java.analysis(), API, &c).is_err());
}

#[test]
fn dense_nonresident_file_does_not_hide_tail() {
    struct Dense;
    impl WorkspaceFiles for Dense {
        fn visit(&self, _: &Cancellation, f: &mut dyn FnMut(&str) -> Result<()>) -> Result<()> {
            f(API)?;
            f("file:///fixture/Dense.java")?;
            f(IMPL)
        }
        fn read(&self, uri: &str) -> Result<Arc<str>> {
            if uri == "file:///fixture/Dense.java" {
                let mut src = String::from("class Dense {");
                for i in 0..200 {
                    src.push_str(&format!("void method{i}() {{}} "));
                }
                src.push('}');
                Ok(src.into())
            } else {
                Files.read(uri)
            }
        }
    }
    let rt = Runtime::new("W", "file:///fixture/", Arc::new(Budget::new(8_000_000))).unwrap();
    let java = JavaFacts::install(&rt, 65536).unwrap();
    let p = java.provider_with_files(rt.session("S").unwrap(), Arc::new(Dense));
    let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
    let page = collect(
        &p,
        &h,
        &request(&h, "implementation", 0, 20),
        &Cancellation::default(),
    );
    assert_eq!(page.status, Status::Ok);
    assert_eq!(page.items[0].uri, IMPL);
}

#[cfg(all(windows, feature = "persistent"))]
#[test]
fn structure_reuses_released_fact_after_restart() {
    let disk = Disk::new();
    let c = Cancellation::default();
    {
        let rt = disk.open();
        let java = JavaFacts::install(&rt, 4_000_000).unwrap();
        let s = rt.session("S").unwrap();
        rt.apply(&[Change::Saved {
            uri: API.into(),
            text: Files.read(API).unwrap(),
        }])
        .unwrap();
        s.facts_batch(&[s.view(java.analysis(), API).unwrap()], &c)
            .unwrap();
        rt.release_saved(&s, s.revision(), &[API], &c).unwrap();
        assert_eq!(java.parses(), 1);
    }
    let rt = disk.open();
    let java = JavaFacts::install(&rt, 4_000_000).unwrap();
    let s = rt.session("S").unwrap();
    let p = java.provider_with_files(s.clone(), Arc::new(Files));
    let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
    let epoch = || h.revision();
    let v = Hosted::new(&h, "S", &epoch, Some(&p));
    let q = v.query(
        "warm",
        Document {
            uri: API.into(),
            version: 1,
        },
        None,
        20,
    );
    let page = v.structure(&q, &c);
    assert_eq!(page.items[1].signature.as_deref(), Some("run(Long)"));
    assert_eq!(java.parses(), 0);
    assert_eq!(rt.cache_stats().unwrap().hits, 1);
    assert!(s.handle().list().is_empty());
}

#[test]
fn format_from_manifest_only_reads_authorized_ancestors() {
    use hyper_lsp_core::editor::*;
    struct Project;
    impl WorkspaceFiles for Project {
        fn visit(&self, _: &Cancellation, f: &mut dyn FnMut(&str) -> Result<()>) -> Result<()> {
            f("file:///fixture/.editorconfig")?;
            f(API)?;
            f("file:///fixture/other/.editorconfig")
        }
        fn read(&self, uri: &str) -> Result<Arc<str>> {
            match uri {
                "file:///fixture/.editorconfig" => Ok("[*.java]\nindent_size=2".into()),
                API => Ok("interface Api {\nvoid test();\n}".into()),
                _ => Err(Error::Denied),
            }
        }
    }
    let rt = Runtime::new("W", "file:///fixture/", Arc::new(Budget::new(16_000_000))).unwrap();
    let java = JavaFacts::install(&rt, 4_000_000).unwrap();
    let s = rt.session("S").unwrap();
    let p = java.provider_with_files(s.clone(), Arc::new(Project));
    let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
    let epoch = || h.revision();
    let e = Editor::new(&h, "S", &epoch, Some(&p));
    let page = e.run(
        e.query(
            "fmt",
            Some(Document {
                uri: API.into(),
                version: 1,
            }),
            Action::Format {
                selection: None,
                style: "default".into(),
                newline: "\n".into(),
            },
            20,
        ),
        &Cancellation::default(),
    );
    assert!(
        matches!(&page.items[..],[Entry::Format{edits,..}] if edits.len()==1&&edits[0].insert=="  ")
    );
    assert!(s.handle().list().is_empty());
}

#[cfg(all(windows, feature = "persistent"))]
#[test]
fn dense_durable_structure() {
    let disk = Disk::new();
    let c = Cancellation::default();
    let mut src = String::from("interface Api {");
    for i in 0..3000 {
        src.push_str(&format!("void method{i}(String name);\n"));
    }
    src.push('}');
    for phase in ["cold", "restart", "edit"] {
        let budget = Arc::new(Budget::new(64_000_000));
        let rt = Runtime::open_cached("W", "file:///fixture/", budget.clone(), &disk.0, 64_000_000)
            .unwrap();
        let java = JavaFacts::install(&rt, 1_000_000).unwrap();
        let session = rt.session("S").unwrap();
        if phase == "edit" {
            src = src.replace("method2999", "changed");
        }
        rt.apply(&[Change::Saved {
            uri: API.into(),
            text: src.as_str().into(),
        }])
        .unwrap();
        let now = std::time::Instant::now();
        let batch = session
            .facts_batch(&[session.view(java.analysis(), API).unwrap()], &c)
            .unwrap();
        let len = batch[0].as_slice().len();
        println!(
            "java-dense {phase} bytes={len} parses={} hits={} peak={} elapsed_us={}",
            java.parses(),
            rt.cache_stats().unwrap().hits,
            budget.peak(),
            now.elapsed().as_micros()
        );
        assert!(len > 500_000);
        assert_eq!(
            rt.cache_stats().unwrap().hits,
            if phase == "restart" { 1 } else { 0 }
        );
        drop(batch);
        assert_eq!(java.parses(), usize::from(phase != "restart"));
        let provider = java.provider(session.clone());
        let h = provider
            .attach("W", serde_json::Value::Null, 4_000_000)
            .unwrap();
        let epoch = || h.revision();
        let v = Hosted::new(&h, "S", &epoch, Some(&provider));
        let mut q = v.query(
            "start",
            Document {
                uri: API.into(),
                version: 1,
            },
            None,
            200,
        );
        let mut names = Vec::new();
        loop {
            let page = v.structure(&q, &c);
            let next = page.next_query("more");
            names.extend(page.items.into_iter().map(|row| row.name));
            let Some(next) = next else { break };
            q = next;
        }
        assert_eq!(names.len(), 3001);
        assert_eq!(names[0], "Api");
        for (i, name) in names[1..3000].iter().enumerate() {
            assert_eq!(name, &format!("method{i}"));
        }
        assert_eq!(
            names[3000],
            if phase == "edit" {
                "changed"
            } else {
                "method2999"
            }
        );
        assert_eq!(java.parses(), usize::from(phase != "restart"));
        if phase == "edit" {
            rt.revoke();
            assert!(session.view(java.analysis(), API).is_err());
        }
    }
}

#[test]
fn h1_reference_pages_across_callers_and_session_edits() {
    const A: &str = "file:///fixture/A.java";
    const B: &str = "file:///fixture/B.java";
    let rt = Runtime::new("W", "file:///fixture/", Arc::new(Budget::new(32_000_000))).unwrap();
    let java = JavaFacts::install(&rt, 4_000_000).unwrap();
    let caller = |name: &str, n: usize| {
        format!(
            "class {name} {{Api api; void f(Long id){{\n{} }} }}",
            "api.run(id);\n".repeat(n)
        )
    };
    rt.apply(&[
        Change::Saved {
            uri: API.into(),
            text: Files.read(API).unwrap(),
        },
        Change::Saved {
            uri: A.into(),
            text: caller("A", 5003).into(),
        },
        Change::Saved {
            uri: B.into(),
            text: caller("B", 5003).into(),
        },
    ])
    .unwrap();
    let p = java.provider(rt.session("S").unwrap());
    let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
    let c = Cancellation::default();
    let mut r = request(&h, "references", 0, 20);
    r.limit = Some(200);
    let mut tail = r.clone();
    for page_index in 0..51 {
        let page = collect(&p, &h, &r, &c);
        assert_eq!(page.status, Status::Ok);
        assert!(page.complete);
        assert_eq!(page.items.len(), if page_index == 50 { 6 } else { 200 });
        for (i, item) in page.items.iter().enumerate() {
            let k = page_index * 200 + i;
            let line = (k % 5003 + 1) as u32;
            assert_eq!(item.uri, if k < 5003 { A } else { B });
            assert_eq!(item.confidence, Confidence::Exact);
            assert_eq!(item.range.start, Position { line, character: 4 });
            assert_eq!(item.range.end, Position { line, character: 7 });
        }
        r.cursor = page.next_cursor;
        assert_eq!(r.cursor.is_some(), page_index < 50);
        if page_index == 49 {
            tail = r.clone();
            let cancelled = Cancellation::default();
            cancelled.cancel();
            let denied = collect(&p, &h, &tail, &cancelled);
            assert_eq!(denied.status, Status::Cancelled);
            assert!(denied.items.is_empty());
        }
    }
    assert_eq!(java.parses(), 3);
    rt.apply(&[Change::Edit {
        session: "S".into(),
        document: Document {
            uri: A.into(),
            version: 2,
        },
        text: caller("A", 1).into(),
    }])
    .unwrap();
    assert_eq!(collect(&p, &h, &tail, &c).status, Status::Stale);
    tail.revision = h.revision();
    assert_eq!(collect(&p, &h, &tail, &c).status, Status::Stale);
    let mut fresh = request(&h, "references", 0, 20);
    fresh.limit = Some(200);
    let mut after = fresh.clone();
    let mut count = 0;
    loop {
        let page = collect(&p, &h, &after, &c);
        assert_eq!(page.status, Status::Ok);
        assert!(page.complete);
        for item in page.items {
            assert_eq!(item.uri, if count == 0 { A } else { B });
            assert_eq!(item.range.start.line, count.max(1));
            count += 1;
        }
        after.cursor = page.next_cursor;
        if after.cursor.is_none() {
            break;
        }
        assert!(count <= 5004);
    }
    assert_eq!(count, 5004);
    assert_eq!(java.parses(), 4);

    let clean = java.provider(rt.session("clean").unwrap());
    let other = clean
        .attach("W", serde_json::Value::Null, 4_000_000)
        .unwrap();
    let mut check = request(&other, "references", 0, 20);
    check.session_id = "clean".into();
    check.limit = Some(200);
    fresh.cursor = collect(&p, &h, &fresh, &c).next_cursor;
    assert!(fresh.cursor.is_some());
    assert_eq!(check.revision, fresh.revision);
    check.cursor = fresh.cursor.clone();
    assert_eq!(collect(&clean, &other, &check, &c).status, Status::Stale);
    check.cursor = None;
    let original = collect(&clean, &other, &check, &c);
    assert_eq!(original.status, Status::Ok);
    assert_eq!(original.items.len(), 200);
    assert_eq!(original.items[199].uri, A);
    assert_eq!(original.items[199].range.start.line, 200);
    assert_eq!(java.parses(), 4);
    rt.revoke();
    let denied = collect(&p, &h, &fresh, &c);
    assert!(!matches!(denied.status, Status::Ok | Status::Partial));
    assert!(denied.items.is_empty());
}

#[test]
fn structure_pages_use_one_authorized_fact_read_beside_delivery_checks() {
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
    struct Inventory(AtomicUsize);
    impl WorkspaceFiles for Inventory {
        fn visit(&self, _: &Cancellation, f: &mut dyn FnMut(&str) -> Result<()>) -> Result<()> {
            f(API)
        }
        fn read(&self, uri: &str) -> Result<Arc<str>> {
            assert_eq!(uri, API);
            self.0.fetch_add(1, Relaxed);
            Ok("class Api { int field; void run(Long x){} void run(String x){} }".into())
        }
    }
    let rt = Runtime::new("W", "file:///fixture/", Arc::new(Budget::new(16_000_000))).unwrap();
    let java = JavaFacts::install(&rt, 4_000_000).unwrap();
    let input = Arc::new(Inventory(AtomicUsize::new(0)));
    let p = java.provider_with_files(rt.session("S").unwrap(), input.clone());
    let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
    let epoch = || h.revision();
    let v = Hosted::new(&h, "S", &epoch, Some(&p));
    let doc = Document {
        uri: API.into(),
        version: 1,
    };
    let c = Cancellation::default();
    let first = v.structure(&v.query("first", doc.clone(), None, 2), &c);
    assert_eq!(first.status, Status::Partial);
    assert_eq!(first.items[1].signature.as_deref(), Some("run(Long)"));
    let next = first.next_query("more").unwrap();
    let cancelled = Cancellation::default();
    cancelled.cancel();
    assert_eq!(v.structure(&next, &cancelled).status, Status::Cancelled);
    let last = v.structure(&next, &c);
    assert_eq!(last.status, Status::Partial);
    assert_eq!(last.items[0].signature.as_deref(), Some("run(String)"));
    assert_eq!(
        last.items[0].parent_id.as_ref(),
        Some(&first.items[0].symbol_id)
    );
    assert!(last.next_query("end").is_none());
    // Three Core source checks and one authorized file_facts per page.
    let reads = input.0.load(Relaxed);
    assert!(reads <= 8, "two pages read {reads} times");
    rt.apply(&[Change::Edit {
        session: "S".into(),
        document: Document { version: 2, ..doc },
        text: "class Api {}".into(),
    }])
    .unwrap();
    assert_eq!(v.structure(&next, &c).status, Status::Stale);
}

#[test]
fn project_diagnostics_do_not_rescan_every_target_for_call_free_files() {
    use hyper_lsp_core::editor::{Action, Editor, Entry, Scope};
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
    const Y: &str = "file:///fixture/Y.java";
    const Z: &str = "file:///fixture/Z.java";
    struct Project(AtomicUsize);
    impl WorkspaceFiles for Project {
        fn visit(&self, _: &Cancellation, f: &mut dyn FnMut(&str) -> Result<()>) -> Result<()> {
            f(API)?;
            for i in 0..64 {
                f(&format!("file:///fixture/F{i:02}.java"))?;
            }
            f(Y)?;
            f(Z)
        }
        fn read(&self, uri: &str) -> Result<Arc<str>> {
            self.0.fetch_add(1, Relaxed);
            match uri {
                API => Ok("interface Api { void run(Boolean id); }".into()),
                Y => Ok("class Y { Api api; void go(Integer id){ api.run(id); } }".into()),
                Z => Ok("class Z { Api api; void go(Integer id){ api.run(id); } }".into()),
                u if u.starts_with("file:///fixture/F") => Ok(format!(
                    "class {} {{}}",
                    u.rsplit_once('/').unwrap().1.trim_end_matches(".java")
                )
                .into()),
                _ => Err(Error::Denied),
            }
        }
    }
    let rt = Runtime::new("W", "file:///fixture/", Arc::new(Budget::new(16_000_000))).unwrap();
    let facts = JavaFacts::install(&rt, 4_000_000).unwrap();
    let files = Arc::new(Project(AtomicUsize::new(0)));
    let p = facts.provider_with_files(rt.session("S").unwrap(), files.clone());
    let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
    let epoch = || h.revision();
    let e = Editor::new(&h, "S", &epoch, Some(&p));
    let c = Cancellation::default();
    let mut next = Some(e.query("project", None, Action::Diagnostics(Scope::Project), 1));
    let mut reads = Vec::new();
    for expected in [Y, Z] {
        let page = e.run(next.take().unwrap(), &c);
        assert_eq!(page.status, Status::Partial);
        assert!(!page.complete);
        assert!(
            matches!(&page.items[..],[Entry::Diagnostic{location,rule,related,..}] if location.document.uri==expected && rule=="java.argument.type" && related[0].document.uri==API)
        );
        next = page.next;
        reads.push(files.0.swap(0, Relaxed));
    }
    assert!(next.is_none());
    // One source + facts pass, two caller lookups and room for delivery guards.
    assert!(
        reads.iter().all(|&n| n <= 4 * 67 + 12),
        "read callbacks per page: {reads:?}"
    );
}

#[test]
fn fluent_chain_reuses_only_the_current_proven_owner() {
    use hyper_lsp_core::editor::{Action, Editor, Entry};
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
    const CALL: &str = "file:///fixture/Caller.java";
    const TEXT: &str = "package app; import lib.Api; class Caller { Api<Long> a; void go(Long id){ a.open().ready().box().run(id); } }";
    const SOURCE: &str = "package lib; public interface Api<T> { lib.Api<T> open(); lib.Api<T> ready(); result.Z<T> box(); void run(Long id); }";
    struct Fluent(AtomicUsize);
    impl WorkspaceFiles for Fluent {
        fn visit(&self, c: &Cancellation, f: &mut dyn FnMut(&str) -> Result<()>) -> Result<()> {
            Files.visit(c, f)
        }
        fn read(&self, uri: &str) -> Result<Arc<str>> {
            self.0.fetch_add(1, Relaxed);
            match uri {
                API => Ok(SOURCE.into()),
                CALL => Ok(TEXT.into()),
                IMPL => Ok("package result; public interface Z<T> { void run(T id); }".into()),
                _ => Files.read(uri),
            }
        }
    }
    let rt = Runtime::new("W", "file:///fixture/", Arc::new(Budget::new(16_000_000))).unwrap();
    let java = JavaFacts::install(&rt, 4_000_000).unwrap();
    let files = Arc::new(Fluent(AtomicUsize::new(0)));
    let session = rt.session("S").unwrap();
    let p = java.provider_with_files(session.clone(), files.clone());
    let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
    let epoch = || h.revision();
    let editor = Editor::new(&h, "S", &epoch, Some(&p));
    let c = Cancellation::default();
    let doc = || {
        Some(Document {
            uri: CALL.into(),
            version: 1,
        })
    };
    let at = |n| position(TEXT, TEXT.find("run(").unwrap() + n).unwrap();
    let first = editor.run(editor.query("hover", doc(), Action::Hover(at(0)), 20), &c);
    assert!(
        matches!(&first.items[..],[Entry::Hover{source,signature,..}] if source.document.uri==IMPL && signature=="run(Long)"),
        "{:?}",
        first.items
    );
    let reads = files.0.load(Relaxed);
    // One owner scan, one terminal scan, and fact and delivery reads.
    assert!(reads <= 2 * 516 + 20, "reads={reads}");
    for (version, source, expect) in [
        (2, SOURCE.replace("ready()", "ready(Long id)"), None),
        (
            3,
            SOURCE.replace("lib.Api<T> ready()", "lib.Api<String> ready()"),
            Some("run(String)"),
        ),
    ] {
        rt.apply(&[Change::Edit {
            session: "S".into(),
            document: Document {
                uri: API.into(),
                version,
            },
            text: source.into(),
        }])
        .unwrap();
        assert_eq!(editor.revalidate(&first, &c), Err(Status::Stale));
        let p = java.provider_with_files(session.clone(), files.clone());
        let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
        let epoch = || h.revision();
        let view = Editor::new(&h, "S", &epoch, Some(&p));
        let run = |action| view.run(view.query("after", doc(), action, 20), &c);
        let missing = run(Action::Hover(at(0)));
        assert_eq!(missing.status, Status::Partial);
        assert!(missing.items.is_empty());
        let help = run(Action::SignatureHelp(at(4)));
        match expect {
            None => assert!(help.items.is_empty()),
            Some(sig) => assert!(
                matches!(&help.items[..],[Entry::SignatureHelp{signatures,..}] if signatures==&[sig]),
                "{:?}",
                help.items
            ),
        }
    }
}

#[cfg(all(windows, feature = "persistent"))]
#[test]
fn page_cost() {
    use std::{
        sync::atomic::{AtomicUsize, Ordering::Relaxed},
        time::Instant,
    };
    struct Input(
        Vec<(&'static str, Arc<str>)>,
        AtomicUsize,
        AtomicUsize,
        bool,
        AtomicUsize,
    );
    impl WorkspaceFiles for Input {
        fn visit(&self, _: &Cancellation, f: &mut dyn FnMut(&str) -> Result<()>) -> Result<()> {
            self.2.fetch_add(1, Relaxed);
            for (u, _) in &self.0 {
                f(u)?;
            }
            Ok(())
        }
        fn read(&self, u: &str) -> Result<Arc<str>> {
            if u != API {
                self.4.fetch_add(1, Relaxed);
            }
            self.1.fetch_add(1, Relaxed);
            self.0
                .iter()
                .find(|(v, _)| *v == u)
                .map(|(_, s)| {
                    if self.3 {
                        Arc::from(s.as_ref())
                    } else {
                        s.clone()
                    }
                })
                .ok_or(Error::Denied)
        }
    }
    let mode = std::env::var("PROBE").unwrap();
    let refs = true;
    let input = Arc::new(Input(
        if refs {
            let caller = |name: &str| {
                format!(
                    "class {name} {{Api api; void f(Long id){{\n{} }} }}",
                    "api.run(id);\n".repeat(5003)
                )
            };
            vec![
                ("file:///fixture/A.java", caller("A").into()),
                (API, Files.read(API).unwrap()),
                ("file:///fixture/B.java", caller("B").into()),
            ]
        } else {
            let mut text = String::from("class Api {\n");
            for i in 1..=10005 {
                text.push_str(&format!("void f{i}(){{}}\n"));
            }
            text.push('}');
            vec![(API, text.into())]
        },
        AtomicUsize::new(0),
        AtomicUsize::new(0),
        mode.ends_with("copy"),
        AtomicUsize::new(0),
    ));
    let disk = Disk::new();
    let budget = Arc::new(Budget::new(64_000_000));
    let rt =
        Runtime::open_cached("W", "file:///fixture/", budget.clone(), &disk.0, 64_000_000).unwrap();
    let java = JavaFacts::install(&rt, 4_000_000).unwrap();
    let p = java.provider_with_files(rt.session("S").unwrap(), input.clone());
    let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
    let epoch = || h.revision();
    let v = Hosted::new(&h, "S", &epoch, Some(&p));
    let c = Cancellation::default();
    for run in 0..3 {
        let mut q = v.query(
            "q",
            Document {
                uri: API.into(),
                version: 1,
            },
            None,
            200,
        );
        let mut r = request(&h, "references", 0, 20);
        r.limit = Some(200);
        let mut times = vec![];
        let mut count = 0;
        let before = java.parses();
        let start = Instant::now();
        for idx in 0..51 {
            let t = Instant::now();
            if refs {
                let page = if mode.starts_with("direct") {
                    let mut reply = None;
                    p.query(&h, &r, &c, &mut |v| {
                        assert!(reply.is_none());
                        reply = Some(v)
                    });
                    reply.unwrap()
                } else {
                    collect(&p, &h, &r, &c)
                };
                times.push(t.elapsed().as_micros());
                assert_eq!(page.status, Status::Ok);
                for it in page.items {
                    assert_eq!(it.range.start.line, count % 5003 + 1);
                    assert_eq!(it.range.start.character, 4);
                    assert_eq!(it.range.end.character, 7);
                    assert_eq!(
                        it.uri,
                        if count < 5003 {
                            "file:///fixture/A.java"
                        } else {
                            "file:///fixture/B.java"
                        }
                    );
                    count += 1;
                }
                r.cursor = page.next_cursor;
                assert_eq!(idx < 50, r.cursor.is_some());
            } else {
                let page = v.structure(&q, &c);
                times.push(t.elapsed().as_micros());
                assert_eq!(page.status, Status::Ok);
                for it in &page.items {
                    assert_eq!(it.selection.start.line, count);
                    count += 1;
                }
                if idx < 50 {
                    q = page.next_query("more").unwrap()
                } else {
                    assert!(page.next_query("tail").is_none());
                }
            }
        }
        assert_eq!(count, 10006);
        let all = start.elapsed().as_micros();
        let first = times[0];
        times.sort();
        let delivery = input.4.swap(0, Relaxed) - 102;
        println!(
            "MEASURE delivery={delivery} {mode} {run} first_us={first} all_us={all} p95_us={} reads={} visits={} parses={} lease_peak={}",
            times[48],
            input.1.swap(0, Relaxed),
            input.2.swap(0, Relaxed),
            java.parses() - before,
            budget.peak()
        );
    }
}

#[cfg(all(windows, feature = "persistent"))]
#[test]
fn delivery_controls() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
    const CALL: &str = "file:///fixture/Caller.java";
    struct Input {
        reads: AtomicUsize,
        api: AtomicUsize,
        live: AtomicBool,
        c: Cancellation,
        mode: &'static str,
    }
    impl WorkspaceFiles for Input {
        fn visit(&self, _: &Cancellation, f: &mut dyn FnMut(&str) -> Result<()>) -> Result<()> {
            f(API)?;
            f(CALL)
        }
        fn current(&self) -> bool {
            self.live.load(SeqCst)
        }
        fn read(&self, u: &str) -> Result<Arc<str>> {
            if u == API {
                if self.api.fetch_add(1, SeqCst) == 3 {
                    match self.mode {
                        "end-cancel" => self.c.cancel(),
                        "end-epoch" => self.live.store(false, SeqCst),
                        _ => {}
                    }
                }
                return Files.read(u);
            }
            assert_eq!(u, CALL);
            if self.reads.fetch_add(1, SeqCst) == 1 {
                match self.mode {
                    "cancel"=>self.c.cancel(),
                    "revoke"=>self.live.store(false,SeqCst),
                    "denied"=>return Err(Error::Denied),
                    "utf16"=>return Ok("class Caller {Api api; void f(Long id){\napi.run(id);\naaa\u{1F600}run(id);\n}}".into()),
                    _=>{}
                }
            }
            Ok("class Caller {Api api; void f(Long id){\napi.run(id);\napi.run(id);\n}}".into())
        }
    }
    let mut failures = Vec::new();
    for mode in [
        "valid",
        "cancel",
        "revoke",
        "denied",
        "utf16",
        "foreign",
        "end-cancel",
        "end-epoch",
    ] {
        let rt = Runtime::new("W", "file:///fixture/", Arc::new(Budget::new(32_000_000))).unwrap();
        let java = JavaFacts::install(&rt, 4_000_000).unwrap();
        let c = Cancellation::default();
        let input = Arc::new(Input {
            reads: AtomicUsize::new(0),
            api: AtomicUsize::new(0),
            live: AtomicBool::new(true),
            c: c.clone(),
            mode,
        });
        let p = java.provider_with_files(rt.session("S").unwrap(), input.clone());
        let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
        assert!(h.has_manifest());
        let mut r = request(&h, "references", 0, 20);
        r.limit = Some(200);
        if mode == "foreign" {
            r.session_id = "B".into();
        }
        let mut reply = None;
        p.query(&h, &r, &c, &mut |v| {
            assert!(reply.is_none());
            reply = Some(v)
        });
        let page = reply.unwrap();
        println!(
            "CONTROL {mode} {:?} n={} api={} target={}",
            page.status,
            page.items.len(),
            input.api.load(SeqCst),
            input.reads.load(SeqCst)
        );
        if mode == "valid" {
            assert_eq!(page.status, Status::Ok);
            assert_eq!(page.items.len(), 2);
            if input.reads.load(SeqCst) != 2 {
                failures.push("per-item reads");
            }
        } else {
            if matches!(page.status, Status::Ok | Status::Partial)
                || !page.items.is_empty()
                || page.next_cursor.is_some()
                || page.complete
            {
                failures.push(mode);
            }
        }
    }
    assert!(failures.is_empty(), "{failures:?}");
}
