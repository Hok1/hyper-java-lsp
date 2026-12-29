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
            r#"package p; interface Factory<T extends Number>{ Root make(T id); }"# => {
                "92b920c21ba8cf206e23b0617d157be0a3d843356605b39e02c9b499e386748e"
            }
            r#"package p; abstract class Bridge<X extends Number> implements Factory<X>{}"# => {
                "5908cd750d8b33154fa65ba17d203bd0c872c2c4eea311d20957b534172c69d0"
            }
            r#"package p; class Good extends Bridge<Long>{public Leaf make(Long id){return null;} public Leaf make(String id){return null;}}"# => {
                "be46c26e2f28572267f7cd37ae471c384d8cc7bbece63de66e6692f2a09d657c"
            }
            r#"package p; class Root{}"# => {
                "a1d853f9b52cb215094c65bbc5ea092d8315ad4b1b41213351904cd12079712c"
            }
            r#"package p; class Leaf extends Middle{}"# => {
                "fba8b9f02e18794f225e7eeb6a425dd6f4e513383654befb0026dc21242a5490"
            }
            r#"package p; class Middle extends Root{}"# => {
                "88deafd4efb6c665ba7b1f95ba2c71aea7865e2032f87cb44fa5a5d51a6e7fd2"
            }
            r#"package p; class Bad implements Factory<String>{public Root make(String id){return null;}}"# => {
                "3b2846640ef4b4bc822c6e9b61107c23fd8f73301c7347b3f2e65a106afab6ac"
            }
            r#"package p; class Outer{ interface Factory{} }"# => {
                "882d7a84a78f6f99e8a617cfaf543defbdf94bb3ddea71293e58e71068aea563"
            }
            "interface Parent {}" => {
                "4a832ffa17d16a873b705b67705a8409419a86de8cabc09f8305cb17255f819a"
            }
            "class Child implements Parent {}" => {
                "9f52bdfc48096a213a560c203f1534a892cce3963804d1582825047378e352ad"
            }
            "class Concrete extends Child implements Parent { <Child> void other(){} }" => {
                "c77421b3b51413f345e0ea2a6c8286ea1faffae1d1a538becf85d6225cea3444"
            }
            "interface Contract { void apply(Parent p); void apply(Child c); <Child> void other(); }" => {
                "dbf4f9683c17c33cd46aee25a698e5b48b5b10dc3b7554dbda00323f15f139ea"
            }
            "class Client { Contract api; void go(Concrete value){ api.apply(value); } }" => {
                "def85cb2981278ee544561708da48caff297085fcafa5abb234d2c46c31a6173"
            }
            r#"<project><groupId>p</groupId><artifactId>app</artifactId><dependencies><dependency><groupId>p</groupId><artifactId>api</artifactId></dependency></dependencies></project>"# => {
                "4149fcd7558692da5d38874433343cbbbbbdaef641bd553c5677ec7598bf875e"
            }
            r#"<project><groupId>p</groupId><artifactId>app</artifactId><dependencies><dependency><groupId>p</groupId><artifactId>xxx</artifactId></dependency></dependencies></project>"# => {
                "fa6fac16639e62d0390c49a04c73853b2158cfa23356ed2a80478d6c0a989bb9"
            }
            r#"<project><groupId>p</groupId><artifactId>api</artifactId></project>"# => {
                "49fbc97e493e7238a8a37415039ba4a7ae3f8e7ff9d08c51d4adabeb10b5b9fb"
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
        let view = hyper_lsp_core::hosted::Hosted::new(&h, id, &|| 1, Some(&p));
        let mut request = view.query("arrows", q.document.clone().unwrap(), None, 1);
        let mut arrows = Vec::new();
        loop {
            let page = view.relations(&request, &c);
            assert_eq!(page.status, Status::Partial, "{event} {page:?}");
            arrows.extend(
                page.items
                    .iter()
                    .filter(|x| x.kind == hyper_lsp_core::hosted::RelationKind::OverriddenBy)
                    .map(|x| x.target.document.uri.clone()),
            );
            let Some(next) = page.next_query("next") else {
                break;
            };
            request = next;
        }
        arrows.sort();
        assert_eq!(arrows, expected, "{event}");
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
    docs.insert(format!("{ROOT}Parent.java"), "interface Parent {}".into());
    docs.insert(
        format!("{ROOT}Child.java"),
        "class Child implements Parent {}".into(),
    );
    docs.insert(
        format!("{ROOT}Concrete.java"),
        "class Concrete extends Child implements Parent { <Child> void other(){} }".into(),
    );
    docs.insert(
        format!("{ROOT}Contract.java"),
        "interface Contract { void apply(Parent p); void apply(Child c); <Child> void other(); }"
            .into(),
    );
    docs.insert(
        format!("{ROOT}Client.java"),
        "class Client { Contract api; void go(Concrete value){ api.apply(value); } }".into(),
    );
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

    docs.insert(format!("{ROOT}pom.xml"), "<project/>".into());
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
    let client = format!("{ROOT}Client.java");
    let contract = format!("{ROOT}Contract.java");
    let request: Request = serde_json::from_value(serde_json::json!({
        "contract":"H1","workspaceId":"W","sessionId":"S","requestId":"upcast",
        "revision":h.revision(),"operation":"definition","document":{"uri":client,"version":1},
        "position":{"line":0,"character":host.docs[&client].find("apply").unwrap()},"limit":1
    }))
    .unwrap();
    let page = collect(&p, &h, &request, &c);
    assert!(page.complete && page.next_cursor.is_none(), "{page:?}");
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].uri, contract);
    assert_eq!(
        page.items[0].range.start.character as usize,
        host.docs[&contract].rfind("apply").unwrap()
    );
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
    assert_eq!(page.items.len(), 4, "{page:?}");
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

