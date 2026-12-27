use hyper_java_lsp::{JavaFacts, JavaProvider};
use hyper_lsp_core::{hosted::*, shared::Runtime, *};
use std::sync::Arc;
const URI: &str = "file:///fixture/Brand.java";
const SRC: &str = "class Brand { void save(Long id){} }";
fn saved(uri: &str, text: &str) -> Change {
    Change::Saved {
        uri: uri.into(),
        text: text.into(),
    }
}
fn setup() -> (Runtime, JavaFacts) {
    let rt = Runtime::new("W", "file:///fixture/", Arc::new(Budget::new(32_000_000))).unwrap();
    let java = JavaFacts::install(&rt, 4_000_000).unwrap();
    rt.apply(&[saved(URI, SRC)]).unwrap();
    (rt, java)
}
fn open(rt: &Runtime, java: &JavaFacts, id: &str) -> (JavaProvider, Handle) {
    let p = java.provider(rt.session(id).unwrap());
    let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
    (p, h)
}
fn symbols(p: &JavaProvider, h: &Handle, s: &str, version: i64) -> Page {
    let r=serde_json::from_value(serde_json::json!({"contract":"H1","requestId":"symbols","workspaceId":"W","sessionId":s,"revision":h.revision(),"operation":"documentSymbol","document":{"uri":URI,"version":version}})).unwrap();
    collect(p, h, &r, &Cancellation::default())
}
fn structure(p: &JavaProvider, h: &Handle, s: &str, version: i64) -> StructurePage {
    let epoch = || h.revision();
    let v = Hosted::new(h, s, &epoch, Some(p));
    let q = v.query(
        "decl",
        Document {
            uri: URI.into(),
            version,
        },
        None,
        50,
    );
    v.structure(&q, &Cancellation::default())
}
#[test]
fn shared_declarations() {
    let (rt, java) = setup();
    let (p, h) = open(&rt, &java, "S1");
    let (b, k) = open(&rt, &java, "S2");
    rt.apply(&[saved("file:///fixture/Other.java", "class Other{}")])
        .unwrap();
    let page = symbols(&p, &h, "S1", 1);
    assert_eq!(page.status, Status::Ok);
    let method = page.items.iter().find(|i| i.name == "save").unwrap();
    let view = structure(&b, &k, "S2", 1);
    assert_eq!(view.status, Status::Ok);
    assert_eq!(view.items[1].selection, method.range);
    assert_eq!(view.items[1].signature.as_deref(), Some("save(Long)"));
    assert_eq!(java.parses(), 1);
}
fn edit(id: &str, uri: &str, text: &str) -> Change {
    Change::Edit {
        session: id.into(),
        document: Document {
            uri: uri.into(),
            version: 2,
        },
        text: text.into(),
    }
}
#[test]
fn independent_drafts() {
    let (rt, j) = setup();
    let (a, h) = open(&rt, &j, "A");
    let (b, k) = open(&rt, &j, "B");
    let (c, l) = open(&rt, &j, "C");
    rt.apply(&[
        edit("A", URI, "class Alpha{}"),
        edit("B", URI, "class Beta{}"),
    ])
    .unwrap();
    assert_eq!(symbols(&a, &h, "A", 2).items[0].name, "Alpha");
    assert_eq!(structure(&b, &k, "B", 2).items[0].name, "Beta");
    assert_eq!(structure(&c, &l, "C", 1).items[0].name, "Brand");
    assert_eq!(j.parses(), 3);
    let epoch = || h.revision();
    let view = Hosted::new(&h, "A", &epoch, Some(&a));
    let old = view.query(
        "old",
        Document {
            uri: URI.into(),
            version: 2,
        },
        None,
        10,
    );
    rt.apply(&[Change::Close {
        session: "A".into(),
        uri: URI.into(),
    }])
    .unwrap();
    assert_eq!(
        view.structure(&old, &Cancellation::default()).status,
        Status::Stale
    );
    assert_eq!(symbols(&a, &h, "A", 1).items[0].name, "Brand");
    assert_eq!(symbols(&b, &k, "B", 2).items[0].name, "Beta");
    assert_eq!(j.parses(), 3);
}
fn workspace(p: &JavaProvider, h: &Handle, id: &str) -> Page {
    let r=serde_json::from_value(serde_json::json!({"contract":"H1","requestId":"ws","workspaceId":"W","sessionId":id,"revision":h.revision(),"operation":"workspaceSymbol","query":"OnlyDraft"})).unwrap();
    collect(p, h, &r, &Cancellation::default())
}
#[test]
fn session_inventory_is_scoped() {
    let (rt, j) = setup();
    let (a, h) = open(&rt, &j, "A");
    let (b, k) = open(&rt, &j, "B");
    let (c, l) = open(&rt, &j, "C");
    let uri = "file:///fixture/New.java";
    let names = |p: &JavaProvider, h: &Handle, id: &str| {
        let page = workspace(p, h, id);
        assert_eq!(page.status, Status::Ok);
        page.items.into_iter().map(|x| x.name).collect::<Vec<_>>()
    };
    rt.apply(&[edit("A", uri, "class OnlyDraftA{}")]).unwrap();
    assert_eq!(names(&a, &h, "A"), ["OnlyDraftA"]);
    assert!(names(&b, &k, "B").is_empty() && names(&c, &l, "C").is_empty());
    rt.apply(&[edit("B", uri, "class OnlyDraftB{}")]).unwrap();
    assert_eq!(names(&b, &k, "B"), ["OnlyDraftB"]);
    assert_eq!(names(&a, &h, "A"), ["OnlyDraftA"]);
    assert_eq!(j.parses(), 3);
    assert!(
        rt.apply(&[edit(
            "A",
            "file:///outside/Denied.java",
            "class OnlyDraftX{}"
        )])
        .is_err()
    );
    assert!(h.read("B", uri).is_err());
    rt.apply(&[saved(uri, "class OnlyDraftSaved{}")]).unwrap();
    assert_eq!(names(&a, &h, "A"), ["OnlyDraftA"]);
    assert_eq!(names(&c, &l, "C"), ["OnlyDraftSaved"]);
    rt.apply(&[Change::Close {
        session: "A".into(),
        uri: uri.into(),
    }])
    .unwrap();
    assert_eq!(names(&a, &h, "A"), ["OnlyDraftSaved"]);
    assert_eq!(names(&b, &k, "B"), ["OnlyDraftB"]);
    assert_eq!(j.parses(), 4);
    rt.apply(&[Change::Deleted { uri: uri.into() }]).unwrap();
    assert!(names(&a, &h, "A").is_empty() && names(&c, &l, "C").is_empty());
    assert_eq!(names(&b, &k, "B"), ["OnlyDraftB"]);
    rt.apply(&[Change::Close {
        session: "B".into(),
        uri: uri.into(),
    }])
    .unwrap();
    assert!(names(&b, &k, "B").is_empty());
}
#[test]
fn targeted_invalidation() {
    let (rt, j) = setup();
    let other = "file:///fixture/Other.java";
    let spec = hyper_lsp_core::shared::Analysis {
        provider: "other".into(),
        version: 1,
        config: "static".into(),
    };
    rt.install(spec.clone(), 1024, |_, _, _| Ok(vec![1]))
        .unwrap();
    let s = rt.session("S").unwrap();
    rt.apply(&[saved(other, "class Other{}")]).unwrap();
    let q = s.view(&spec, URI).unwrap();
    let c = Cancellation::default();
    let pinned = s.facts(&q, &c).unwrap();
    let p = j.provider(s.clone());
    let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
    for (change, target) in [
        (None, 2),
        (Some(saved(URI, SRC)), 2),
        (Some(saved(other, "class Updated{}")), 3),
    ] {
        if let Some(change) = change {
            rt.apply(&[change]).unwrap();
        }
        assert_eq!(workspace(&p, &h, "S").status, Status::Ok);
        assert_eq!(j.parses(), target);
    }
    let epoch = || h.revision();
    let v = Hosted::new(&h, "S", &epoch, Some(&p));
    let old = v.query(
        "late",
        Document {
            uri: URI.into(),
            version: 1,
        },
        None,
        20,
    );
    rt.invalidate(j.analysis(), &[URI]).unwrap();
    assert_eq!(v.structure(&old, &c).status, Status::Stale);
    assert_eq!(workspace(&p, &h, "S").status, Status::Ok);
    assert_eq!(j.parses(), 4);
    assert!(Arc::ptr_eq(&s.facts(&q, &c).unwrap(), &pinned));
    rt.revoke();
    assert!(symbols(&p, &h, "S", 1).items.is_empty());
}
#[test]
fn shared_h1_and_routes() {
    let (rt, j) = setup();
    let fixture: serde_json::Value =
        serde_json::from_str(include_str!("../docs/fixtures.json")).unwrap();
    for (name, source) in fixture["documents"].as_object().unwrap() {
        if name.ends_with(".java") {
            rt.apply(&[saved(
                &format!("file:///fixture/{name}"),
                source.as_str().unwrap(),
            )])
            .unwrap();
        }
    }
    let p = j.provider(rt.session("S1").unwrap());
    let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
    let mut r: Request = serde_json::from_value(fixture["request"].clone()).unwrap();
    r.workspace_id = "W".into();
    r.revision = h.revision();
    let c = Cancellation::default();
    let page = collect(&p, &h, &r, &c);
    assert_eq!(page.direct(&r).unwrap().range.start.character, 21);
    let n = j.parses();
    let r=serde_json::from_value(serde_json::json!({"contract":"H1","operation":"routes","query":"/users","workspaceId":"W","sessionId":"S1","revision":h.revision(),"requestId":"r"})).unwrap();
    assert_eq!(p.routes(&h, &r, &c).unwrap().len(), 1);
    assert_eq!(j.parses(), n);
}
#[test]
fn concurrent_and_budget() {
    let (rt, j) = setup();
    let (a, h) = open(&rt, &j, "A");
    let (b, k) = open(&rt, &j, "B");
    std::thread::scope(|scope| {
        let x = scope.spawn(|| symbols(&a, &h, "A", 1));
        let y = scope.spawn(|| structure(&b, &k, "B", 1));
        assert_eq!(x.join().unwrap().status, Status::Ok);
        assert_eq!(y.join().unwrap().status, Status::Ok);
    });
    assert_eq!(j.parses(), 1);
    let j = JavaFacts::install(&rt, 1024).unwrap();
    let (p, h) = open(&rt, &j, "C");
    let c = Cancellation::default();
    c.cancel();
    let epoch = || h.revision();
    let v = Hosted::new(&h, "C", &epoch, Some(&p));
    let q = v.query(
        "cancel",
        Document {
            uri: URI.into(),
            version: 1,
        },
        None,
        1,
    );
    assert_eq!(v.structure(&q, &c).status, Status::Cancelled);
    assert_eq!(symbols(&p, &h, "C", 1).status, Status::BudgetExceeded);
    assert_eq!(j.parses(), 0);
}
#[test]
fn paging_after_save() {
    let (rt, j) = setup();
    let (p, h) = open(&rt, &j, "A");
    let epoch = || h.revision();
    let v = Hosted::new(&h, "A", &epoch, Some(&p));
    let q = v.query(
        "first",
        Document {
            uri: URI.into(),
            version: 1,
        },
        None,
        1,
    );
    let c = Cancellation::default();
    let old = v.structure(&q, &c).next_query("second").unwrap();
    assert_eq!(v.structure(&old, &c).items[0].name, "save");
    rt.apply(&[saved(URI, "class Brand {void changed(){} }")])
        .unwrap();
    assert_eq!(v.structure(&old, &c).status, Status::Stale);
    let snap = h.read("A", URI).unwrap();
    assert_eq!(
        structure(&p, &h, "A", snap.version).items[1].name,
        "changed"
    );
    assert_eq!(j.parses(), 2);
}
#[test]
fn unresolved_overloads_and_deleted_dependency() {
    let (rt, j) = setup();
    let mut r: Request =
        serde_json::from_value(
            serde_json::from_str::<serde_json::Value>(include_str!("../docs/fixtures.json"))
                .unwrap()["request"]
                .clone(),
        )
        .unwrap();
    let api = "file:///fixture/Api.java";
    rt.apply(&[
        saved(api, "interface Api {void run(Long n);void run(String s);}"),
        saved(
            &r.document.as_ref().unwrap().uri,
            "class Caller { Api api; void go(){ api.run(unknown); } }",
        ),
    ])
    .unwrap();
    let p = j.provider(rt.session("S1").unwrap());
    let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
    r.workspace_id = "W".into();
    r.revision = h.revision();
    let c = Cancellation::default();
    let page = collect(&p, &h, &r, &c);
    assert!(page.direct(&r).is_none());
    assert_eq!(page.status, Status::Partial);
    assert_eq!(
        page.items
            .iter()
            .map(|i| i.range.start.character)
            .collect::<Vec<_>>(),
        [20, 37]
    );
    assert!(
        page.items
            .iter()
            .all(|i| i.confidence == Confidence::Inferred)
    );
    let n = j.parses();
    rt.apply(&[Change::Deleted { uri: api.into() }]).unwrap();
    r.revision = h.revision();
    r.request_id = "new".into();
    let page = collect(&p, &h, &r, &c);
    assert!(page.direct(&r).is_none() && page.items.is_empty());
    assert_eq!(page.status, Status::Partial);
    assert_eq!(j.parses(), n);
}

