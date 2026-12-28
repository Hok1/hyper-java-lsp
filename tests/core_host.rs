use hyper_java_lsp::JavaProvider;
use hyper_lsp_core::*;
use serde_json::{Value, json};
use std::sync::Arc;
const CAP: usize = 1024 * 1024;
fn fixture() -> Value {
    serde_json::from_str(include_str!("../docs/fixtures.json")).unwrap()
}
fn host() -> Arc<MemoryHost> {
    let docs = fixture()["documents"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(name, s)| {
            (
                format!("file:///fixture/{name}"),
                Arc::from(s.as_str().unwrap()),
            )
        })
        .collect();
    Arc::new(MemoryHost::new("file:///fixture/", CAP, 7, docs))
}
#[test]
fn core_conformance() {
    let p = JavaProvider::new("W1", host());
    let h = p.attach("W1", Value::Null, CAP).unwrap();
    conformance::check_definition(&p, &h).unwrap();
}
#[test]
fn shared_lease() {
    let root = host();
    let p = JavaProvider::new("W1", root.clone());
    assert!(matches!(
        p.attach("other", Value::Null, CAP),
        Err(Error::Denied)
    ));
    assert!(matches!(
        p.attach("W1", Value::Null, CAP + 1),
        Err(Error::BudgetExceeded)
    ));
    let h = p.attach("W1", Value::Null, CAP).unwrap();
    let second = p.attach("W1", Value::Null, CAP).unwrap();
    assert!(root.reserve(1).is_err());
    p.release(&h, None, "done");
    p.release(&h, None, "again");
    assert!(root.reserve(1).is_err());
    let r: Request = serde_json::from_value(fixture()["request"].clone()).unwrap();
    assert_eq!(
        collect(&p, &h, &r, &Cancellation::default()).status,
        Status::Error
    );
    assert_eq!(
        collect(&p, &second, &r, &Cancellation::default()).status,
        Status::Ok
    );
    drop(second);
    assert!(root.reserve(CAP).is_ok());
    let small = p.attach("W1", Value::Null, 1).unwrap();
    assert_eq!(
        collect(&p, &small, &r, &Cancellation::default()).status,
        Status::BudgetExceeded
    );
}
#[test]
fn host_edits() {
    let root = host();
    let p = JavaProvider::new("W1", root.clone());
    let h = p.attach("W1", Value::Null, CAP).unwrap();
    let mut r: Request = serde_json::from_value(fixture()["request"].clone()).unwrap();
    let get = |r: &Request| collect(&p, &h, r, &Cancellation::default());
    let target = "file:///fixture/Api.java";
    assert_eq!(get(&r).items[0].range.start.line, 0);
    let edit = |uri: &str, text: &str| Change::Edit {
        session: "S1".into(),
        document: Document {
            uri: uri.into(),
            version: 2,
        },
        text: text.into(),
    };
    let a = root
        .apply(&[
            edit(target, "\ninterface Api {void run();}"),
            edit(
                "file:///fixture/Caller.java",
                fixture()["documents"]["Caller.java"].as_str().unwrap(),
            ),
        ])
        .unwrap();
    assert_eq!(a.revision, 7);
    assert_eq!(get(&r).status, Status::Stale);
    r.document.as_mut().unwrap().version = 2;
    let page = get(&r);
    assert_eq!(page.status, Status::Ok);
    assert_eq!(page.items[0].range.start.line, 1);
    r.session_id = "S2".into();
    r.document.as_mut().unwrap().version = 1;
    assert_eq!(get(&r).items[0].range.start.line, 0);
    p.release(&h, Some("S1"), "close");
    r.session_id = "S1".into();
    assert_eq!(get(&r).items[0].range.start.line, 0);
    let a = p
        .apply(
            &h,
            &[Change::Renamed {
                old: target.into(),
                uri: "file:///fixture/New.java".into(),
            }],
        )
        .unwrap();
    assert_eq!(get(&r).status, Status::Stale);
    r.revision = a.revision;
    assert_eq!(get(&r).items[0].uri, "file:///fixture/New.java");
}
#[test]
fn routes_are_not_navigation_items() {
    let p = JavaProvider::new("W1", host());
    let h = p.attach("W1", Value::Null, CAP).unwrap();
    let r:Request=serde_json::from_value(json!({"contract":"H1","operation":"routes","query":"/users","workspaceId":"W1","sessionId":"S1","revision":7,"requestId":"routes"})).unwrap();
    let c = Cancellation::default();
    assert_eq!(collect(&p, &h, &r, &c).status, Status::Unsupported);
    let routes = p.routes(&h, &r, &c).unwrap();
    assert_eq!(
        serde_json::to_value(&routes[0]).unwrap(),
        fixture()["routes"][0]
    );
    c.cancel();
    assert!(matches!(p.routes(&h, &r, &c), Err(Error::Cancelled)));
}
#[test]
fn hover_plaintext() {
    let p = JavaProvider::new("W1", host());
    let h = p.attach("W1", Value::Null, CAP).unwrap();
    let mut r: Request = serde_json::from_value(fixture()["request"].clone()).unwrap();
    r.operation = Operation::Hover;
    let a = collect(&p, &h, &r, &Cancellation::default());
    assert_eq!(a.status, Status::Ok);
    assert_eq!(a.items[0].detail.as_deref(), Some("Api.run()"));
    assert_eq!(a.items[0].range.start.character, 39);
}
#[test]
fn unsaved_new_source() {
    let p = JavaProvider::new("W1", host());
    let h = p.attach("W1", Value::Null, CAP).unwrap();
    let mut r: Request = serde_json::from_value(fixture()["request"].clone()).unwrap();
    let doc = Document {
        uri: "file:///fixture/Unsaved.java".into(),
        version: 3,
    };
    p.apply(
        &h,
        &[Change::Edit {
            session: r.session_id.clone(),
            document: doc.clone(),
            text: fixture()["documents"]["Caller.java"]
                .as_str()
                .unwrap()
                .into(),
        }],
    )
    .unwrap();
    r.document = Some(doc);
    let a = collect(&p, &h, &r, &Cancellation::default());
    assert_eq!(a.status, Status::Ok);
    assert_eq!(a.items[0].uri, "file:///fixture/Api.java");
    r.session_id = "S2".into();
    assert!(
        collect(&p, &h, &r, &Cancellation::default())
            .items
            .is_empty()
    );
}
#[test]
fn new_target_visible_only_in_own_session() {
    let p = JavaProvider::new("W1", host());
    let h = p.attach("W1", Value::Null, CAP).unwrap();
    let mut r: Request = serde_json::from_value(fixture()["request"].clone()).unwrap();
    let doc = Document {
        uri: "file:///fixture/NewType.java".into(),
        version: 1,
    };
    p.apply(
        &h,
        &[Change::Edit {
            session: "S1".into(),
            document: doc.clone(),
            text: "class NewType {}".into(),
        }],
    )
    .unwrap();
    r.operation = Operation::WorkspaceSymbol;
    r.query = Some("NewType".into());
    r.document = None;
    r.position = None;
    let count = |r: &Request| collect(&p, &h, r, &Cancellation::default()).items.len();
    assert_eq!(count(&r), 1);
    r.session_id = "S2".into();
    assert_eq!(count(&r), 0);
    r.session_id = "S1".into();
    p.apply(
        &h,
        &[Change::Close {
            session: "S1".into(),
            uri: doc.uri,
        }],
    )
    .unwrap();
    assert_eq!(count(&r), 0);
}
#[test]
fn invalid_requests_are_rejected() {
    let p = JavaProvider::new("W1", host());
    let h = p.attach("W1", Value::Null, CAP).unwrap();
    let mut r: Request = serde_json::from_value(fixture()["request"].clone()).unwrap();
    r.position = None;
    let mut replies = vec![];
    p.query(&h, &r, &Cancellation::default(), &mut |a| replies.push(a));
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0].status, Status::Error);
    r.operation = Operation::References;
    r.position = Some(Position {
        line: 0,
        character: 39,
    });
    assert_eq!(
        collect(&p, &h, &r, &Cancellation::default()).status,
        Status::Error
    );
}
#[test]
fn cursor_invalidated_by_overlay() {
    let p = JavaProvider::new("W1", host());
    let h = p.attach("W1", Value::Null, CAP).unwrap();
    let mut r: Request = serde_json::from_value(fixture()["request"].clone()).unwrap();
    r.document = None;
    r.position = None;
    r.operation = Operation::WorkspaceSymbol;
    r.query = Some("run".into());
    r.limit = Some(1);
    let get = |r: &Request| collect(&p, &h, r, &Cancellation::default());
    let first = get(&r);
    r.cursor = first.next_cursor;
    assert!(r.cursor.is_some());
    p.release(&h, Some("S1"), "drop");
    p.apply(
        &h,
        &[Change::Edit {
            session: "S1".into(),
            document: Document {
                uri: "file:///fixture/Api.java".into(),
                version: 2,
            },
            text: "interface Api {}".into(),
        }],
    )
    .unwrap();
    assert_eq!(get(&r).status, Status::Stale);
}

