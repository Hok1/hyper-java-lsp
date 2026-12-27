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

#[cfg(all(windows, feature = "persistent"))]
#[test]
fn chain_cost() {
    use hyper_lsp_core::editor::{Action, Editor, Entry};
    use std::{
        collections::BTreeMap,
        sync::atomic::{AtomicUsize, Ordering::Relaxed},
        time::Instant,
    };
    const USE: &str = "file:///fixture/Caller.java";
    const BOX: &str = "file:///fixture/Box.java";
    struct Sources(BTreeMap<String, Arc<str>>, AtomicUsize, AtomicUsize);
    impl WorkspaceFiles for Sources {
        fn visit(&self, _: &Cancellation, f: &mut dyn FnMut(&str) -> Result<()>) -> Result<()> {
            self.2.fetch_add(1, Relaxed);
            for k in self.0.keys() {
                f(k)?;
            }
            Ok(())
        }
        fn read(&self, u: &str) -> Result<Arc<str>> {
            self.1.fetch_add(1, Relaxed);
            self.0.get(u).cloned().ok_or(Error::Denied)
        }
    }
    let mut files = BTreeMap::<String, Arc<str>>::new();
    for i in 0..128 {
        files.insert(
            format!("file:///fixture/F{i}.java"),
            format!("package extra; class F{i} {{ String s; }}").into(),
        );
    }
    files.insert(
        BOX.into(),
        "package repo; public interface Box<T> { String find(String x); T find(T x); }".into(),
    );
    files.insert(
        "file:///fixture/Other.java".into(),
        "package fake; public interface Box<T> { T find(T x); }".into(),
    );
    for i in 0..8 {
        let ret = if i == 7 {
            "repo.Box<Long>".into()
        } else {
            format!("factory.Link{}", i + 1)
        };
        let mut source = format!(
            "package factory; public interface Link{i} {{ {ret} next(); void find(Long id); "
        );
        if i == 0 {
            for j in 0..7 {
                source.push_str(&format!("factory.Link0 step{j}(); "));
            }
            source.push_str("repo.Box<Long> box(); missing.Unknown broken(); ");
        }
        source.push('}');
        files.insert(format!("file:///fixture/Link{i}.java"), source.into());
    }
    let mode = std::env::var("PROBE").unwrap();
    let expr = match mode.as_str() {
        "direct" => "b".to_string(),
        "one" => "g.box()".to_string(),
        "distinct" => format!("g{}", ".next()".repeat(8)),
        "fluent" => "g.step0().step1().step2().step3().step4().step5().step6().box()".to_string(),
        "missing" => "g.step0().broken()".to_string(),
        _ => panic!(),
    };
    let src = format!(
        "package app; import factory.Link0; import repo.Box; class Caller {{ Link0 g; Box<Long> b; \r\n void go(Long id){{ /* \u{1f600} */ {expr}.find(id); }} }}"
    );
    let at = |n| position(&src, src.find("find(").unwrap() + n).unwrap();
    files.insert(USE.into(), src.clone().into());
    assert_eq!(files.len(), 139);
    let inputs = Arc::new(Sources(files, AtomicUsize::new(0), AtomicUsize::new(0)));
    let disk = Disk::new();
    let budget = Arc::new(Budget::new(32_000_000));
    let rt =
        Runtime::open_cached("W", "file:///fixture/", budget.clone(), &disk.0, 32_000_000).unwrap();
    let java = JavaFacts::install(&rt, 4_000_000).unwrap();
    let p = java.provider_with_files(rt.session("S").unwrap(), inputs.clone());
    let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
    let epoch = || h.revision();
    let editor = Editor::new(&h, "S", &epoch, Some(&p));
    let c = Cancellation::default();
    for name in ["hover", "signature", "complete"] {
        let mut samples = vec![];
        let mut counters = None;
        for n in 0..21 {
            let op = match name {
                "hover" => Action::Hover(at(1)),
                "signature" => Action::SignatureHelp(at(5)),
                _ => Action::Completion {
                    position: at(2),
                    trigger: None,
                },
            };
            let parses = java.parses();
            let hits = rt.cache_stats().unwrap().hits;
            let start = Instant::now();
            let page = editor.run(
                editor.query(
                    "x",
                    Some(Document {
                        uri: USE.into(),
                        version: 1,
                    }),
                    op,
                    20,
                ),
                &c,
            );
            let elapsed = start.elapsed().as_micros();
            let reads = inputs.1.swap(0, Relaxed);
            let visits = inputs.2.swap(0, Relaxed);
            let delta = java.parses() - parses;
            let hits = rt.cache_stats().unwrap().hits - hits;
            assert_eq!(page.status, Status::Partial);
            assert!(page.next.is_none());
            if mode == "missing" {
                assert!(page.items.is_empty(), "{:?}", page.items);
            } else {
                match name {
                    "hover" => assert!(
                        matches!(&page.items[..],[Entry::Hover{source,signature,..}] if source.document.uri==BOX && signature=="find(Long)"),
                        "{:?}",
                        page.items
                    ),
                    "signature" => assert!(
                        matches!(&page.items[..],[Entry::SignatureHelp{signatures,active_signature,..}] if signatures==&["find(String)","find(Long)"] && *active_signature==1),
                        "{:?}",
                        page.items
                    ),
                    _ => assert!(
                        matches!(&page.items[..],[Entry::Completion{label:a,..},Entry::Completion{label:b,..}] if a=="find(String)"&&b=="find(Long)"),
                        "{:?}",
                        page.items
                    ),
                }
            }
            if n == 0 {
                println!("FIRST {mode} {name} us={elapsed} parses={delta} hits={hits}");
            } else {
                assert_eq!(delta, 0);
                assert_eq!(
                    *counters.get_or_insert((reads, visits, hits)),
                    (reads, visits, hits)
                );
                samples.push(elapsed);
            }
        }
        samples.sort();
        let (reads, visits, hits) = counters.unwrap();
        println!(
            "MEASURE {mode} {name} median_us={} p95_us={} reads={reads} visits={visits} hits={hits} lease_peak={}",
            (samples[9] + samples[10]) / 2,
            samples[18],
            budget.peak()
        );
    }
}
