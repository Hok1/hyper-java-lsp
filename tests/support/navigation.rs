use hyper_java_lsp::JavaFacts;
use hyper_lsp_core::{shared::WorkspaceFiles, *};
use std::collections::BTreeMap;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering::Relaxed},
};

const CALL: &str = "class Usage { void go(Api api) { api.run(); } }";
const USAGE: &str = "file:///fixture/Usage.java";
const ROOT: &str = "file:///fixture/";
const API: &str = "file:///fixture/Api.java";
const Z: &str = "file:///fixture/Z.java";
const Y: &str = "file:///fixture/Y.java";
const MID: &str = "file:///fixture/Mid.java";
const XL: &str = "file:///fixture/Mapper.xml";
const BODY: &str = "class Z extends Mid {public void run(){}}";
struct Event {
    docs: BTreeMap<String, Arc<str>>,
    epoch: AtomicUsize,
    calls: AtomicUsize,
    visits: AtomicUsize,
}
impl WorkspaceFiles for Event {
    fn confirmed_digest(&self, uri: &str) -> Result<Option<[u8; 32]>> {
        // Known SHA-256 of the fixture texts. A missing stamp is deliberately
        // unproven, so an unseen or changed document must remain a candidate.
        let hex = match self.docs.get(uri).ok_or(Error::Denied)?.as_ref() {
            r#"interface Api {void run();}"# => {
                "4ae39d8dc87f555ff506ff677f87bc734690d1dc51f37823e722c8761a0bc01c"
            }
            r#"abstract class Mid implements Api {}"# => {
                "4d3eaddb37ce152b59a2e58f1d2be7ed6bae122d41cef1e4cbb805f4dd81ef64"
            }
            r#"class Z extends Mid {public void run(){}}"# => {
                "03a45c59377e03233ac346f24d393272ace481578fb2dcb56da22d6d1160cc9b"
            }
            r#"class Z extends Mid {public void ran(){}}"# => {
                "ae5f261334cdb9384a3ffe180c56873e796ec29a386382f37fc9575712bd363f"
            }
            r#"class Added extends Mid {public void run(){}}"# => {
                "30601703488351817fbad7595fd488d1ece913e356ad44ac5330c5ca786c6cbd"
            }
            r#"class Y {}"# => "3f1724a4dbbdd5f242094d607047963746b2dbb8ea837d2ae67f0ab48d3eaf05",
            r#"// unrelated"# => "04e107a2a4deeefe2d5c6e257a8a13ca593f1abab904ca2e4ddcc5d8f3b304bb",
            r#"<mapper namespace="Api"><select id="run">select 1</select></mapper>"# => {
                "32ab70b5e803e5071feb6e907b64df4136b1d6331e2726e8d740425da2ffce61"
            }
            r#"package q; import static p.A.act; import static p.B.act; class Usage { void go(){act();} }"# => {
                "ed1e56bc5940c0780ccaa73340b50da3845720ee8d4d0aa2ef3bd1e60dd06516"
            }
            CALL => "2de4aa6d331df4bfbcd430608eb5f1ba25df14cb7d34511645eb87897018d199",
            r#"interface Api { void pick(int i); void pick(String s); }"# => {
                "04e16bd1cd95d3aadb6b041abb63a6ef532064ba48e25058b9a69ef1d00e9952"
            }
            r#"class Z extends Mid { public void pick(int i){} public void pick(String s){} }"# => {
                "01ddb36f51be428c15ffe7d5634b537ff68fb4122c1f223b8afc910eac72a26d"
            }
            r#"class Usage { void use(Api a){ a.pick(1); a.pick("s"); } }"# => {
                "73eb44b7121f788858a40f7cef78ee2ec15c5f9fdd79c52007302360d244e6d8"
            }
            _ => return Ok(None),
        };
        Ok(Some(std::array::from_fn(|i| {
            u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).unwrap()
        })))
    }
    fn trusted_epoch(&self) -> Option<u64> {
        let n = self.epoch.load(Relaxed);
        (n != 0).then_some(n as u64)
    }
    fn visit(&self, c: &Cancellation, f: &mut dyn FnMut(&str) -> Result<()>) -> Result<()> {
        self.visits.fetch_add(1, Relaxed);
        for u in self.docs.keys() {
            if c.cancelled() {
                return Err(Error::Cancelled);
            }
            f(u)?;
        }
        Ok(())
    }
    fn read(&self, u: &str) -> Result<Arc<str>> {
        self.calls.fetch_add(1, Relaxed);
        assert_ne!(
            self.docs.get(u).map(|s| s.as_ref()),
            Some("// unrelated"),
            "unexpected body read {u}"
        );
        self.docs.get(u).cloned().ok_or(Error::Denied)
    }
}
#[test]
fn calibrated_replacement() {
    let dir = super::Cache::new();
    let rt = dir.open("W").unwrap();
    let java = JavaFacts::install(&rt, 1_000_000).unwrap();
    let s = rt.session("S").unwrap();
    let b = rt.session("B").unwrap();
    let c = Cancellation::default();
    let mut docs: BTreeMap<String, Arc<str>> = BTreeMap::new();
    docs.insert(API.into(), "interface Api {void run();}".into());
    docs.insert(USAGE.into(), CALL.into());
    docs.insert(MID.into(), "abstract class Mid implements Api {}".into());
    docs.insert(Z.into(), BODY.into());
    docs.insert(
        XL.into(),
        r#"<mapper namespace="Api"><select id="run">select 1</select></mapper>"#.into(),
    );
    for i in 0..100 {
        docs.insert(format!("{ROOT}F{i:03}.java"), "// unrelated".into());
    }
    let inputs = docs.keys().map(String::as_str).collect::<Vec<_>>();
    for chunk in inputs.chunks(32) {
        rt.apply(
            &chunk
                .iter()
                .map(|&uri| Change::Saved {
                    uri: uri.into(),
                    text: Arc::from(docs[uri].as_ref()),
                })
                .collect::<Vec<_>>(),
        )
        .unwrap();
        let views = chunk
            .iter()
            .map(|&u| {
                s.view(
                    if u == XL {
                        java.mapper_analysis()
                    } else {
                        java.analysis()
                    },
                    u,
                )
                .unwrap()
            })
            .collect::<Vec<_>>();
        drop(s.facts_batch_parallel(&views, &c, 2).unwrap());
        drop(views);
        rt.release_saved(&s, s.revision(), chunk, &c).unwrap();
    }
    for (step, event) in [
        "start",
        "same_length",
        "restore",
        "rename",
        "add",
        "delete",
        "draft",
        "clean_peer",
        "close",
    ]
    .iter()
    .copied()
    .enumerate()
    {
        let replacement = BODY.replace("run", "ran");
        assert_eq!(replacement.len(), BODY.len());
        let expected = match event {
            "start" => vec![Z],
            "same_length" => {
                docs.insert(Z.into(), replacement.into());
                vec![]
            }
            "restore" => {
                docs.insert(Z.into(), BODY.into());
                vec![Z]
            }
            "rename" => {
                let v = docs.remove(Z).unwrap();
                docs.insert(Y.into(), v);
                vec![Y]
            }
            "add" => {
                docs.insert(Z.into(), BODY.replace("class Z", "class Added").into());
                vec![Y, Z]
            }
            "delete" => {
                docs.remove(Y);
                vec![Z]
            }
            "draft" => {
                rt.apply(&[Change::Edit {
                    session: "S".into(),
                    document: Document {
                        uri: Z.into(),
                        version: 2,
                    },
                    text: replacement.into(),
                }])
                .unwrap();
                vec![]
            }
            "close" => {
                rt.apply(&[Change::Close {
                    session: "S".into(),
                    uri: Z.into(),
                }])
                .unwrap();
                vec![Z]
            }
            _ => vec![Z],
        };
        let before_index = java.parses();
        if matches!(event, "same_length" | "restore" | "rename" | "add") {
            let uri = if event == "rename" { Y } else { Z };
            rt.apply(&[Change::Saved {
                uri: uri.to_owned(),
                text: Arc::from(docs[uri].as_ref()),
            }])
            .unwrap();
            drop(
                s.facts_batch(&[s.view(java.analysis(), uri).unwrap()], &c)
                    .unwrap(),
            );
            rt.release_saved(&s, s.revision(), &[uri], &c).unwrap();
            assert_eq!(java.parses() - before_index, 1);
        }
        let host = Arc::new(Event {
            docs: docs.clone(),
            epoch: (step + 1).into(),
            calls: 0.into(),
            visits: 0.into(),
        });
        let id = if event == "clean_peer" { "B" } else { "S" };
        let session = if id == "S" { s.clone() } else { b.clone() };
        let mut p = java.provider_with_files(session.clone(), host.clone());
        let h = p.attach("W", serde_json::Value::Null, 1_000_000).unwrap();
        assert!(p.prepare_navigation(id, &c).unwrap());
        println!(
            "EVENT delta={event} indexed={}",
            java.parses() - before_index
        );
        let calibration = host.calls.swap(0, Relaxed);
        assert_eq!(calibration, 0);
        host.visits.store(0, Relaxed);
        let mut q:Request=serde_json::from_value(serde_json::json!({"contract":"H1","workspaceId":"W","sessionId":id,"requestId":"test","revision":h.revision(),"operation":"implementation","document":{"uri":API,"version":1},"position":{"line":0,"character":20},"limit":1})).unwrap();
        if step == 0 {
            let mut refs = q.clone();
            refs.operation = Operation::References;
            refs.include_declaration = Some(false);
            let page = collect(&p, &h, &refs, &c);
            assert_eq!(page.status, Status::Ok, "{page:?}");
            assert!(page.complete && page.next_cursor.is_none());
            assert_eq!(
                page.items.len(),
                1,
                "missing owner key must not yield a complete empty page"
            );
            assert_eq!(page.items[0].uri, USAGE);
            assert_eq!(
                page.items[0].range.start.character,
                CALL.find("run").unwrap() as u32
            );
        }
        let mut items = Vec::new();
        let before = java.parses();
        loop {
            let page = collect(&p, &h, &q, &c);
            assert_eq!(page.status, Status::Ok, "{event} {page:?}");
            assert!(page.complete);
            for item in page.items {
                assert_eq!(item.confidence, Confidence::Exact);
                items.push(item.uri);
            }
            q.cursor = page.next_cursor;
            if q.cursor.is_none() {
                break;
            }
        }
        assert_eq!(items, expected, "{event}");
        q.operation = Operation::Definition;
        let mapped = collect(&p, &h, &q, &c);
        assert_eq!(mapped.items.len(), 1, "{event} {mapped:?}");
        assert_eq!(mapped.items[0].uri, XL);
        assert_eq!(mapped.items[0].confidence, Confidence::Exact);
        assert_eq!(host.visits.load(Relaxed), 0);
        println!(
            "EVENT {event} expected={expected:?} mapper=exact calibration_calls={calibration} query_calls={} parses={}",
            host.calls.load(Relaxed),
            java.parses() - before
        );
        let guard = Delivery::begin(&h, &q, &c);
        host.calls.store(0, Relaxed);
        host.epoch.store(0, Relaxed);
        assert_eq!(guard.finish(mapped).status, Status::Stale);
        host.epoch.store(step + 100, Relaxed);
        assert_eq!(collect(&p, &h, &q, &c).status, Status::Stale);
        assert_eq!(host.calls.load(Relaxed), 0);
    }
    rt.try_revoke().unwrap();
}
#[test]
fn inline_two_sessions() {
    let dir = super::Cache::new();
    let rt = dir.open("W").unwrap();
    let java = JavaFacts::install(&rt, 1_000_000).unwrap();
    let s = rt.session("S").unwrap();

    let c = Cancellation::default();
    let mut docs: BTreeMap<String, Arc<str>> = BTreeMap::new();
    docs.insert(API.into(), "interface Api {void run();}".into());
    docs.insert(MID.into(), "abstract class Mid implements Api {}".into());
    docs.insert(Z.into(), BODY.into());
    docs.insert(Y.into(), "class Y {}".into());
    docs.insert(
        XL.into(),
        r#"<mapper namespace="Api"><select id="run">select 1</select></mapper>"#.into(),
    );
    const A: &str = "file:///fixture/src/main/java/p/A.java";
    const B: &str = "file:///fixture/src/main/java/p/B.java";
    const ALIAS: &str = "file:///fixture/Alias.xml";
    for (path, source) in [
        (
            A,
            "package p; public class A { public static void act(){} }",
        ),
        (
            B,
            "package p; public class B { public static void act(){} }",
        ),
        (
            "file:///fixture/src/test/java/q/Usage.java",
            "package q; import static p.A.act; import static p.B.act; class Usage { void go(){act();} }",
        ),
        (
            ALIAS,
            r#"<mapper namespace="p.Mapper"><resultMap id="row" type="User"><result property="userName" column="user_name"/></resultMap><select id="load" resultMap="row"/></mapper>"#,
        ),
        (
            "file:///fixture/Mapper.java",
            "package p; import model.User; public interface Mapper { User load(Long id); }",
        ),
        (
            "file:///fixture/User.java",
            "package model; public class User { public String userName; }",
        ),
        (
            "file:///fixture/Fake.java",
            "package fake; public class User { public String userName; }",
        ),
    ] {
        docs.insert(path.into(), source.into());
    }
    let paths = docs.keys().map(String::as_str).collect::<Vec<_>>();
    rt.apply(
        &docs
            .iter()
            .map(|(u, t)| Change::Saved {
                uri: u.clone(),
                text: Arc::<str>::from(t.as_ref()),
            })
            .collect::<Vec<_>>(),
    )
    .unwrap();
    let views = paths
        .iter()
        .map(|&u| {
            s.view(
                if u.ends_with(".xml") {
                    java.mapper_analysis()
                } else {
                    java.analysis()
                },
                u,
            )
            .unwrap()
        })
        .collect::<Vec<_>>();
    drop(s.facts_batch_parallel(&views, &c, 2).unwrap());
    drop(views);
    rt.release_saved(&s, s.revision(), &paths, &c).unwrap();
    let b = rt.session("B").unwrap();
    let host = Arc::new(Event {
        docs,
        epoch: 1.into(),
        calls: 0.into(),
        visits: 0.into(),
    });
    for (session, text) in [
        ("S", BODY.replace("class Z", "class Y")),
        ("B", "class Y {void ran(){}}".into()),
    ] {
        rt.apply(&[Change::Edit {
            session: session.into(),
            document: Document {
                uri: Y.into(),
                version: 2,
            },
            text: text.into(),
        }])
        .unwrap();
    }
    let attach = |session: Arc<hyper_lsp_core::shared::Session>, id: &str| {
        let mut p = java.provider_with_files(session.clone(), host.clone());
        let h = p.attach("W", serde_json::Value::Null, 1_000_000).unwrap();
        assert!(p.prepare_navigation(id, &c).unwrap());
        assert_eq!(host.visits.swap(0, Relaxed), 2);
        let q:Request=serde_json::from_value(serde_json::json!({"contract":"H1","workspaceId":"W","sessionId":id,"requestId":"test","revision":h.revision(),"operation":"implementation","document":{"uri":API,"version":1},"position":{"line":0,"character":20},"limit":200})).unwrap();
        (p, h, q)
    };
    let (p, h, q) = attach(s.clone(), "S");
    let a = collect(&p, &h, &q, &c);
    assert_eq!(a.status, Status::Ok);
    assert!(a.complete);
    assert_eq!(
        a.items.iter().map(|x| x.uri.as_str()).collect::<Vec<_>>(),
        [Y, Z]
    );
    let (peer, hb, qb) = attach(b.clone(), "B");
    let clean = collect(&peer, &hb, &qb, &c);
    assert_eq!(clean.status, Status::Ok);
    assert!(clean.complete);
    assert_eq!(
        clean
            .items
            .iter()
            .map(|x| x.uri.as_str())
            .collect::<Vec<_>>(),
        [Z]
    );
    assert_eq!(collect(&p, &h, &q, &c).items.len(), 2);
    let (p, h, q) = attach(s.clone(), "S");
    let mut mapper = q.clone();
    mapper.operation = Operation::Definition;
    assert_eq!(collect(&p, &h, &mapper, &c).items[0].uri, XL);
    for uri in [A, B] {
        let mut r = q.clone();
        r.operation = Operation::References;
        r.include_declaration = Some(false);
        r.document.as_mut().unwrap().uri = uri.into();
        r.position.as_mut().unwrap().character = host.docs[uri].find("act()").unwrap() as u32;
        let res = collect(&p, &h, &r, &c);
        assert_eq!(res.status, Status::Partial, "{res:?}");
        assert!(!res.complete && res.reason.is_some() && res.items.is_empty());
    }
    assert_eq!(host.visits.load(Relaxed), 0);
    let mut xml = mapper.clone();
    xml.document.as_mut().unwrap().uri = ALIAS.into();
    xml.position.as_mut().unwrap().character = host.docs[ALIAS].find("userName").unwrap() as u32;
    let res = collect(&p, &h, &xml, &c);
    assert_eq!(res.status, Status::Partial, "{res:?}");
    assert!(!res.complete && res.items.len() == 1);
    assert_eq!(res.items[0].uri, "file:///fixture/User.java");
    assert_eq!(res.items[0].confidence, Confidence::Inferred);
    let fallback = host.visits.swap(0, Relaxed);
    assert!(fallback > 0);
    println!("ALIAS competing_static=2 partial mapper_alias=inferred fallback_visits={fallback}");
    let old = Delivery::begin(&h, &q, &c);
    let prior = collect(&p, &h, &q, &c);
    assert_eq!(prior.items.len(), 2);
    rt.apply(&[Change::Close {
        session: "S".into(),
        uri: Y.into(),
    }])
    .unwrap();
    assert_eq!(old.finish(prior).status, Status::Stale);
    assert_eq!(host.visits.load(Relaxed), 0);
    rt.try_revoke().unwrap();
    assert!(h.read("S", API).is_err());
    println!("INLINE S=2 B=1 S_rebind=2 peer_kept=2 close=stale revoke=denied visits=0");
}
#[test]
fn independent_producer_fences() {
    use hyper_lsp_core::shared::CandidateQuery;
    const NEW_XML: &str = "file:///fixture/new.xml";
    const NEW_JAVA: &str = "file:///fixture/Fresh.java";
    let dir = super::Cache::new();
    let rt = dir.open("W").unwrap();
    let java = JavaFacts::install(&rt, 1_000_000).unwrap();
    let s = rt.session("S").unwrap();
    let c = Cancellation::default();
    let mut docs: BTreeMap<String, Arc<str>> = BTreeMap::new();
    docs.insert(API.into(), "interface Api {void run();}".into());
    docs.insert(
        XL.into(),
        r#"<mapper namespace="Api"><select id="run">select 1</select></mapper>"#.into(),
    );
    rt.apply(
        &docs
            .iter()
            .map(|(u, t)| Change::Saved {
                uri: u.clone(),
                text: Arc::from(t.as_ref()),
            })
            .collect::<Vec<_>>(),
    )
    .unwrap();
    let j = java.analysis();
    let x = java.mapper_analysis();
    drop(
        s.facts_batch(&[s.view(j, API).unwrap(), s.view(x, XL).unwrap()], &c)
            .unwrap(),
    );
    rt.release_saved(&s, s.revision(), &[API, XL], &c).unwrap();
    docs.insert(NEW_XML.into(), "<other/>".into());
    docs.insert(
        NEW_JAVA.into(),
        "class Fresh implements Api { public void run(){} }".into(),
    );
    let host = Arc::new(Event {
        docs,
        epoch: 1.into(),
        calls: 0.into(),
        visits: 0.into(),
    });
    let mut p = java.provider_with_files(s.clone(), host.clone());
    let h = p.attach("W", serde_json::Value::Null, 1_000_000).unwrap();
    assert!(p.prepare_navigation("S", &c).unwrap());
    let bind = |spec| {
        h.prepare_candidates("S", spec, &c)
            .unwrap()
            .expect("Attached must forward the bound scope")
    };
    let verify = |proof: &hyper_lsp_core::shared::CandidateScope,
                  analysis: &hyper_lsp_core::shared::Analysis| {
        h.visit_candidates(
            proof,
            CandidateQuery {
                session: "S",
                revision: h.revision(),
                analysis,
                proven_keys: None,
            },
            &c,
            &mut |_| panic!("no key, no emission"),
        )
    };
    let q:Request=serde_json::from_value(serde_json::json!({"contract":"H1","workspaceId":"W","sessionId":"S","requestId":"test","revision":h.revision(),"operation":"definition","document":{"uri":API,"version":1},"position":{"line":0,"character":20},"limit":200})).unwrap();
    let mut implementation = q.clone();
    implementation.operation = Operation::Implementation;
    let previous = rt.cache_stats().unwrap().writes;
    let first = collect(&p, &h, &implementation, &c);
    assert_eq!(
        first.status,
        Status::Ok,
        "unprojected input must not invalidate its own proof: {first:?}"
    );
    assert!(first.complete);
    assert_eq!(first.items.len(), 1);
    assert_eq!(first.items[0].uri, NEW_JAVA);
    assert_eq!(rt.cache_stats().unwrap().writes, previous);
    let js = bind(j);
    let xml = bind(x);
    h.file_facts("S", x, NEW_XML, &c).unwrap();
    assert_eq!(verify(&js, j), Ok(false));
    assert_eq!(verify(&xml, x), Err(Error::Stale));
    let old = collect(&p, &h, &q, &c);
    assert_eq!(
        old.status,
        Status::Stale,
        "cannot reuse obsolete mapper proof"
    );
    assert!(!old.complete && old.items.is_empty());
    let xml = bind(x);
    h.file_facts("S", j, NEW_JAVA, &c).unwrap();
    assert_eq!(verify(&xml, x), Ok(false));
    assert_eq!(verify(&js, j), Err(Error::Stale));
    assert!(p.prepare_navigation("S", &c).unwrap());
    let current = collect(&p, &h, &q, &c);
    assert_eq!(current.items.len(), 1, "{current:?}");
    assert_eq!(current.items[0].uri, XL);
    let js = bind(j);
    host.epoch.store(0, Relaxed);
    assert_eq!(verify(&js, j), Err(Error::Stale));
    assert_eq!(verify(&xml, x), Err(Error::Stale));
    rt.try_revoke().unwrap();
    assert!(h.read("S", API).is_err());
}
#[test]
fn missing_java_reuses_parser_minimum_after_reopen() {
    let dir = super::Cache::new();
    let c = Cancellation::default();
    let api = "interface Api {void run();}";
    {
        let rt = dir.open("W").unwrap();
        let java = JavaFacts::install(&rt, 1_000_000).unwrap();
        let s = rt.session("S").unwrap();
        rt.apply(&[Change::Saved {
            uri: API.into(),
            text: api.into(),
        }])
        .unwrap();
        s.facts_batch(&[s.view(java.analysis(), API).unwrap()], &c)
            .unwrap();
    }
    let rt = dir.open("W").unwrap();
    let java = JavaFacts::install(&rt, 65_535).unwrap();
    let s = rt.session("S").unwrap();
    let files = Arc::new(Event {
        docs: BTreeMap::from([
            (API.into(), Arc::from(api)),
            (
                Z.into(),
                Arc::from("class Z implements Api {public void run(){}}"),
            ),
        ]),
        epoch: 1.into(),
        calls: 0.into(),
        visits: 0.into(),
    });
    let mut p = java.provider_with_files(s, files);
    assert!(p.prepare_navigation("S", &c).unwrap());
    let h = p.attach("W", serde_json::Value::Null, 1_000_000).unwrap();
    let q:Request=serde_json::from_value(serde_json::json!({"contract":"H1","workspaceId":"W","sessionId":"S","requestId":"low","revision":h.revision(),"operation":"implementation","document":{"uri":API,"version":1},"position":{"line":0,"character":20}})).unwrap();
    let page = collect(&p, &h, &q, &c);
    assert_eq!(page.status, Status::BudgetExceeded, "{page:?}");
    assert!(!page.complete && page.items.is_empty());
    assert_eq!(java.parses(), 0);
    assert!(rt.cache_stats().unwrap().hits > 0);
}