// Simulate a host that delivers an already-read target while an edit or
// cancellation is arriving. The original request document does not change.
struct Interleaved {
    base: Arc<MemoryHost>,
    cancel: Option<Cancellation>,
    fired: std::sync::atomic::AtomicBool,
}
impl HostServices for Interleaved {
    fn list(&self) -> Vec<String> {
        self.base.list()
    }
    fn read(&self, s: &str, u: &str) -> Result<Snapshot> {
        let before = self.base.read(s, u)?;
        if u.ends_with("/Api.java") && !self.fired.swap(true, std::sync::atomic::Ordering::SeqCst) {
            if let Some(token) = &self.cancel {
                token.cancel()
            } else {
                self.base.apply(&[Change::Edit {
                    session: s.into(),
                    document: Document {
                        uri: u.into(),
                        version: 2,
                    },
                    text: "interface Api {}".into(),
                }])?;
            }
        }
        Ok(before)
    }
    fn apply(&self, c: &[Change]) -> Result<Applied> {
        self.base.apply(c)
    }
    fn reserve(&self, n: usize) -> Result<Lease> {
        self.base.reserve(n)
    }
    fn revision(&self) -> u64 {
        self.base.revision()
    }
    fn release(&self, s: Option<&str>) {
        self.base.release(s)
    }
    fn subscribe(&self) -> Result<std::sync::mpsc::Receiver<Applied>> {
        self.base.subscribe()
    }
}
#[test]
fn no_late_delivery() {
    for expected in [Status::Cancelled, Status::Stale] {
        let c = Cancellation::default();
        let p = JavaProvider::new(
            "W1",
            Arc::new(Interleaved {
                base: host(),
                cancel: (expected == Status::Cancelled).then(|| c.clone()),
                fired: false.into(),
            }),
        );
        let h = p.attach("W1", Value::Null, CAP).unwrap();
        let r = serde_json::from_value(fixture()["request"].clone()).unwrap();
        let mut pages = vec![];
        p.query(&h, &r, &c, &mut |page| pages.push(page));
        assert_eq!(pages.len(), 1);
        assert_eq!(pages[0].status, expected);
        assert!(pages[0].items.is_empty());
    }
}

