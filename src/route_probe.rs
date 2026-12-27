//! Local single-target timings. Run through scripts/route-probe.py.
use crate::{JavaFacts, JavaProvider};
use hyper_lsp_core::{shared::Runtime, *};
use serde_json::{Value, json};
use std::{cell::RefCell, collections::BTreeMap, path::Path, sync::Arc, time::Instant};

thread_local! {static STAGES:RefCell<BTreeMap<&'static str,u64>>=RefCell::default();}
pub(crate) struct Timer(&'static str, Instant);
thread_local! {pub(crate) static VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };}
pub(crate) fn start(label: &'static str) -> Timer {
    Timer(label, Instant::now())
}
impl Drop for Timer {
    fn drop(&mut self) {
        STAGES.with(|m| {
            *m.borrow_mut().entry(self.0).or_default() += self.1.elapsed().as_nanos() as u64
        });
    }
}
fn walk(root: &Path, dir: &Path, files: &mut BTreeMap<String, Arc<str>>, single: bool) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let e = entry.unwrap();
        let ty = e.file_type().unwrap();
        let path = e.path();
        if ty.is_symlink() || !path.canonicalize().unwrap().starts_with(root) {
            continue;
        }
        if ty.is_dir() {
            walk(root, &path, files, single)
        } else if ty.is_file()
            && path.extension().is_some_and(|e| e == "java")
            && (!single || e.file_name() == "SysUserController.java")
        {
            let rel = path
                .strip_prefix(root)
                .unwrap()
                .to_str()
                .unwrap()
                .replace('\\', "/");
            files.insert(
                format!("file:///fixture/{rel}"),
                std::fs::read_to_string(path).unwrap().into(),
            );
        }
    }
}
#[test]
#[ignore = "explicit local Java input only"]
fn timing() {
    let root = std::path::PathBuf::from(std::env::var_os("ROUTE_ROOT").unwrap())
        .canonicalize()
        .unwrap();
    let mode = std::env::var("ROUTE_MODE").unwrap();
    let single = mode.ends_with("single");
    let shared = mode.starts_with("shared");
    let begin = Instant::now();
    let mut files = BTreeMap::new();
    walk(&root, &root, &mut files, single);
    let read = begin.elapsed().as_micros();
    let count = files.len();
    let (path, text) = files
        .iter()
        .find(|(u, _)| u.ends_with("/SysUserController.java"))
        .unwrap();
    let uri = path.clone();
    let edited = text.replace("@GetMapping(\"/list\")", "@GetMapping(\"/probe-list\")");
    assert_ne!(&edited, text.as_ref());
    let start = Instant::now();
    let b = Arc::new(Budget::new(100_000_000));
    let mut runtime = None;
    let mut facts = None;
    let p = if shared {
        let memory = || Runtime::new("W1", "file:///fixture/", b.clone()).unwrap();
        #[cfg(all(windows, feature = "persistent"))]
        let rt = std::env::var_os("ROUTE_DB").map_or_else(memory, |dir| {
            Runtime::open_cached(
                "W1",
                "file:///fixture/",
                b.clone(),
                Path::new(&dir),
                16_000_000,
            )
            .unwrap()
        });
        #[cfg(not(all(windows, feature = "persistent")))]
        let rt = memory();
        let j = JavaFacts::install(&rt, 4_000_000).unwrap();
        rt.apply(&[Change::Rescan { files }]).unwrap();
        let p = j.provider(rt.session("S1").unwrap());
        runtime = Some(rt);
        facts = Some(j);
        p
    } else {
        JavaProvider::new(
            "W1",
            Arc::new(MemoryHost::new("file:///fixture/", 100_000_000, 7, files)),
        )
    };
    let h = p.attach("W1", Value::Null, 32_000_000).unwrap();
    let attach = start.elapsed().as_micros();
    let c = Cancellation::default();
    let mut rows = vec![];
    for step in ["cold", "hot", "edit"] {
        let t = Instant::now();
        if step == "edit" {
            if std::env::var_os("ROUTE_SKIP_EDIT").is_some() {
                break;
            }
            let change = Change::Saved {
                uri: uri.clone(),
                text: edited.as_str().into(),
            };
            if let Some(rt) = &runtime {
                rt.apply(&[change]).unwrap()
            } else {
                h.apply(&[change]).unwrap();
            }
        }
        let req:Request=serde_json::from_value(json!({"contract":"H1","operation":"routes","query":"/","workspaceId":"W1","sessionId":"S1","revision":h.revision(),"requestId":step,"limit":200})).unwrap();
        let routes = p.routes(&h, &req, &c).unwrap();
        let us = t.elapsed().as_micros();
        let stages = STAGES.with(|m| m.take());
        let mut items = serde_json::to_value(&routes).unwrap();
        for r in items.as_array_mut().unwrap() {
            r.as_object_mut().unwrap().remove("revision");
        }
        let expected = if step == "edit" {
            "/system/user/probe-list"
        } else {
            "/system/user/list"
        };
        assert!(
            routes
                .iter()
                .any(|r| r.uri == uri && r.method == "GET" && r.path == expected)
        );
        if let Some(out) = std::env::var_os("ROUTE_COMPARE") {
            let path = std::path::PathBuf::from(out).join(format!("{single}-{step}.json"));
            if std::env::var_os("ROUTE_RECORD").is_some() {
                std::fs::write(path, serde_json::to_vec(&items).unwrap()).unwrap()
            } else {
                let reference: Value =
                    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
                assert!(reference == items, "route output changed")
            }
        }
        rows.push(json!({"step":step,"us":us,"stagesNs":stages,"count":routes.len(),"parses":facts.as_ref().map(JavaFacts::parses)}));
    }
    p.release(&h, None, "done");
    drop(h);
    drop(p);
    #[cfg(all(windows, feature = "persistent"))]
    if let Some(s) = runtime.as_ref().and_then(|r| r.cache_stats().ok()) {
        println!(
            "hits={} writes={} db={}",
            s.hits, s.writes, s.database_bytes
        );
    }
    drop(runtime);
    assert_eq!(b.in_use(), 0);
    println!(
        "METRIC {}",
        json!({"mode":mode,"files":count,"readUs":read,"attachUs":attach,"budgetPeak":if shared{b.peak()}else{32_000_000},"rows":rows})
    );
}
#[test]
fn selective_routes() {
    let rt = Runtime::new("W1", "file:///fixture/", Arc::new(Budget::new(32_000_000))).unwrap();
    let j = JavaFacts::install(&rt, 4_000_000).unwrap();
    let many = (0..205)
        .map(|i| format!("@GetMapping(\"/p{i}\") void f{i}(){{}}"))
        .collect::<String>();
    let source = format!(
        "@RequestMapping(\"/base\") class Plain {{ {many} @RequestMapping(\"/any\") void any(){{}} @GetMapping(PATH) void dynamic(){{}} @GetMapping(\"/p0\") void duplicate(){{}} }}"
    );
    let input = [
        ("Plain.java", source.as_str()),
        ("Other.java", "class Other{}"),
        (
            "Q.java",
            "class Q { @org.springframework.web.bind.annotation.GetMapping(\"/q\") void q(){} }",
        ),
        (
            "Custom.java",
            "@interface Custom{} class X { @Custom void x(){} }",
        ),
    ];
    let mut base = BTreeMap::new();
    for (name, text) in input {
        let uri = format!("file:///fixture/{name}");
        base.insert(uri.clone(), Arc::from(text));
        rt.apply(&[Change::Saved {
            uri,
            text: text.into(),
        }])
        .unwrap();
    }
    let r:Request=serde_json::from_value(json!({"contract":"H1","operation":"routes","query":"/","workspaceId":"W1","sessionId":"S1","revision":7,"requestId":"r","limit":200})).unwrap();
    let reference = crate::from_sources(
        "W1",
        7,
        "file:///fixture/",
        input
            .into_iter()
            .map(|(name, s)| Ok((name.into(), s.into()))),
    )
    .unwrap();
    let mut req = serde_json::to_value(&r).unwrap();
    let mut expected = Vec::new();
    loop {
        let page = reference.query(&req);
        expected.extend(page["items"].as_array().unwrap().iter().cloned());
        if page["nextCursor"].is_null() {
            break;
        }
        req["cursor"] = page["nextCursor"].clone();
    }
    assert!(expected.len() > 200);
    assert_eq!(
        expected.iter().filter(|e| e["path"] == "/base/p0").count(),
        2
    );
    assert!(
        expected
            .iter()
            .any(|e| e["method"] == "ANY" && e["confidence"] == "inferred")
    );
    assert!(
        expected
            .iter()
            .any(|e| e["path"] == "/base/PATH" && e["confidence"] == "inferred")
    );
    for p in [
        JavaProvider::new(
            "W1",
            Arc::new(MemoryHost::new("file:///fixture/", 32_000_000, 7, base)),
        ),
        j.provider(rt.session("S1").unwrap()),
    ] {
        let h = p.attach("W1", Value::Null, 10_000_000).unwrap();
        let mut r = r.clone();
        r.revision = h.revision();
        let c = Cancellation::default();
        VISITS.set(0);
        let got = p.routes(&h, &r, &c).unwrap();
        assert_eq!(
            VISITS.get(),
            expected.len(),
            "each route should be visited once"
        );
        for e in &mut expected {
            e["revision"] = json!(r.revision);
        }
        assert_eq!(
            serde_json::to_value(got).unwrap(),
            Value::Array(expected.clone())
        );
        let mut filtered = r.clone();
        filtered.query = Some("/base/p0".into());
        assert_eq!(p.routes(&h, &filtered, &c).unwrap().len(), 2);
        // Upgrading a legacy projection to a full Unit must not hide other files.
        // Shared declarations in a mapped file must reuse the original syntax parse.
        let mut doc = r.clone();
        doc.operation = Operation::DocumentSymbol;
        doc.query = None;
        doc.document = Some(Document {
            uri: "file:///fixture/Plain.java".into(),
            version: 1,
        });
        let seen = j.parses();
        let symbols = collect(&p, &h, &doc, &c);
        assert!(symbols.items.iter().any(|item| item.name == "Plain"));
        assert_eq!(seen, j.parses());
        assert_eq!(
            serde_json::to_value(p.routes(&h, &r, &c).unwrap()).unwrap(),
            Value::Array(expected.clone())
        );
        let mut stale = r.clone();
        stale.revision += 1;
        assert!(matches!(p.routes(&h, &stale, &c), Err(Error::Stale)));
        c.cancel();
        assert!(matches!(p.routes(&h, &r, &c), Err(Error::Cancelled)));
    }
    assert_eq!(j.parses(), 2);
}

