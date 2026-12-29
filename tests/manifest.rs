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
    let java = JavaFacts::install(&rt, 4_000_000).unwrap();
    let p = java.provider_with_files(session.clone(), Arc::new(Files));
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
            // One implementation lookup and two reference pages share the
            // verified base facts even though no saved source stays resident.
            assert!(session.handle().list().is_empty());
            #[cfg(windows)]
            assert_eq!(java.parses(), 516);
            rt.apply(&[Change::Saved {
                uri: API.into(),
                text: "interface Api {}".into(),
            }])
            .unwrap();
            assert_eq!(collect(&p, &h, &next, &c).status, Status::Stale);
        }
    }
}

#[cfg(windows)]
#[test]
fn warm_manifest_rechecks_grant_and_current_bytes() {
    struct Grant(Option<&'static str>);
    impl WorkspaceFiles for Grant {
        fn visit(&self, _: &Cancellation, f: &mut dyn FnMut(&str) -> Result<()>) -> Result<()> {
            f(API)?;
            f(IMPL)
        }
        fn read(&self, uri: &str) -> Result<Arc<str>> {
            match uri {
                API => Files.read(API),
                IMPL => self.0.map(Arc::from).ok_or(Error::Denied),
                _ => Err(Error::Denied),
            }
        }
    }

    let rt = Runtime::new("W", "file:///fixture/", Arc::new(Budget::new(16_000_000))).unwrap();
    let java = JavaFacts::install(&rt, 4_000_000).unwrap();
    let session = rt.session("S").unwrap();
    let query = |text| {
        let p = java.provider_with_files(session.clone(), Arc::new(Grant(text)));
        let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
        collect(
            &p,
            &h,
            &request(&h, "implementation", 0, 20),
            &Cancellation::default(),
        )
    };
    let original = Some("class Z implements Api {public void run(Long id){} }");
    let first = query(original);
    assert_eq!(first.status, Status::Ok);
    assert_eq!(first.items.len(), 1);
    assert_eq!(first.items[0].uri, IMPL);
    assert_eq!(query(original).items, first.items);
    assert_eq!(java.parses(), 2);
    let denied = query(None);
    assert!(!matches!(denied.status, Status::Ok | Status::Partial));
    assert!(denied.items.is_empty() && !denied.complete && denied.next_cursor.is_none());
    assert_eq!(java.parses(), 2);
    let changed = query(Some(
        "\nclass Z implements Api {public void run(Long id){} }",
    ));
    assert_eq!(changed.status, Status::Ok);
    assert_eq!(changed.items.len(), 1);
    assert_eq!(changed.items[0].range.start.line, 1);
    assert_eq!(java.parses(), 3);
    assert!(session.handle().list().is_empty());
}

#[test]
fn workspace_scan_does_not_fill_the_shared_budget() {
    let budget = Arc::new(Budget::new(16_000_000));
    let rt = Runtime::new("W", "file:///fixture/", budget.clone()).unwrap();
    let java = JavaFacts::install(&rt, 4_000_000).unwrap();
    let p = java.provider_with_files(rt.session("S").unwrap(), Arc::new(Files));
    let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
    let initial = budget.in_use();
    let mut r: Request = serde_json::from_value(serde_json::json!({
        "contract":"H1","workspaceId":"W","sessionId":"S","revision":h.revision(),
        "operation":"workspaceSymbol","query":"RuN","limit":1,"requestId":"symbols"
    }))
    .unwrap();
    let c = Cancellation::default();
    let first = collect(&p, &h, &r, &c);
    assert_eq!(first.status, Status::Ok);
    assert_eq!(first.items.len(), 1);
    assert_eq!(first.items[0].uri, API);
    r.cursor = first.next_cursor;
    assert!(r.cursor.is_some());
    let last = collect(&p, &h, &r, &c);
    assert_eq!(last.items.len(), 1);
    assert_eq!(last.items[0].uri, IMPL);
    assert!(last.complete && last.next_cursor.is_none());
    r.query = Some("other".into());
    assert_eq!(collect(&p, &h, &r, &c).status, Status::Stale);
    assert_eq!(budget.in_use(), initial);
}

#[test]
fn workspace_page_checks_files_past_the_last_visible_match() {
    struct Tail(bool);
    impl WorkspaceFiles for Tail {
        fn visit(&self, _: &Cancellation, f: &mut dyn FnMut(&str) -> Result<()>) -> Result<()> {
            f(API)?;
            f(IMPL)
        }
        fn read(&self, uri: &str) -> Result<Arc<str>> {
            if uri == IMPL {
                if self.0 {
                    return Err(Error::Denied);
                }
                return Ok("class Z { void broken(".into());
            }
            Files.read(uri)
        }
    }
    let rt = Runtime::new("W", "file:///fixture/", Arc::new(Budget::new(16_000_000))).unwrap();
    let java = JavaFacts::install(&rt, 4_000_000).unwrap();
    let session = rt.session("S").unwrap();
    let run = |deny| {
        let p = java.provider_with_files(session.clone(), Arc::new(Tail(deny)));
        let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
        let r = serde_json::from_value(serde_json::json!({
            "contract":"H1","workspaceId":"W","sessionId":"S","revision":h.revision(),
            "operation":"workspaceSymbol","query":"run","limit":1,"requestId":"tail"
        }))
        .unwrap();
        collect(&p, &h, &r, &Cancellation::default())
    };
    let partial = run(false);
    assert_eq!(partial.status, Status::Partial);
    assert!(!partial.complete && partial.reason.is_some());
    assert_eq!(partial.items.len(), 1);
    assert_eq!(partial.items[0].uri, API);
    let denied = run(true);
    assert!(!matches!(denied.status, Status::Ok | Status::Partial));
    assert!(denied.items.is_empty() && !denied.complete);
}

#[test]
fn workspace_xml_candidates_keep_their_confidence_on_both_pages() {
    struct Mapper;
    impl WorkspaceFiles for Mapper {
        fn visit(&self, _: &Cancellation, f: &mut dyn FnMut(&str) -> Result<()>) -> Result<()> {
            f("file:///fixture/Dao.xml")
        }
        fn read(&self, uri: &str) -> Result<Arc<str>> {
            assert_eq!(uri, "file:///fixture/Dao.xml");
            Ok(r#"<mapper namespace="p.Dao"><select id="findOne">select 1</select><select id="findAll">select 2</select></mapper>"#.into())
        }
    }
    let rt = Runtime::new("W", "file:///fixture/", Arc::new(Budget::new(16_000_000))).unwrap();
    let java = JavaFacts::install(&rt, 4_000_000).unwrap();
    let p = java.provider_with_files(rt.session("S").unwrap(), Arc::new(Mapper));
    let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
    let mut r: Request = serde_json::from_value(serde_json::json!({
        "contract":"H1","workspaceId":"W","sessionId":"S","revision":h.revision(),
        "operation":"workspaceSymbol","query":"find","limit":1,"requestId":"xml"
    }))
    .unwrap();
    for name in ["findOne", "findAll"] {
        let page = collect(&p, &h, &r, &Cancellation::default());
        assert_eq!(page.status, Status::Partial, "{page:?}");
        assert!(!page.complete && page.reason.is_some());
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].name, name);
        assert_eq!(page.items[0].confidence, Confidence::Inferred);
        r.cursor = page.next_cursor;
    }
    assert!(r.cursor.is_none());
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
    #[cfg(all(windows, not(feature = "persistent")))]
    assert_eq!(java.parses(), 266);
    #[cfg(all(windows, feature = "persistent"))]
    {
        assert_eq!(java.parses(), 0);
        // The first pass validates 266 SQLite rows. Three further passes
        // reauthorize and hash the sources, then reuse Core's leased slots.
        let stats = rt.cache_stats().unwrap();
        assert_eq!((stats.hits, stats.misses, stats.writes), (266, 0, 0));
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
    // Three Core source checks and one authorized joint read per page.
    #[cfg(windows)]
    assert_eq!(java.parses(), 1);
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

struct Sources(std::collections::BTreeMap<&'static str, &'static str>);
impl WorkspaceFiles for Sources {
    fn visit(&self, _: &Cancellation, f: &mut dyn FnMut(&str) -> Result<()>) -> Result<()> {
        for uri in self.0.keys() {
            f(uri)?
        }
        Ok(())
    }
    fn read(&self, uri: &str) -> Result<Arc<str>> {
        self.0.get(uri).map(|&s| s.into()).ok_or(Error::Denied)
    }
}
#[test]
fn production_method_finds_authorized_test_callers_by_reverse_visibility() {
    check_test_scope(false);
    check_test_scope(true);
}
fn check_test_scope(with_shadow: bool) {
    const CLOCK: &str = "file:///fixture/lib/src/main/java/p/Clock.java";
    const FIRST: &str = "file:///fixture/app/src/test/java/p/AppTest.java";
    const LAST: &str = "file:///fixture/lib/src/test/java/p/ControlledClock.java";
    let mut files = Sources(std::collections::BTreeMap::from([
        (
            "file:///fixture/app/pom.xml",
            "<project><groupId>g</groupId><artifactId>app</artifactId><dependencies><dependency><groupId>g</groupId><artifactId>lib</artifactId><scope>test</scope></dependency></dependencies></project>",
        ),
        (
            "file:///fixture/lib/pom.xml",
            "<project><groupId>g</groupId><artifactId>lib</artifactId></project>",
        ),
        (
            "file:///fixture/unrelated/pom.xml",
            "<project><groupId>g</groupId><artifactId>unrelated</artifactId></project>",
        ),
        (
            "file:///fixture/shadow/pom.xml",
            "<project><groupId>g</groupId><artifactId>shadow</artifactId><dependencies><dependency><groupId>g</groupId><artifactId>lib</artifactId></dependency></dependencies></project>",
        ),
        (
            "file:///fixture/shadow/src/test/java/p/Clock.java",
            "package p; interface Clock { long getTime(); }",
        ),
        (
            "file:///fixture/shadow/src/test/java/p/Local.java",
            "package p; class Local { Clock clock; long now(){return clock.getTime();} }",
        ),
        (
            CLOCK,
            "package p; public interface Clock { long getTime(); long getTime(Long n); }",
        ),
        (
            FIRST,
            "package p; class AppTest { Clock clock; long now(Long n){clock.getTime(n);return clock.getTime();} }",
        ),
        (
            LAST,
            "package p; class ControlledClock { Clock actualClock; long now(){return actualClock.getTime();} }",
        ),
        (
            "file:///fixture/unrelated/src/test/java/p/Other.java",
            "package p; class Other { Clock clock; long now(){return clock.getTime();} }",
        ),
    ]));
    if !with_shadow {
        files.0.retain(|uri, _| !uri.contains("/shadow/"));
        files.0.insert(
            "file:///fixture/lib/src/test/java/p/Broken.java",
            "package p; class Broken {void incomplete(",
        );
    }
    let at = files.read(CLOCK).unwrap().find("getTime").unwrap() as u32;
    let rt = Runtime::new("W", "file:///fixture/", Arc::new(Budget::new(16_000_000))).unwrap();
    let p = JavaFacts::install(&rt, 4_000_000)
        .unwrap()
        .provider_with_files(rt.session("S").unwrap(), Arc::new(files));
    let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
    let mut q = request(&h, "references", 0, at);
    q.document.as_mut().unwrap().uri = CLOCK.into();
    for uri in [FIRST, LAST] {
        let page = collect(&p, &h, &q, &Cancellation::default());
        assert_eq!(page.items.len(), 1, "{page:?}");
        assert_eq!(page.items[0].uri, uri);
        let text = h.read("S", uri).unwrap().text;
        assert_eq!(
            page.items[0].range.start.character as usize,
            text.find("getTime()").unwrap()
        );
        assert_eq!(page.status, Status::Partial);
        assert!(!page.complete && page.reason.is_some());
        q.cursor = page.next_cursor;
        assert_eq!(q.cursor.is_some(), uri == FIRST);
    }
}

#[test]
fn test_static_import_competition_is_partial_for_both_owners() {
    const A: &str = "file:///fixture/src/main/java/p/A.java";
    const B: &str = "file:///fixture/src/main/java/p/B.java";
    let files = Sources(std::collections::BTreeMap::from([
        (
            A,
            "package p; public class A { public static void run(){} }",
        ),
        (
            B,
            "package p; public class B { public static void run(){} }",
        ),
        (
            "file:///fixture/src/test/java/q/Usage.java",
            "package q; import static p.A.run; import static p.B.run; class Usage { int x; void go(){run();} }",
        ),
    ]));
    let at = files.read(A).unwrap().find("run").unwrap() as u32;
    let rt = Runtime::new("W", "file:///fixture/", Arc::new(Budget::new(16_000_000))).unwrap();
    let p = JavaFacts::install(&rt, 4_000_000)
        .unwrap()
        .provider_with_files(rt.session("S").unwrap(), Arc::new(files));
    let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
    for uri in [A, B] {
        let mut q = request(&h, "references", 0, at);
        q.document.as_mut().unwrap().uri = uri.into();
        let page = collect(&p, &h, &q, &Cancellation::default());
        assert_eq!(page.status, Status::Partial, "{uri} {page:?}");
        assert!(page.items.is_empty() && !page.complete && page.reason.is_some());
    }
}

#[cfg(all(windows, feature = "persistent"))]
#[test]
fn saturated_store_keeps_late_methods_and_gaps_without_serializing_every_miss() {
    use std::sync::atomic::{AtomicBool, Ordering};
    struct Wide(String, AtomicBool);
    const MID: &str = "file:///fixture/Mid.java";
    const A: &str = "file:///fixture/StaticA.java";
    const B: &str = "file:///fixture/StaticB.java";
    const TEST: &str = "file:///fixture/src/test/java/Calls.java";
    const TYPE: &str = "file:///fixture/ZZUser.java";
    const CALLER: &str = "file:///fixture/ZZCaller.java";
    const BROKEN: &str = "file:///fixture/ZZIncomplete.java";
    impl WorkspaceFiles for Wide {
        fn visit(&self, _: &Cancellation, f: &mut dyn FnMut(&str) -> Result<()>) -> Result<()> {
            for i in 0..160 {
                f(&format!("file:///fixture/A0{i:03}.java"))?;
            }
            f(API)?;
            f(MID)?;
            f(A)?;
            f(B)?;
            f(IMPL)?;
            f(CALLER)?;
            f(BROKEN)?;
            f(TYPE)?;
            f(TEST)
        }
        fn read(&self, u: &str) -> Result<Arc<str>> {
            if u == TYPE && self.1.load(Ordering::Relaxed) {
                return Err(Error::Denied);
            }
            Ok(match u{
                MID=>"package p; interface Mid extends Api {}".into(),
                A=>"package p; public class StaticA { public static void load(){} }".into(),
                B=>"package p; public class StaticB { public static void load(){} }".into(),
                TEST=>"import static p.StaticA.load; import static p.StaticB.load; class Calls { void go(){load();} }".into(),
                TYPE=>"package p; import lombok.Getter; @Getter class User { String name; }".into(),
                API=>"package p; interface Api { long run(); long run(Long arg); }".into(),
                IMPL=>"package p; class Z implements Mid { public long run(){return 0;} public long run(Long arg){return 1;} }".into(),
                CALLER=>"package p; class Caller { User user; String lookup(){return user.getName();} Api api; long test(Long n){api.run(n); return api.run();} }".into(),
                BROKEN=>"class Draft { void open(".into(),
                _ if u.starts_with("file:///fixture/A0")=>self.0.as_str().into(),
                _=>return Err(Error::Denied),
            })
        }
    }
    let files = Arc::new(Wide(
        format!(
            "class F {{ {} }}",
            (0..48)
                .map(|i| format!("int method{i}(){{return {i};}}"))
                .collect::<String>()
        ),
        AtomicBool::new(false),
    ));
    let dir = Disk::new();
    let budget = Arc::new(Budget::new(16_000_000));
    let rt =
        Runtime::open_cached("W", "file:///fixture/", budget.clone(), &dir.0, 1_500_000).unwrap();
    let java = JavaFacts::install(&rt, 65_536).unwrap();
    let p = java.provider_with_files(rt.session("S").unwrap(), files.clone());
    let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
    let c = Cancellation::default();
    let initial = budget.in_use();
    for (op, src, dst) in [
        ("references", API, CALLER),
        ("definition", CALLER, API),
        ("implementation", API, IMPL),
    ] {
        let offset = |u| {
            let t = files.read(u).unwrap();
            t.find("run()").unwrap() as u32
        };
        let mut r = request(&h, op, 0, offset(src));
        r.document.as_mut().unwrap().uri = src.into();
        let before = java.full_extractions();
        let page = collect(&p, &h, &r, &c);
        assert_eq!(page.items.len(), 1, "{page:?}");
        assert!(page.next_cursor.is_none());
        assert_eq!(page.items[0].uri, dst);
        assert_eq!(page.items[0].range.start.character, offset(dst));
        if op == "references" {
            assert_eq!(page.status, Status::Partial);
            assert!(!page.complete);
        }
        // Core counts read-only probes as loads too. Only the full
        // extractor constructs the v11 payload and attempts publication.
        let loads = java.full_extractions() - before;
        // Each 48-method record includes the full declaration section.
        // Even allowing for the source and page overhead, 32 such cold
        // rows already exceed the entire 499712-byte database.
        eprintln!("method {op} loads={loads}");
        assert!(loads <= 32, "{op} loaded {loads} failed/cold v11 rows");
    }

    // After the first pass, durable hits should not promote the entire
    // SQLite prefix to long-lived memory. Include slot metadata in this check.
    let retained = budget.in_use() - initial;
    eprintln!(
        "saturated retained={retained} disk={} parses={}",
        rt.cache_stats().unwrap().database_bytes,
        java.parses()
    );
    assert!(
        retained < 200_000,
        "saturated scan retained {retained} bytes"
    );

    let at = files.read(CALLER).unwrap().find("getName").unwrap() as u32;
    let mut query = request(&h, "definition", 0, at);
    query.document.as_mut().unwrap().uri = CALLER.into();
    let page = collect(&p, &h, &query, &c);
    assert_eq!(page.items.len(), 1, "{page:?}");
    assert_eq!(page.items[0].uri, TYPE);
    assert_eq!(
        page.items[0].range.start.character,
        files.read(TYPE).unwrap().find("name;").unwrap() as u32
    );
    for uri in [A, B] {
        let mut refs = request(
            &h,
            "references",
            0,
            files.read(uri).unwrap().find("load()").unwrap() as u32,
        );
        refs.document.as_mut().unwrap().uri = uri.into();
        let ambiguous = collect(&p, &h, &refs, &c);
        assert!(
            ambiguous.items.is_empty() && !ambiguous.complete,
            "{ambiguous:?}"
        );
        assert_eq!(ambiguous.status, Status::Partial);
        assert!(ambiguous.reason.as_deref().unwrap().contains("test calls"));
    }

    files.1.store(true, Ordering::Relaxed);
    let page = collect(&p, &h, &query, &c);
    assert!(
        page.items.is_empty() && !page.complete && page.status != Status::Ok,
        "{page:?}"
    );
}

#[cfg(all(windows, feature = "persistent"))]
#[test]
fn verified_sqlite_method_targets_are_reauthorized_and_released() {
    let disk = Disk::new();
    let budget = Arc::new(Budget::new(16_000_000));
    let open = || {
        Runtime::open_cached("W", "file:///fixture/", budget.clone(), &disk.0, 64_000_000).unwrap()
    };
    let original = "class Z implements Api {public void run(Long id){} }";
    let changed = "class Z implements Api {public void ran(Long id){} }";
    assert_eq!(original.len(), changed.len());
    let c = Cancellation::default();
    let query = |java: &JavaFacts,
                 session: &Arc<hyper_lsp_core::shared::Session>,
                 text: Option<&'static str>| {
        let mut files = Sources(std::collections::BTreeMap::from([(
            API,
            "interface Api {void run(Long id);}",
        )]));
        if let Some(text) = text {
            files.0.insert(IMPL, text);
        }
        let p = java.provider_with_files(session.clone(), Arc::new(files));
        let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
        collect(&p, &h, &request(&h, "implementation", 0, 20), &c)
    };
    {
        let rt = open();
        let java = JavaFacts::install(&rt, 4_000_000).unwrap();
        let s = rt.session("S").unwrap();
        assert_eq!(query(&java, &s, Some(original)).items[0].uri, IMPL);
        assert_eq!(java.parses(), 2);
        assert_eq!(rt.cache_stats().unwrap().writes, 2);
    }
    assert_eq!(budget.in_use(), 0);
    let rt = open();
    let base = rt.cache_stats().unwrap().reserved_bytes;
    let java = JavaFacts::install(&rt, 4_000_000).unwrap();
    let s = rt.session("S").unwrap();
    for _ in 0..3 {
        assert_eq!(query(&java, &s, Some(original)).items[0].uri, IMPL);
        assert_eq!(java.parses(), 0);
        assert_eq!(rt.cache_stats().unwrap().hits, 2);
    }
    assert!(budget.in_use() > base);
    let empty = |page: Page| {
        assert_eq!(page.status, Status::Ok, "{page:?}");
        assert!(page.complete && page.items.is_empty() && page.next_cursor.is_none());
    };
    empty(query(&java, &s, None));
    empty(query(&java, &s, Some(changed)));
    assert_eq!(java.parses(), 1);
    empty(query(&java, &s, Some(changed)));
    assert_eq!(java.parses(), 1);
    println!(
        "verified Java targets hot={} peak={}",
        budget.in_use(),
        budget.peak()
    );
    drop(s);
    assert_eq!(budget.in_use(), base);
    let s = rt.session("S").unwrap();
    empty(query(&java, &s, Some(changed)));
    assert_eq!(java.parses(), 1);
    let old = s.handle_with_files(Arc::new(Files));
    rt.try_revoke().unwrap();
    assert!(old.read_with_facts("S", java.analysis(), IMPL, &c).is_err());
    assert_eq!(budget.in_use(), 0);
}

#[cfg(all(windows, feature = "persistent"))]
#[test]
fn saturated_scan_reuses_verified_tail_without_reparsing_or_trusting_changed_content() {
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
    struct Inventory(String, AtomicUsize);
    const ORIGINAL: &str = "class Z implements Api {public void run(){} }";
    const CHANGED: &str = "class Z implements Api {public void ran(){} }";
    impl WorkspaceFiles for Inventory {
        fn visit(&self, c: &Cancellation, f: &mut dyn FnMut(&str) -> Result<()>) -> Result<()> {
            for i in 0..48 {
                if c.cancelled() {
                    return Err(Error::Cancelled);
                }
                f(&format!("file:///fixture/A{i:03}.java"))?;
            }
            f(API)?;
            f(IMPL)
        }
        fn read(&self, u: &str) -> Result<Arc<str>> {
            match u {
                API => Ok("interface Api {void run();}".into()),
                IMPL => match self.1.load(Relaxed) {
                    0 => Ok(ORIGINAL.into()),
                    1 => Ok(CHANGED.into()),
                    3 if self.1.swap(0, Relaxed) == 3 => Err(Error::Unavailable),
                    _ => Err(Error::Denied),
                },
                u if u.starts_with("file:///fixture/A0") => Ok(self.0.as_str().into()),
                _ => Err(Error::Denied),
            }
        }
    }
    let files = Arc::new(Inventory(
        format!(
            "class F {{ {} }}",
            (0..48)
                .map(|i| format!("int method{i}(){{return {i};}}"))
                .collect::<String>()
        ),
        0.into(),
    ));
    let disk = Disk::new();
    let budget = Arc::new(Budget::new(16_000_000));
    let open = || {
        Runtime::open_cached("W", "file:///fixture/", budget.clone(), &disk.0, 1_500_000).unwrap()
    };
    let c = Cancellation::default();
    {
        let rt = open();
        let java = JavaFacts::install(&rt, 65536).unwrap();
        let s = rt.session("S").unwrap();
        let h = s.handle_with_files(files.clone());
        h.file_facts("S", java.analysis(), IMPL, &c).unwrap();
        assert_eq!(rt.cache_stats().unwrap().writes, 1);
    }
    assert_eq!(budget.in_use(), 0);
    let rt = open();
    let java = JavaFacts::install(&rt, 65536).unwrap();
    let s = rt.session("S").unwrap();
    let run = |session: Arc<hyper_lsp_core::shared::Session>, id: &str| {
        let p = java.provider_with_files(session, files.clone());
        let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
        let mut r = request(&h, "implementation", 0, 20);
        r.session_id = id.into();
        collect(&p, &h, &r, &c)
    };
    let query = || run(s.clone(), "S");
    let assert_empty = |page: Page| {
        assert!(
            page.status == Status::Ok
                && page.complete
                && page.items.is_empty()
                && page.next_cursor.is_none(),
            "{page:?}"
        );
    };
    let page = query();
    assert_eq!(page.items.len(), 1, "{page:?}");
    assert_eq!(page.items[0].uri, IMPL);
    let stats = rt.cache_stats().unwrap();
    let parses = java.parses();
    println!(
        "TAIL parses={parses} hits={} misses={} writes={} live={}",
        stats.hits,
        stats.misses,
        stats.writes,
        budget.in_use()
    );
    assert_eq!(ORIGINAL.len(), CHANGED.len());
    files.1.store(1, Relaxed);
    assert_empty(query());
    files.1.store(0, Relaxed);
    let old = s.handle_with_files(files.clone());
    {
        let held = old
            .reserve(16_000_000 - budget.in_use() - ORIGINAL.len())
            .unwrap();
        let pair = old
            .read_cached_facts("S", java.analysis(), IMPL, &c)
            .unwrap();
        assert_eq!(&*pair.snapshot.text, ORIGINAL);
        assert!(pair.facts.is_none());
        drop((pair, held));
    }
    let second = rt.session("B").unwrap();
    for (id, text) in [
        ("S", CHANGED),
        ("B", "class Z implements Api {public void run(){ } }"),
    ] {
        rt.apply(&[Change::Edit {
            session: id.into(),
            document: Document {
                uri: IMPL.into(),
                version: 2,
            },
            text: text.into(),
        }])
        .unwrap();
    }
    assert!(matches!(
        old.read_cached_facts("S", java.analysis(), IMPL, &c),
        Err(Error::Stale)
    ));
    assert_empty(query());
    assert_eq!(run(second.clone(), "B").items[0].uri, IMPL);
    rt.apply(&[Change::Close {
        session: "S".into(),
        uri: IMPL.into(),
    }])
    .unwrap();
    assert_eq!(query().items[0].uri, IMPL);
    rt.apply(&[Change::Close {
        session: "B".into(),
        uri: IMPL.into(),
    }])
    .unwrap();
    files.1.store(3, Relaxed);
    let unavailable = query();
    assert!(
        unavailable.items.is_empty() && !unavailable.complete && unavailable.status != Status::Ok,
        "{unavailable:?}"
    );
    files.1.store(2, Relaxed);
    let denied = query();
    assert!(
        denied.items.is_empty() && !denied.complete && denied.status != Status::Ok,
        "{denied:?}"
    );
    rt.try_revoke().unwrap();
    assert_eq!(budget.in_use(), 0);
    assert_eq!(
        parses, 49,
        "only the 48 new files and Api.java need parsing"
    );
    assert_eq!(stats.hits, 1, "Z.java was persisted before reopening");
}

#[cfg(all(windows, feature = "persistent"))]
#[test]
fn mapper_is_durable_in_both_directions_and_session_edits_are_private() {
    const XML: &str = "file:///fixture/Mapper.xml";
    const J: &str = "interface Api {void run();}";
    const X: &str = r#"<mapper namespace="Api"><select id="run">select 1</select></mapper>"#;
    let disk = Disk::new();
    let files = Arc::new(Sources(std::collections::BTreeMap::from([
        (API, J),
        (XML, X),
    ])));
    for cold in [true, false] {
        let rt = disk.open();
        let java = JavaFacts::install(&rt, 1_000_000).unwrap();
        assert_eq!(
            java.mapper_analysis().config,
            "java:direct2:tree-sitter-java-0.23.5:null"
        );
        assert_ne!(java.analysis().config, java.mapper_analysis().config);
        let s = rt.session("S").unwrap();
        let other = rt.session("B").unwrap();
        let query =
            |session: Arc<hyper_lsp_core::shared::Session>, id: &str, src: &str, version: i64| {
                let p = java.provider_with_files(session, files.clone());
                let h = p.attach("W", serde_json::Value::Null, 1_000_000).unwrap();
                let mut q = request(
                    &h,
                    "definition",
                    0,
                    files.read(src).unwrap().find("run").unwrap() as u32,
                );
                q.session_id = id.into();
                q.document = Some(Document {
                    uri: src.into(),
                    version,
                });
                collect(&p, &h, &q, &Cancellation::default())
            };
        for (src, dst) in [(API, XML), (XML, API)] {
            let page = query(s.clone(), "S", src, 1);
            assert_eq!(page.items.len(), 1, "{page:?}");
            assert_eq!(page.items[0].uri, dst);
            assert_eq!(page.items[0].confidence, Confidence::Exact);
        }
        assert_eq!(java.mapper_extractions(), usize::from(cold));
        let stats = rt.cache_stats().unwrap();
        eprintln!(
            "MAPPER cold={cold} writes={} hits={}",
            stats.writes, stats.hits
        );
        if cold {
            assert_eq!(stats.writes, 2);
        } else {
            assert_eq!(stats.writes, 0);
            assert!(stats.hits >= 2);
        }
        rt.apply(&[Change::Edit {
            session: "S".into(),
            document: Document {
                uri: XML.into(),
                version: 2,
            },
            text: X.replace("run", "ran").into(),
        }])
        .unwrap();
        for (src, dst, version) in [(API, XML, 1), (XML, API, 2)] {
            let page = query(s.clone(), "S", src, version);
            assert_eq!(page.status, Status::Ok, "{page:?}");
            assert!(page.items.iter().all(|i| i.uri != dst), "{page:?}");
        }
        assert_eq!(query(other, "B", API, 1).items[0].uri, XML);
        rt.apply(&[Change::Close {
            session: "S".into(),
            uri: XML.into(),
        }])
        .unwrap();
        assert_eq!(query(s.clone(), "S", API, 1).items[0].uri, XML);
        assert_eq!(rt.cache_stats().unwrap().writes, stats.writes);
        if !cold {
            let h = s.handle_with_files(files.clone());
            rt.try_revoke().unwrap();
            assert!(
                h.read_with_facts("S", java.mapper_analysis(), XML, &Cancellation::default())
                    .is_err()
            );
        }
    }
}

// The host invalidates its old binding permanently before recalibrating.
// No native watcher is simulated here: this exercises the H1 handoff after loss.
#[test]
fn lost_manifest_rejects_late_tail_and_false_empty_without_source_access() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
    struct Binding {
        current: AtomicBool,
        calls: AtomicUsize,
        noise: usize,
    }
    impl WorkspaceFiles for Binding {
        fn current(&self) -> bool {
            self.current.load(SeqCst)
        }
        fn visit(&self, c: &Cancellation, f: &mut dyn FnMut(&str) -> Result<()>) -> Result<()> {
            self.calls.fetch_add(1, SeqCst);
            f(API)?;
            for i in 0..self.noise {
                if c.cancelled() {
                    return Err(Error::Cancelled);
                }
                f(&format!("file:///fixture/F{i:05}.java"))?;
            }
            f("file:///fixture/Y.java")?;
            f(IMPL)
        }
        fn read(&self, uri: &str) -> Result<Arc<str>> {
            self.calls.fetch_add(1, SeqCst);
            if uri == "file:///fixture/Y.java" {
                Ok("class Y implements Api {public void run(Long id){} }".into())
            } else {
                Files.read(uri)
            }
        }
    }
    for noise in [100, 10_000] {
        let rt = Runtime::new("W", "file:///fixture/", Arc::new(Budget::new(32_000_000))).unwrap();
        let java = JavaFacts::install(&rt, 1_000_000).unwrap();
        let s = rt.session("S").unwrap();
        let bind = || {
            let files = Arc::new(Binding {
                current: true.into(),
                calls: 0.into(),
                noise,
            });
            let p = java.provider_with_files(s.clone(), files.clone());
            let h = p.attach("W", serde_json::Value::Null, 1_000_000).unwrap();
            (files, p, h)
        };
        let (old, p, h) = bind();
        let c = Cancellation::default();
        let mut q = request(&h, "implementation", 0, 20);
        let first = collect(&p, &h, &q, &c);
        assert_eq!(first.items.len(), 1);
        assert_eq!(first.items[0].uri, "file:///fixture/Y.java");
        q.cursor = Some(first.next_cursor.unwrap());
        let late = collect(&p, &h, &q, &c);
        assert_eq!(late.items.len(), 1);
        assert_eq!(late.items[0].uri, IMPL);
        assert!(late.complete && late.next_cursor.is_none());
        let pending = Delivery::begin(&h, &q, &c);
        let empty = Delivery::begin(&h, &q, &c);
        old.calls.store(0, SeqCst);
        old.current.store(false, SeqCst);
        let (new, other, next) = bind();
        assert_eq!(new.calls.load(SeqCst), 0);
        let reject = |page: Page| {
            assert_eq!(page.status, Status::Stale, "{page:?}");
            assert!(!page.complete && page.items.is_empty() && page.next_cursor.is_none());
        };
        reject(pending.finish(late));
        reject(empty.finish(q.page(Status::Ok, vec![])));
        reject(collect(&p, &h, &q, &c));
        assert_eq!(old.calls.load(SeqCst), 0);
        reject(collect(&other, &next, &q, &c));
        let fresh = request(&next, "implementation", 0, 20);
        let live = collect(&other, &next, &fresh, &c);
        assert_eq!(live.items[0].uri, "file:///fixture/Y.java");
        let cancelled = Cancellation::default();
        cancelled.cancel();
        assert_eq!(
            collect(&other, &next, &fresh, &cancelled).status,
            Status::Cancelled
        );
        rt.try_revoke().unwrap();
        new.calls.store(0, SeqCst);
        reject(collect(&other, &next, &fresh, &c));
        assert_eq!(new.calls.load(SeqCst), 0);
    }
}
#[test]
fn widening_tail_keeps_authorization_without_encoding_unused_sections() {
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
    struct Graph(AtomicBool);
    impl WorkspaceFiles for Graph {
        fn visit(&self, c: &Cancellation, f: &mut dyn FnMut(&str) -> Result<()>) -> Result<()> {
            Files.visit(c, f)
        }
        fn read(&self, uri: &str) -> Result<Arc<str>> {
            match uri {
                API=> Ok("class Use { Contract api; void call(Impl arg){api.refresh(arg);} }".into()),
                IMPL if self.0.load(Relaxed)=>Err(Error::Denied),
                IMPL=>Ok("class Impl extends Parent {} class Parent {} interface Contract { void refresh(Parent p); void refresh(String p); }".into()),
                _=>Ok("class Noise { int id; }".into())
            }
        }
    }
    let rt = Runtime::new("W", "file:///fixture/", Arc::new(Budget::new(16_000_000))).unwrap();
    let java = JavaFacts::install(&rt, 65536).unwrap();
    let files = Arc::new(Graph(AtomicBool::new(false)));
    let p = java.provider_with_files(rt.session("S").unwrap(), files.clone());
    let h = p.attach("W", serde_json::Value::Null, 65536).unwrap();
    let q = request(
        &h,
        "definition",
        0,
        files.read(API).unwrap().find("refresh").unwrap() as u32,
    );
    let c = Cancellation::default();
    let result = collect(&p, &h, &q, &c);
    assert!(
        result.complete && result.next_cursor.is_none(),
        "{result:?}"
    );
    assert_eq!(result.items[0].uri, IMPL);
    assert_eq!(result.items[0].confidence, Confidence::Exact);
    assert_eq!(
        result.items[0].range.start.character as usize,
        files.read(IMPL).unwrap().find("refresh(Parent").unwrap()
    );
    assert_eq!(java.parses(), 516);
    assert!(
        java.full_extractions() < java.parses(),
        "all {} units encoded",
        java.parses()
    );
    files.0.store(true, Relaxed);
    let denied = collect(&p, &h, &q, &c);
    assert_eq!(denied.status, Status::Error, "{denied:?}");
    assert!(!denied.complete && denied.items.is_empty());
    c.cancel();
    assert_eq!(collect(&p, &h, &q, &c).status, Status::Cancelled);
}
