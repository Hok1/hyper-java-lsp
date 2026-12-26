use hyper_java_lsp::create_provider;
use hyper_lsp_core::{Cancellation, Error, MemoryHost};
use serde_json::json;
use std::collections::BTreeMap;

#[test]
fn granted_source_entry_is_ephemeral() {
    let src = "import java.time.Clock; class C { Clock c; void go(){ c.millis(); } }";
    let p = create_provider("W", 1, "file:///w/", &json!({"C.java":src})).unwrap();
    let q = json!({"contract":"H1","operation":"definition","workspaceId":"W","revision":1,"sessionId":"S","requestId":"d","document":{"uri":"file:///w/C.java","version":1},"position":{"line":0,"character":src.find("millis").unwrap()}});
    let uri = "jar:file:///synthetic/src.zip!/java.base/java/time/Clock.java";
    let host = |revision| MemoryHost::new("file:///w/", 65536, revision, BTreeMap::new());
    let grant = host(1).with_dependencies(BTreeMap::from([(
        uri.into(),
        "package java.time; public abstract class Clock {\n public abstract long millis(); }"
            .into(),
    )]));
    let c = Cancellation::default();
    let result = p.query_with_dependency(&q, &grant, uri, &c, 4096).unwrap();
    assert_eq!(result["items"][0]["uri"], uri);
    assert_eq!(
        result["items"][0]["range"]["start"],
        json!({"line":1,"character":22})
    );
    assert_eq!(p.query(&q)["items"], json!([]));
    assert!(matches!(
        p.query_with_dependency(&q, &host(1), uri, &c, 4096),
        Err(Error::Denied)
    ));
    assert!(matches!(
        p.query_with_dependency(&q, &host(2), uri, &c, 4096),
        Err(Error::Stale)
    ));
    assert!(matches!(
        p.query_with_dependency(&q, &grant, uri, &c, 8),
        Err(Error::BudgetExceeded)
    ));
    c.cancel();
    assert!(matches!(
        p.query_with_dependency(&q, &grant, uri, &c, 4096),
        Err(Error::Cancelled)
    ));
}