#[test]
fn verified_relations_match_full_generic_bounds_covariance_and_nested_blockers() {
    use hyper_lsp_core::hosted::{Hosted, RelationKind};
    let sources = [
        "package p; interface Factory<T extends Number>{ Root make(T id); }",
        "package p; abstract class Bridge<X extends Number> implements Factory<X>{}",
        "package p; class Good extends Bridge<Long>{public Leaf make(Long id){return null;} public Leaf make(String id){return null;}}",
        "package p; class Root{}",
        "package p; class Leaf extends Middle{}",
        "package p; class Middle extends Root{}",
        "package p; class Bad implements Factory<String>{public Root make(String id){return null;}}",
        "package p; class Outer{ interface Factory{} }",
    ];
    for blocker in [false, true] {
        let dir = super::Cache::new();
        let rt = dir.open("W").unwrap();
        let java = JavaFacts::install(&rt, 1_000_000).unwrap();
        let s = rt.session("S").unwrap();
        let c = Cancellation::default();
        let mut docs = BTreeMap::new();
        for (i, src) in sources.iter().enumerate() {
            if !blocker && i + 1 == sources.len() {
                continue;
            }
            let uri = format!("{ROOT}Type{i}.java");
            rt.apply(&[Change::Saved {
                uri: uri.clone(),
                text: Arc::from(*src),
            }])
            .unwrap();
            drop(
                s.facts_batch(&[s.view(java.analysis(), &uri).unwrap()], &c)
                    .unwrap(),
            );
            rt.release_saved(&s, s.revision(), &[uri.as_str()], &c)
                .unwrap();
            docs.insert(uri, Arc::from(*src));
        }
        let host = Arc::new(Event {
            docs,
            epoch: 1.into(),
            calls: 0.into(),
            visits: 0.into(),
        });
        let mut oracle = Vec::new();
        for indexed in [false, true] {
            let mut p = java.provider_with_files(s.clone(), host.clone());
            let h = p.attach("W", serde_json::Value::Null, 1_000_000).unwrap();
            if indexed {
                assert!(p.prepare_navigation("S", &c).unwrap());
            }
            host.visits.store(0, Relaxed);
            let v = Hosted::new(&h, "S", &|| 1, Some(&p));
            let mut rows = Vec::new();
            for i in [0, 2] {
                let q = v.query(
                    "links",
                    Document {
                        uri: format!("{ROOT}Type{i}.java"),
                        version: 1,
                    },
                    None,
                    20,
                );
                let page = v.relations(&q, &c);
                assert_eq!(page.status, Status::Partial, "{page:?}");
                assert!(page.next_query("more").is_none());
                assert_eq!(
                    page.items
                        .iter()
                        .filter(|x| matches!(
                            x.kind,
                            RelationKind::OverriddenBy | RelationKind::Override
                        ))
                        .count(),
                    usize::from(!blocker),
                    "{page:?}"
                );
                rows.push(format!("{:?}", page.items));
            }
            if indexed {
                assert_eq!(host.visits.load(Relaxed), 0);
                assert_eq!(rows, oracle);
            } else {
                oracle = rows;
            }
        }
    }
}
#[test]
fn foreground_structure_before_index_survives_reopen() {
    use hyper_lsp_core::hosted::Hosted;
    let dir = super::Cache::new();
    let c = Cancellation::default();
    let docs: BTreeMap<String, Arc<str>> = BTreeMap::from([
        (API.into(), "interface Api {void run();}".into()),
        (USAGE.into(), CALL.into()),
        (Y.into(), "// unrelated".into()),
    ]);
    {
        let rt = dir.open("W").unwrap();
        let java = JavaFacts::install(&rt, 1_000_000).unwrap();
        let s = rt.session("S").unwrap();
        rt.apply(
            &docs
                .iter()
                .map(|(uri, text)| Change::Saved {
                    uri: uri.clone(),
                    text: text.clone(),
                })
                .collect::<Vec<_>>(),
        )
        .unwrap();
        let p = java.provider(s);
        let h = p.attach("W", serde_json::Value::Null, 1_000_000).unwrap();
        let v = Hosted::new(&h, "S", &|| 1, Some(&p));
        for uri in docs.keys() {
            let q = v.query(
                "outline",
                Document {
                    uri: uri.clone(),
                    version: 1,
                },
                None,
                20,
            );
            let page = v.structure(&q, &c);
            assert_eq!(page.status, Status::Ok, "{uri} {page:?}");
        }
        assert_eq!(java.parses(), docs.len());
        assert_eq!(rt.cache_stats().unwrap().writes, 3);
    }
    // No background batch. Event rejects any body read of the unrelated file.
    let rt = dir.open("W").unwrap();
    let java = JavaFacts::install(&rt, 1_000_000).unwrap();
    let host = Arc::new(Event {
        docs,
        epoch: 1.into(),
        calls: 0.into(),
        visits: 0.into(),
    });
    let mut p = java.provider_with_files(rt.session("S").unwrap(), host.clone());
    let h = p.attach("W", serde_json::Value::Null, 1_000_000).unwrap();
    assert!(p.prepare_navigation("S", &c).unwrap());
    host.visits.store(0, Relaxed);
    let request: Request = serde_json::from_value(serde_json::json!({
        "contract":"H1","workspaceId":"W","sessionId":"S","requestId":"after-reopen",
        "revision":h.revision(),"operation":"definition","document":{"uri":USAGE,"version":1},
        "position":{"line":0,"character":CALL.find("run").unwrap()},"limit":1
    }))
    .unwrap();
    let page = collect(&p, &h, &request, &c);
    assert!(page.complete && page.next_cursor.is_none(), "{page:?}");
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].uri, API);
    assert_eq!(page.items[0].range.start.character, 20);
    assert_eq!(page.items[0].confidence, Confidence::Exact);
    assert_eq!(java.parses(), 0);
    assert_eq!(host.visits.load(Relaxed), 0);
    assert_eq!(rt.cache_stats().unwrap().writes, 0);
}