fn mapper_hover(mapper: &str, ty: &str, needle: &str) -> Page {
    let xml = format!(
        r#"<mapper namespace="p.Mapper">
<resultMap id="row" type="{ty}"/>
<select id="load" resultMap="row">select User from users</select>
</mapper>"#
    );
    let prefix = xml.split_once(needle).unwrap().0;
    let pos = Position {
        line: prefix.matches('\n').count() as u32,
        character: prefix.rsplit('\n').next().unwrap().encode_utf16().count() as u32,
    };
    let docs = [
        ("Mapper.xml", xml.as_str()),
        ("Mapper.java", mapper),
        (
            "model/User.java",
            "package model; public class User extends Base {}",
        ),
        ("other/User.java", "package other; class User {}"),
        (
            "src/test/java/Test.java",
            "package p; interface Mapper { other.User load(); }",
        ),
    ]
    .into_iter()
    .map(|(name, text)| (format!("file:///fixture/{name}"), Arc::from(text)))
    .collect();
    let p = JavaProvider::new(
        "W1",
        Arc::new(MemoryHost::new("file:///fixture/", CAP, 7, docs)),
    );
    let h = p.attach("W1", Value::Null, CAP).unwrap();
    let mut r: Request = serde_json::from_value(fixture()["request"].clone()).unwrap();
    r.operation = Operation::Hover;
    r.document.as_mut().unwrap().uri = "file:///fixture/Mapper.xml".into();
    r.position = Some(pos);
    collect(&p, &h, &r, &Cancellation::default())
}

#[test]
fn mapper_alias_hover_is_a_type_at_the_xml_token() {
    let mapper = "package p; interface Mapper { java.util.List<model.User> load(); }";
    let page = mapper_hover(mapper, "user", "user\"");
    assert_eq!(page.items.len(), 1, "{page:?}");
    assert_eq!(page.status, Status::Partial);
    assert!(!page.complete);
    let item = &page.items[0];
    assert_eq!(item.uri, "file:///fixture/Mapper.xml");
    assert_eq!(item.kind, "class");
    assert_eq!(item.confidence, Confidence::Inferred);
    assert_eq!(
        item.detail.as_deref(),
        Some("public class User extends Base\nmodel.User")
    );
    assert_eq!(
        (
            item.range.start.line,
            item.range.start.character,
            item.range.end.character
        ),
        (1, 26, 30)
    );
    let qualified = mapper_hover(mapper, "model.User", "User\"");
    assert_eq!(qualified.status, Status::Ok);
    assert_eq!(qualified.items[0].detail, item.detail);
    assert_eq!(qualified.items[0].confidence, Confidence::Exact);
}

#[test]
fn mapper_hover_preserves_ambiguity_and_never_guesses() {
    let ambiguous = mapper_hover(
        "package p; interface Mapper { model.User load(); other.User load(long id); }",
        "User",
        "User\"",
    );
    assert_eq!(ambiguous.status, Status::Partial);
    let mut details: Vec<_> = ambiguous
        .items
        .iter()
        .map(|i| i.detail.as_deref().unwrap())
        .collect();
    details.sort_unstable();
    assert_eq!(
        details,
        [
            "class User\nother.User",
            "public class User extends Base\nmodel.User"
        ]
    );
    let id = mapper_hover(
        "package p; interface Mapper { model.User load(); }",
        "User",
        "row\" type",
    );
    assert_eq!(
        id.items[0].detail.as_deref(),
        Some("resultMap p.Mapper.row")
    );
    for mapper in [
        "package p; interface Mapper { model.User other(); }",
        "package p; interface Mapper { hidden.User load(); }",
    ] {
        for needle in ["User\"", "User from"] {
            let page = mapper_hover(mapper, "User", needle);
            assert!(page.items.is_empty(), "{page:?}");
        }
    }
}