#[test]
fn spring_expressions_are_candidates_on_either_side_of_the_join() {
    use serde_json::json;
    let text = r#"@RequestMapping(path={"/api","/api/#{tenant.prefix}"})
class Brand {
    @GetMapping(path={"/{id}", "/#{settings.action}", "/${action}"})
    void get() {}
}"#;
    let (rt, java) = setup();
    rt.apply(&[saved(URI, text)]).unwrap();
    let (p, h) = open(&rt, &java, "S");
    let mut query = json!({"contract":"H1","operation":"routes","query":"/api","workspaceId":"W","sessionId":"S","revision":h.revision(),"requestId":"r"});
    let req = serde_json::from_value(query.clone()).unwrap();
    let routes = p.routes(&h, &req, &Cancellation::default()).unwrap();
    assert_eq!(java.parses(), 1);
    let expected = [
        ("/api/{id}", Confidence::Exact),
        ("/api/#{tenant.prefix}/{id}", Confidence::Inferred),
        ("/api/#{settings.action}", Confidence::Inferred),
        (
            "/api/#{tenant.prefix}/#{settings.action}",
            Confidence::Inferred,
        ),
        ("/api/${action}", Confidence::Inferred),
        ("/api/#{tenant.prefix}/${action}", Confidence::Inferred),
    ];
    assert_eq!(routes.len(), expected.len());
    let legacy =
        hyper_java_lsp::create_provider("W", 1, "file:///fixture/", &json!({"Brand.java":text}))
            .unwrap();
    query["revision"] = json!(1);
    query["limit"] = json!(2);
    for pair in expected.chunks(2) {
        let page = legacy.query(&query);
        let items = page["items"].as_array().unwrap();
        assert_eq!(items.len(), pair.len());
        for (item, (path, confidence)) in items.iter().zip(pair) {
            assert_eq!(item["path"], *path);
            assert_eq!(item["confidence"], json!(confidence), "{path}");
        }
        query["cursor"] = page["nextCursor"].clone();
    }
    assert!(query["cursor"].is_null());
    for (route, (path, confidence)) in routes.iter().zip(expected) {
        assert_eq!(route.method, "GET");
        assert_eq!(route.path, path);
        assert_eq!(route.confidence, confidence, "{path}");
    }
}

#[test]
fn direct_structure_rejects_foreign_session_before_decoding_draft() {
    let (rt, java) = setup();
    let doc = Document {
        uri: URI.into(),
        version: 2,
    };
    rt.apply(&[Change::Edit {
        session: "A".into(),
        document: doc.clone(),
        text: "class PrivateDraft {}".into(),
    }])
    .unwrap();
    let (p, h) = open(&rt, &java, "A");
    let epoch = || h.revision();
    let other = Hosted::new(&h, "B", &epoch, Some(&p));
    let q = other.query("foreign", doc, None, 20);
    assert!(HostedProvider::structure(&p, &h, &q, &Cancellation::default()).is_err());
    assert_eq!(java.parses(), 0);
}