struct Symbols(Event, AtomicUsize);
impl WorkspaceFiles for Symbols {
    fn visit(&self, c: &Cancellation, f: &mut dyn FnMut(&str) -> Result<()>) -> Result<()> {
        self.0.visit(c, f)
    }
    fn read(&self, u: &str) -> Result<Arc<str>> {
        if u.ends_with("/pom.xml") {
            self.1.fetch_add(1, Relaxed);
        }
        self.0.read(u)
    }
    fn trusted_epoch(&self) -> Option<u64> {
        self.0.trusted_epoch()
    }
    fn confirmed_digest(&self, u: &str) -> Result<Option<[u8; 32]>> {
        self.0.confirmed_digest(u)
    }
    fn authorized_digest(&self, u: &str, e: u64) -> Result<Option<[u8; 32]>> {
        if self.trusted_epoch() != Some(e) {
            return Err(Error::Stale);
        }
        self.confirmed_digest(u)
    }
}

#[test]
fn ordered_symbols_after_reopen() {
    let dir = super::Cache::new();
    let c = Cancellation::default();
    let files = Arc::new(Symbols(
        Event {
            docs: BTreeMap::from([
                (API.into(), "interface Api {void run();}".into()),
                (Z.into(), BODY.into()),
                (Y.into(), "// unrelated".into()),
                (
                    XL.into(),
                    r#"<mapper namespace="Api"><select id="run">select 1</select></mapper>"#.into(),
                ),
            ]),
            epoch: 1.into(),
            calls: 0.into(),
            visits: 0.into(),
        },
        0.into(),
    ));
    {
        let rt = dir.open("W").unwrap();
        let java = JavaFacts::install(&rt, 1_000_000).unwrap();
        let s = rt.session("S").unwrap();
        for (uri, text) in files.0.docs.iter().rev() {
            rt.apply(&[Change::Saved {
                uri: uri.clone(),
                text: Arc::from(text.as_ref()),
            }])
            .unwrap();
            let id = if uri == XL {
                java.mapper_analysis()
            } else {
                java.analysis()
            };
            s.facts_batch(&[s.view(id, uri).unwrap()], &c).unwrap();
            rt.release_saved(&s, s.revision(), &[uri], &c).unwrap();
        }
    }
    let rt = dir.open("W").unwrap();
    let java = JavaFacts::install(&rt, 1_000_000).unwrap();
    let mut provider = java.provider_with_files(rt.session("S").unwrap(), files.clone());
    assert!(provider.prepare_navigation("S", &c).unwrap());
    assert!(provider.prepare_symbols("S", &c).unwrap());
    let h = provider
        .attach("W", serde_json::Value::Null, 2_000_000)
        .unwrap();
    let mut r:Request=serde_json::from_value(serde_json::json!({"contract":"H1","workspaceId":"W","sessionId":"S","revision":h.revision(),"requestId":"ordered","operation":"workspaceSymbol","query":"RuN","limit":1})).unwrap();
    let before = files.0.visits.load(Relaxed);
    for u in [API, XL, Z] {
        let p = collect(&provider, &h, &r, &c);
        assert_eq!(p.items.len(), 1, "{p:?}");
        assert_eq!(p.items[0].uri, u);
        assert_eq!(p.status == Status::Partial, u == XL);
        assert_eq!(p.next_cursor.is_some(), u != Z);
        r.cursor = p.next_cursor;
    }
    assert_eq!(files.0.visits.load(Relaxed), before, "no query inventory");
    assert_eq!(rt.cache_stats().unwrap().hits, 0, "no full facts");
    assert_eq!(java.parses(), 0);
    let first = collect(&provider, &h, &r, &c);
    r.cursor = first.next_cursor;
    let stopped = Cancellation::default();
    stopped.cancel();
    assert_eq!(
        collect(&provider, &h, &r, &stopped).status,
        Status::Cancelled
    );
    files.0.epoch.store(0, Relaxed);
    let expired = collect(&provider, &h, &r, &c);
    assert!(expired.items.is_empty());
    assert_ne!(expired.status, Status::Ok);
}