#[test]
fn xml_without_a_mapper_element_never_enters_tree_construction() {
    let search = |xml: &str| {
        STAGES.with(|stages| stages.borrow_mut().clear());
        let provider =
            crate::create_provider("W", 1, "file:///fixture/", &json!({"config.xml":xml})).unwrap();
        let page = provider.query(&json!({"contract":"H1","requestId":"xml","workspaceId":"W","sessionId":"S","revision":1,"operation":"workspaceSymbol","query":"find"}));
        assert_eq!(page["status"], "ok");
        (
            page,
            STAGES.with(|stages| stages.borrow().contains_key("mapper")),
        )
    };
    let (mapped, parsed) = search(
        r#"<?xml version="1.0"?>
<!DOCTYPE mapper SYSTEM "mybatis-3-mapper.dtd">
<mapper
 namespace="p.Dao"><select id="find">select 1</select></mapper>"#,
    );
    assert!(parsed);
    assert_eq!(mapped["items"][0]["name"], "find");
    // A qualified local name must also reach the existing namespace checks.
    assert!(search(r#"<m:mapper xmlns:m="urn:example" namespace="p.Dao"/>"#).1);
    let (other, parsed) =
        search("<configuration><property><name>mapper.enabled</name></property></configuration>");
    assert_eq!(other["items"], json!([]));
    assert!(!parsed, "built a tree without a possible mapper root");
}

thread_local! {pub(crate) static SCOPE_CHECKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };}
#[test]
fn implementation_visits_each_reverse_maven_scope_once() {
    let mut docs = json!({
        "lib/pom.xml":"<project><groupId>g</groupId><artifactId>lib</artifactId></project>",
        "lib/src/main/java/Api.java":"interface Api {void run();}",
        "app/pom.xml":"<project><groupId>g</groupId><artifactId>app</artifactId><dependencies><dependency><groupId>g</groupId><artifactId>lib</artifactId></dependency></dependencies></project>",
        "other/pom.xml":"<project><groupId>g</groupId><artifactId>other</artifactId><dependencies><dependency><groupId>g</groupId><artifactId>lib</artifactId><scope>test</scope></dependency></dependencies></project>",
        "other/src/main/java/Hidden.java":"class Hidden implements Api {public void run(){}}",
        "other/src/test/java/T.java":"class T implements Api {public void run(){}}"
    });
    for i in 0..64 {
        docs[format!("app/src/main/java/Worker{i}.java")] = json!(format!(
            "class Worker{i} implements Api {{public void run(){{}}}}"
        ));
    }
    let p = crate::create_provider("W", 1, "file:///fixture/", &docs).unwrap();
    let q = json!({"contract":"H1","requestId":"r","workspaceId":"W","sessionId":"S","revision":1,"operation":"implementation","document":{"uri":"file:///fixture/lib/src/main/java/Api.java","version":1},"limit":200,"position":{"line":0,"character":20}});
    SCOPE_CHECKS.set(0);
    let page = p.query(&q);
    assert_eq!(page["status"], "ok");
    let items = page["items"].as_array().unwrap();
    assert_eq!(items.len(), 64);
    assert!(
        items
            .iter()
            .all(|i| i["uri"].as_str().unwrap().contains("/app/"))
    );
    assert_eq!(SCOPE_CHECKS.get(), 4);
}

#[test]
fn duplicate_coordinates_do_not_share_local_test_sources() {
    let pom = "<project><groupId>g</groupId><artifactId>same</artifactId></project>";
    let docs = json!({
        "first/pom.xml":pom,
        "second/pom.xml":pom,
        "first/src/test/java/Foreign.java":"class Foreign implements Api {public void run(){}}",
        "second/src/test/java/Api.java":"interface Api {void run();}",
        "second/src/test/java/Local.java":"class Local implements Api {public void run(){}}"
    });
    let p = crate::create_provider("W", 1, "file:///fixture/", &docs).unwrap();
    let page=p.query(&json!({"contract":"H1","requestId":"r","workspaceId":"W","sessionId":"S","revision":1,"operation":"implementation","document":{"uri":"file:///fixture/second/src/test/java/Api.java","version":1},"position":{"line":0,"character":20}}));
    assert_eq!(page["items"].as_array().unwrap().len(), 1, "{page}");
    assert_eq!(
        page["items"][0]["uri"],
        "file:///fixture/second/src/test/java/Local.java"
    );
}

thread_local! {pub(crate) static IDENTIFIER_DISPATCH: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };}
#[test]
fn repeated_identifier_leaves_need_no_separate_dispatch() {
    let calls = "t.work();".repeat(512);
    let docs = json!({"C.java":format!("class C {{ T t; void run() {{ {calls} }} }}"), "T.java":"class T { void work() {} }"});
    IDENTIFIER_DISPATCH.set(0);
    let p = crate::create_provider("W", 1, "file:///fixture/", &docs).unwrap();
    let page=p.query(&json!({"contract":"H1","requestId":"r","workspaceId":"W","sessionId":"S","revision":1,"operation":"definition","document":{"uri":"file:///fixture/C.java","version":1},"position":{"line":0,"character":docs["C.java"].as_str().unwrap().rfind("work").unwrap()},"limit":1}));
    assert_eq!(page["status"], "ok", "{page}");
    assert_eq!(page["items"][0]["uri"], "file:///fixture/T.java");
    assert_eq!(IDENTIFIER_DISPATCH.get(), 0);
}
