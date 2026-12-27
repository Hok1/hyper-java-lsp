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
    assert_eq!(result["status"], "partial");
    assert_eq!(result["items"][0]["confidence"], "inferred");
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

#[test]
fn dependency_page_rechecks_content_and_authority() {
    let src = "import lib.Api; class C { Api a; void go(){ a.run(unknown); } }";
    let p = create_provider("W", 1, "file:///w/", &json!({"C.java":src})).unwrap();
    let mut q = json!({"contract":"H1","operation":"definition","workspaceId":"W","revision":1,"sessionId":"S","requestId":"d","limit":1,"document":{"uri":"file:///w/C.java","version":1},"position":{"line":0,"character":src.find("run(").unwrap()}});
    let uri = "jar:file:///synthetic/lib.jar!/lib/Api.java";
    let host = || MemoryHost::new("file:///w/", 65536, 1, BTreeMap::new());
    let source = "package lib; public interface Api { void run(String s); void run(Long n); }";
    let grant = host().with_dependencies(BTreeMap::from([(uri.into(), source.into())]));
    let c = Cancellation::default();
    let first = p.query_with_dependency(&q, &grant, uri, &c, 4096).unwrap();
    assert!(first["nextCursor"].is_string(), "{first}");
    q["cursor"] = first["nextCursor"].clone();
    assert!(matches!(
        p.query_with_dependency(&q, &host(), uri, &c, 4096),
        Err(Error::Denied)
    ));
    let changed =
        host().with_dependencies(BTreeMap::from([(uri.into(), format!(" {source}").into())]));
    assert!(matches!(
        p.query_with_dependency(&q, &changed, uri, &c, 4096),
        Err(Error::Stale)
    ));
    let second = p.query_with_dependency(&q, &grant, uri, &c, 4096).unwrap();
    assert_eq!(second["items"][0]["uri"], uri);
    assert_ne!(first["items"][0]["range"], second["items"][0]["range"]);
    assert!(second["nextCursor"].is_null());
}

#[test]
fn external_type_and_method_hover_are_grant_scoped() {
    let src = "import lib.Api; class C { Api service; void go(){ service.run(); } }";
    let p = create_provider("W", 1, "file:///w/", &json!({"C.java":src})).unwrap();
    let uri = "jar:file:///synthetic/lib.jar!/lib/Api.java";
    let host = || MemoryHost::new("file:///w/", 65536, 1, BTreeMap::new());
    let grant = |pkg: &str| {
        host().with_dependencies(BTreeMap::from([(
            uri.into(),
            format!("package {pkg}; public interface Api {{ void run(); }}").into(),
        )]))
    };
    let c = Cancellation::default();
    for (operation, needle) in [("typeDefinition", "service;"), ("hover", "run()")] {
        let at = src.find(needle).unwrap();
        let q = json!({"contract":"H1","operation":operation,"workspaceId":"W","revision":1,"sessionId":"S","requestId":"d","document":{"uri":"file:///w/C.java","version":1},"position":{"line":0,"character":at}});
        let page = p
            .query_with_dependency(&q, &grant("lib"), uri, &c, 4096)
            .unwrap();
        assert_eq!(page["status"], "partial");
        assert_eq!(page["complete"], false);
        assert_eq!(page["items"].as_array().unwrap().len(), 1, "{page}");
        let hit = &page["items"][0];
        assert_eq!(hit["confidence"], "inferred");
        if operation == "hover" {
            assert_eq!(hit["text"], "lib.Api.run()");
            assert_eq!(hit["range"]["start"]["character"], at);
        } else {
            assert_eq!(hit["uri"], uri);
            assert_eq!(hit["range"]["start"]["character"], 30);
        }
        let other = p
            .query_with_dependency(&q, &grant("other"), uri, &c, 4096)
            .unwrap();
        assert_eq!(other["items"], json!([]));
        assert_eq!(other["complete"], false);
        assert!(matches!(
            p.query_with_dependency(&q, &host(), uri, &c, 4096),
            Err(Error::Denied)
        ));
        assert_eq!(p.query(&q)["items"], json!([]));
    }
}

#[test]
fn applied_type_prefers_local_and_never_promotes_an_external_entry() {
    let caller = "package app; import lib.Box; class Caller { Box<String> value; }";
    let ty = "package lib; public class Box<T> {}";
    let uri = "jar:file:///synthetic/library.jar!/lib/Box.java";
    let q = json!({"contract":"H1","operation":"typeDefinition","workspaceId":"W","revision":1,"sessionId":"S","requestId":"type","document":{"uri":"file:///w/Caller.java","version":1},"position":{"line":0,"character":caller.find("value").unwrap()}});
    let host = || MemoryHost::new("file:///w/", 65536, 1, BTreeMap::new());
    let c = Cancellation::default();
    let local = create_provider(
        "W",
        1,
        "file:///w/",
        &json!({"Caller.java":caller,"Box.java":ty}),
    )
    .unwrap();
    let page = local
        .query_with_dependency(&q, &host(), uri, &c, 0)
        .unwrap();
    assert_eq!(page["items"][0]["uri"], "file:///w/Box.java");
    assert_eq!(page["status"], "ok");
    let external = create_provider("W", 1, "file:///w/", &json!({"Caller.java":caller})).unwrap();
    let grant = host().with_dependencies(BTreeMap::from([(uri.into(), ty.into())]));
    let page = external
        .query_with_dependency(&q, &grant, uri, &c, 4096)
        .unwrap();
    assert_eq!(page["items"][0]["uri"], uri);
    assert_eq!(page["items"][0]["confidence"], "inferred");
    assert_eq!(page["status"], "partial");
    assert_eq!(page["complete"], false);
    assert!(matches!(
        external.query_with_dependency(&q, &host(), uri, &c, 4096),
        Err(Error::Denied)
    ));
}