#[test]
fn calibrated_maven_scope_reused_only_until_change() {
    for client in [
        "file:///fixture/app/src/main/java/Usage.java",
        "file:///fixture/app/src/test/java/Usage.java",
    ] {
        check_calibrated_scope(client);
    }
}
fn check_calibrated_scope(client: &str) {
    const TARGET: &str = "file:///fixture/api/src/main/java/Api.java";
    const APP: &str = "file:///fixture/app/pom.xml";
    const LIB: &str = "file:///fixture/api/pom.xml";
    let dir = super::Cache::new();
    let rt = dir.open("W").unwrap();
    let java = JavaFacts::install(&rt, 1_000_000).unwrap();
    let c = Cancellation::default();
    let s = rt.session("S").unwrap();
    let mut docs: BTreeMap<String, Arc<str>> = BTreeMap::from([
        (TARGET.into(), "interface Api {void run();}".into()),
        (client.into(), CALL.into()),
        (
            LIB.into(),
            r#"<project><groupId>p</groupId><artifactId>api</artifactId></project>"#.into(),
        ),
    ]);
    for (u, t) in docs.iter().filter(|(u, _)| u.ends_with(".java")) {
        rt.apply(&[Change::Saved {
            uri: u.clone(),
            text: Arc::from(t.as_ref()),
        }])
        .unwrap();
        s.facts_batch(&[s.view(java.analysis(), u).unwrap()], &c)
            .unwrap();
        rt.release_saved(&s, s.revision(), &[u], &c).unwrap();
    }
    for (epoch, pom) in [
        (
            1,
            r#"<project><groupId>p</groupId><artifactId>app</artifactId><dependencies><dependency><groupId>p</groupId><artifactId>api</artifactId></dependency></dependencies></project>"#,
        ),
        (
            2,
            r#"<project><groupId>p</groupId><artifactId>app</artifactId><dependencies><dependency><groupId>p</groupId><artifactId>xxx</artifactId></dependency></dependencies></project>"#,
        ),
    ] {
        docs.insert(APP.into(), pom.into());
        let files = Arc::new(Symbols(
            Event {
                docs: docs.clone(),
                epoch: epoch.into(),
                calls: 0.into(),
                visits: 0.into(),
            },
            0.into(),
        ));
        let mut p = java.provider_with_files(s.clone(), files.clone());
        assert!(p.prepare_navigation("S", &c).unwrap());

        let h = p.attach("W", serde_json::Value::Null, 2_000_000).unwrap();
        let q:Request=serde_json::from_value(serde_json::json!({"contract":"H1","workspaceId":"W","sessionId":"S","requestId":"pom","revision":h.revision(),"operation":"references","document":{"uri":TARGET,"version":1},"position":{"line":0,"character":20},"includeDeclaration":false,"limit":10})).unwrap();
        let definition:Request=serde_json::from_value(serde_json::json!({"contract":"H1","workspaceId":"W","sessionId":"S","requestId":"forward","revision":h.revision(),"operation":"definition","document":{"uri":client,"version":1},"position":{"line":0,"character":CALL.find("run").unwrap()},"limit":10})).unwrap();
        // Baseline and prepared mode must return identical production references.
        // Only forward navigation and test callers currently enforce module reachability.
        let run = |provider: &hyper_java_lsp::JavaProvider| {
            let refs = collect(provider, &h, &q, &c);
            let def = collect(provider, &h, &definition, &c);
            for page in [&refs, &def] {
                assert!(
                    matches!(page.status, Status::Ok | Status::Partial),
                    "{page:?}"
                );
                assert!(page.next_cursor.is_none());
            }
            if client.contains("/src/test/") {
                assert_eq!(
                    refs.items
                        .iter()
                        .map(|i| i.uri.as_str())
                        .collect::<Vec<_>>(),
                    if epoch == 1 { vec![client] } else { vec![] },
                    "{refs:?}"
                );
            }
            assert_eq!(
                def.items.iter().map(|i| i.uri.as_str()).collect::<Vec<_>>(),
                if epoch == 1 { vec![TARGET] } else { vec![] },
                "{def:?}"
            );
            serde_json::to_value((refs, def)).unwrap()
        };
        let oracle = run(&p);
        assert!(p.prepare_symbols("S", &c).unwrap());
        let before = files.1.load(Relaxed);
        for _ in 0..2 {
            assert_eq!(run(&p), oracle);
        }
        assert_eq!(
            files.1.load(Relaxed) - before,
            0,
            "no query-time POM reread"
        );
        files.0.epoch.store(0, Relaxed);
        let rejected = collect(&p, &h, &q, &c);
        assert!(rejected.items.is_empty() && rejected.status != Status::Ok);
    }
}