const PARAM: [(&str, &str); 4] = [
    (
        API,
        r#"interface Api { void pick(int i); void pick(String s); }"#,
    ),
    (MID, r#"abstract class Mid implements Api {}"#),
    (
        Z,
        r#"class Z extends Mid { public void pick(int i){} public void pick(String s){} }"#,
    ),
    (
        USAGE,
        r#"class Usage { void use(Api a){ a.pick(1); a.pick("s"); } }"#,
    ),
];
#[test]
fn parameterized_navigation() {
    let noise = 100;
    let dir = super::Cache::new();
    let rt = dir.open("W").unwrap();
    let java = JavaFacts::install(&rt, 1_000_000).unwrap();
    let s = rt.session("S").unwrap();
    let c = Cancellation::default();
    let mut docs: BTreeMap<String, Arc<str>> = BTreeMap::new();
    for (uri, body) in PARAM {
        docs.insert(uri.into(), body.into());
    }
    for i in 0..noise {
        docs.insert(format!("{ROOT}F{i:05}.java"), "// unrelated".into());
    }
    let inputs = docs.keys().map(String::as_str).collect::<Vec<_>>();
    for chunk in inputs.chunks(32) {
        rt.apply(
            &chunk
                .iter()
                .map(|&uri| Change::Saved {
                    uri: uri.into(),
                    text: Arc::from(docs[uri].as_ref()),
                })
                .collect::<Vec<_>>(),
        )
        .unwrap();
        let views = chunk
            .iter()
            .map(|u| s.view(java.analysis(), u).unwrap())
            .collect::<Vec<_>>();
        drop(s.facts_batch_parallel(&views, &c, 2).unwrap());
        drop(views);
        rt.release_saved(&s, s.revision(), chunk, &c).unwrap();
    }

    let host = Arc::new(Event {
        docs,
        epoch: 1.into(),
        calls: 0.into(),
        visits: 0.into(),
    });
    let mut p = java.provider_with_files(s, host.clone());
    let h = p.attach("W", serde_json::Value::Null, 1_000_000).unwrap();
    assert!(p.prepare_navigation("S", &c).unwrap());
    host.visits.store(0, Relaxed);
    let before = java.parses();
    for (op, src, dst) in [
        ("definition", USAGE, API),
        ("implementation", API, Z),
        ("references", API, USAGE),
    ] {
        for ordinal in 0..2 {
            let at = |uri: &str| host.docs[uri].match_indices("pick").nth(ordinal).unwrap().0;
            let q: Request = serde_json::from_value(serde_json::json!({
                "contract":"H1","workspaceId":"W","sessionId":"S","requestId":"param",
                "revision":h.revision(),"operation":op,"document":{"uri":src,"version":1},
                "position":{"line":0,"character":at(src)},"includeDeclaration":false,"limit":1
            }))
            .unwrap();
            host.calls.store(0, Relaxed);
            let start = std::time::Instant::now();
            let page = collect(&p, &h, &q, &c);
            println!(
                "PARAM n={noise} op={op} us={} calls={} status={:?}",
                start.elapsed().as_micros(),
                host.calls.load(Relaxed),
                page.status
            );
            assert_eq!(page.status, Status::Ok, "{page:?}");
            assert!(page.complete && page.next_cursor.is_none());
            assert_eq!(page.items.len(), 1, "{page:?}");
            assert_eq!(page.items[0].uri, dst);
            assert_eq!(page.items[0].range.start.character as usize, at(dst));
        }
    }
    let v = hyper_lsp_core::hosted::Hosted::new(&h, "S", &|| 1, Some(&p));
    let query = v.query(
        "relations",
        Document {
            uri: API.into(),
            version: 1,
        },
        None,
        20,
    );
    let page = v.relations(&query, &c);
    assert!(!page.complete);
    assert_eq!(page.items.len(), 3, "{page:?}");
    for offset in host.docs[API]
        .match_indices("pick")
        .zip(host.docs[Z].match_indices("pick"))
    {
        assert!(
            page.items.iter().any(
                |x| x.source.selection.start.character as usize == offset.0.0
                    && x.target.document.uri == Z
                    && x.target.selection.start.character as usize == offset.1.0
            )
        );
    }
    let cancelled = Cancellation::default();
    cancelled.cancel();
    assert_eq!(v.relations(&query, &cancelled).status, Status::Cancelled);
    host.epoch.store(0, Relaxed);
    let stale = v.relations(&query, &c);
    assert!(stale.items.is_empty());
    assert_eq!(stale.status, Status::Stale);
    assert_eq!(java.parses(), before);
    assert_eq!(host.visits.load(Relaxed), 0);
}
