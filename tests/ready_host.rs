use hyper_java_lsp::JavaFacts;
use hyper_lsp_core::{
    shared::{Runtime, WorkspaceFiles},
    *,
};
use std::collections::BTreeMap;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering::Relaxed},
};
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
        self.docs.get(u).cloned().ok_or(Error::Denied)
    }
}
#[test]
fn calibrated_replacement() {
    let dir = std::env::current_dir().unwrap().join("target/events");
    std::fs::create_dir(&dir).unwrap();
    let rt =
        Runtime::open_managed("W", ROOT, Arc::new(Budget::new(64_000_000)), &dir, 3 << 30).unwrap();
    let java = JavaFacts::install(&rt, 1_000_000).unwrap();
    let s = rt.session("S").unwrap();
    let b = rt.session("B").unwrap();
    let c = Cancellation::default();
    let mut docs: BTreeMap<String, Arc<str>> = BTreeMap::new();
    docs.insert(API.into(), "interface Api {void run();}".into());
    docs.insert(MID.into(), "abstract class Mid implements Api {}".into());
    docs.insert(Z.into(), BODY.into());
    docs.insert(
        XL.into(),
        r#"<mapper namespace="Api"><select id="run">select 1</select></mapper>"#.into(),
    );
    for i in 0..100 {
        docs.insert(
            format!("{ROOT}F{i:03}.java"),
            format!("class F{i:03} extends Other {{}}").into(),
        );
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
        if step == 0 {
            for u in docs.keys() {
                let id = if u == XL {
                    java.mapper_analysis()
                } else {
                    java.analysis()
                };
                h.file_facts("S", id, u, &c).unwrap();
            }
        }
        p.calibrate(session, host.clone(), &c, false, id).unwrap();
        let calibration = host.calls.swap(0, Relaxed);
        host.visits.store(0, Relaxed);
        let mut q:Request=serde_json::from_value(serde_json::json!({"contract":"H1","workspaceId":"W","sessionId":id,"requestId":"test","revision":h.revision(),"operation":"implementation","document":{"uri":API,"version":1},"position":{"line":0,"character":20},"limit":1})).unwrap();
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