#[test]
fn symbols_require_all_producers_and_never_expose_shadowed_names() {
    let dir = super::Cache::new();
    let rt = dir.open("W").unwrap();
    let java = JavaFacts::install(&rt, 1_000_000).unwrap();
    let c = Cancellation::default();
    let files = Arc::new(Symbols(
        Event {
            docs: BTreeMap::from([
                (MID.into(), "abstract class Mid implements Api {}".into()),
                (API.into(), "interface Api {void run();}".into()),
                (
                    XL.into(),
                    r#"<mapper namespace="Api"><select id="run">select 1</select></mapper>"#.into(),
                ),
            ]),
            epoch: 1.into(),
            calls: 0.into(),
            visits: 0.into(),
        },
        0.into(),
    ));
    let s = rt.session("S").unwrap();
    // Keep one unshadowed Java file so ordinary navigation can prepare
    // even when the API is a draft. Section coverage must still fail.
    for uri in [MID, API] {
        rt.apply(&[Change::Saved {
            uri: uri.into(),
            text: Arc::from(files.0.docs[uri].as_ref()),
        }])
        .unwrap();
        s.facts_batch(&[s.view(java.analysis(), uri).unwrap()], &c)
            .unwrap();
        rt.release_saved(&s, s.revision(), &[uri], &c).unwrap();
    }
    let query = |session: &str, needle: &str, ready: bool| {
        let mut p = java.provider_with_files(
            if session == "S" {
                s.clone()
            } else {
                rt.session(session).unwrap()
            },
            files.clone(),
        );
        assert!(p.prepare_navigation(session, &c).unwrap());
        assert_eq!(p.prepare_symbols(session, &c).unwrap(), ready);
        let h = p.attach("W", serde_json::Value::Null, 2_000_000).unwrap();
        let r:Request=serde_json::from_value(serde_json::json!({"contract":"H1","workspaceId":"W","sessionId":session,"revision":h.revision(),"requestId":"missing","operation":"workspaceSymbol","query":needle,"limit":100})).unwrap();
        let page = collect(&p, &h, &r, &c);
        assert!(
            matches!(page.status, Status::Ok | Status::Partial),
            "{page:?}"
        );
        page.items.into_iter().map(|i| i.uri).collect::<Vec<_>>()
    };
    assert_eq!(query("S", "un", false), [API, XL]);
    rt.apply(&[Change::Saved {
        uri: XL.into(),
        text: Arc::from(files.0.docs[XL].as_ref()),
    }])
    .unwrap();
    s.facts_batch(&[s.view(java.mapper_analysis(), XL).unwrap()], &c)
        .unwrap();
    rt.release_saved(&s, s.revision(), &[XL], &c).unwrap();
    assert_eq!(query("S", "un", true), [API, XL]);
    rt.apply(&[Change::Edit {
        session: "S".into(),
        document: Document {
            uri: API.into(),
            version: 2,
        },
        text: "interface Api {void ran();}".into(),
    }])
    .unwrap();
    assert_eq!(query("S", "un", false), [XL]);
    assert_eq!(query("S", "ran", false), [API]);
    assert_eq!(query("B", "un", true), [API, XL]);
}