#[test]
fn authorized_generic_import_does_not_override_a_nested_type() {
    let caller = "import lib.Box; class C { static class Box<T> {} Box<String> value; }";
    let p = create_provider("W", 1, "file:///w/", &json!({"Caller.java":caller})).unwrap();
    let uri = "jar:file:///synthetic/lib.jar!/lib/Box.java";
    let grant = MemoryHost::new("file:///w/", 65536, 1, BTreeMap::new()).with_dependencies(
        BTreeMap::from([(uri.into(), "package lib; public class Box<T> {}".into())]),
    );
    let q = json!({"contract":"H1","operation":"typeDefinition","workspaceId":"W","revision":1,"sessionId":"S","requestId":"type","document":{"uri":"file:///w/Caller.java","version":1},"position":{"line":0,"character":caller.find("value").unwrap()}});
    let page = p
        .query_with_dependency(&q, &grant, uri, &Cancellation::default(), 4096)
        .unwrap();
    assert_eq!(page["status"], "partial");
    assert_eq!(page["items"], json!([]));
}

#[test]
fn explicit_generic_owner_still_requires_a_current_grant() {
    let caller = "class C { static class Box<T> {} lib.Box<String> value; }";
    let p = create_provider("W", 1, "file:///w/", &json!({"Caller.java":caller})).unwrap();
    let uri = "jar:file:///synthetic/lib.jar!/lib/Box.java";
    let host = || MemoryHost::new("file:///w/", 65536, 1, BTreeMap::new());
    let grant = host().with_dependencies(BTreeMap::from([(
        uri.into(),
        "package lib; public class Box<T> {}".into(),
    )]));
    let q = json!({"contract":"H1","operation":"typeDefinition","workspaceId":"W","revision":1,"sessionId":"S","requestId":"type","document":{"uri":"file:///w/Caller.java","version":1},"position":{"line":0,"character":caller.find("value").unwrap()}});
    let c = Cancellation::default();
    let page = p.query_with_dependency(&q, &grant, uri, &c, 4096).unwrap();
    assert_eq!(page["status"], "partial");
    assert_eq!(page["items"][0]["uri"], uri);
    assert_eq!(page["items"][0]["confidence"], "inferred");
    assert!(matches!(
        p.query_with_dependency(&q, &host(), uri, &c, 4096),
        Err(Error::Denied)
    ));
}

#[test]
fn sibling_type_can_mask_an_explicit_package() {
    let caller = "package app; class C { static class Box<T> {} lib.Box<String> value; }";
    let q = json!({"contract":"H1","operation":"typeDefinition","workspaceId":"W","revision":1,"sessionId":"S","requestId":"type","document":{"uri":"file:///w/Caller.java","version":1},"position":{"line":0,"character":caller.find("value").unwrap()}});
    for (package, hidden) in [("app", true), ("other", false)] {
        let p=create_provider("W",1,"file:///w/",&json!({"Caller.java":caller,
            "Sibling.java":format!("package {package}; class lib {{ static class Box<T> {{}} }}"),
            "Box.java":"package lib; public class Box<T> {}"
        })).unwrap();
        let page = p.query(&q);
        if hidden {
            assert_eq!(page["items"], json!([]), "{page}");
            assert_eq!(page["status"], "partial");
        } else {
            assert_eq!(page["items"][0]["uri"], "file:///w/Box.java");
            assert_eq!(page["status"], "ok");
        }
    }
}

#[test]
fn a_visible_wildcard_type_can_hide_a_package_prefix() {
    let caller = "import unused.*; import other.*; class C { static class Box<T> {} lib.Box<String> value; }";
    let q = json!({"contract":"H1","operation":"typeDefinition","workspaceId":"W","revision":1,"sessionId":"S","requestId":"type","document":{"uri":"file:///w/Caller.java","version":1},"position":{"line":0,"character":caller.find("value").unwrap()}});
    for (package, hidden) in [("other", true), ("unused", true), ("unrelated", false)] {
        let p=create_provider("W",1,"file:///w/",&json!({"Caller.java":caller,
            "lib.java":format!("package {package}; public class lib {{ public static class Box<T> {{}} }}"),
            "Box.java":"package lib; public class Box<T> {}"
        })).unwrap();
        let page = p.query(&q);
        if hidden {
            assert_eq!(page["items"], json!([]), "{page}");
            assert_eq!(page["status"], "partial");
        } else {
            assert_eq!(page["items"][0]["uri"], "file:///w/Box.java");
            assert_eq!(page["status"], "ok");
        }
    }
}
