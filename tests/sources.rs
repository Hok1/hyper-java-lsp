#![cfg(feature = "sources-jar")]
use hyper_java_lsp::create_provider;
use serde_json::json;
use std::io::{Cursor, Write};
#[test]
fn explicit_jar_is_query_local() {
    let docs = json!({"C.java":"import lib.Api; class C { Api a; void f(){a.run();} }"});
    let p = create_provider("W", 1, "file:///w/", &docs).unwrap();
    let r = json!({"contract":"H1","operation":"definition","workspaceId":"W","revision":1,"sessionId":"S","requestId":"r","document":{"uri":"file:///w/C.java","version":1},"position":{"line":0,"character":44}});
    assert_eq!(p.query(&r)["status"], "partial");
    let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
    z.start_file("lib/Api.java", zip::write::SimpleFileOptions::default())
        .unwrap();
    z.write_all(b"package lib; public interface Api { void run(); }")
        .unwrap();
    let bytes = z.finish().unwrap().into_inner();
    let uri = "jar:file:///cache/lib-sources.jar!/lib/Api.java";
    let result = p.query_with_source(&r, uri, &bytes, 4096).unwrap();
    assert_eq!(result["status"], "partial", "{result}");
    assert_eq!(result["complete"], false);
    assert_eq!(result["items"][0]["confidence"], "inferred");
    assert_eq!(result["items"][0]["uri"], uri);
    assert_eq!(result["items"][0]["range"]["start"]["character"], 41);
    for (operation, col) in [("typeDefinition", 30), ("hover", 44)] {
        let mut query = r.clone();
        query["operation"] = json!(operation);
        query["position"]["character"] = json!(col);
        let page = p.query_with_source(&query, uri, &bytes, 4096).unwrap();
        assert_eq!(page["status"], "partial");
        assert_eq!(page["items"][0]["confidence"], "inferred", "{page}");
        if operation == "hover" {
            assert_eq!(page["items"][0]["text"], "lib.Api.run()");
        } else {
            assert_eq!(page["items"][0]["uri"], uri);
        }
        assert!(p.query_with_source(&query, uri, &[], 4096).is_err());
    }
    assert!(p.query_with_source(&r, uri, &bytes, 8).is_err());
    assert!(
        p.query_with_source(
            &r,
            "jar:file:///cache/lib-sources.jar!/../lib/Api.java",
            &bytes,
            4096
        )
        .is_err()
    );
    assert_eq!(p.query(&r)["items"], json!([]));

    let caller = "import java.util.Map; import lib.Api; class C { Map<Map<String, Long>, Api> m; void f(Map<String,Long> key){m.get(key).run();} }";
    let nested = create_provider("W", 1, "file:///w/", &json!({"C.java":caller})).unwrap();
    let mut request = r.clone();
    request["position"]["character"] = json!(caller.find("run()").unwrap());
    let result = nested
        .query_with_source(&request, uri, &bytes, 4096)
        .unwrap();
    assert_eq!(result["items"][0]["uri"], uri, "{result}");
    assert_eq!(result["items"][0]["range"]["start"]["character"], 41);
    assert_eq!(nested.query(&request)["items"], json!([]));
}

#[test]
fn archive_pages_require_the_same_entry_and_fresh_authorization() {
    let src = "import lib.Api; class C { Api a; void f(){ a.run(unknown); } }";
    let p = create_provider("W", 1, "file:///w/", &json!({"C.java":src})).unwrap();
    let mut q = json!({"contract":"H1","operation":"definition","workspaceId":"W","revision":1,"sessionId":"S","requestId":"d","limit":1,"document":{"uri":"file:///w/C.java","version":1},"position":{"line":0,"character":src.find("run(").unwrap()}});
    let uri = "jar:file:///synthetic/lib.jar!/lib/Api.java";
    let archive = |prefix: &str| {
        let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
        z.start_file("lib/Api.java", zip::write::SimpleFileOptions::default())
            .unwrap();
        write!(
            z,
            "{prefix}package lib; public interface Api {{ void run(String s); void run(Long n); }}"
        )
        .unwrap();
        z.finish().unwrap().into_inner()
    };
    let bytes = archive("");
    let first = p.query_with_source(&q, uri, &bytes, 4096).unwrap();
    assert!(first["nextCursor"].is_string(), "{first}");
    q["cursor"] = first["nextCursor"].clone();
    assert!(p.query_with_source(&q, uri, &[], 4096).is_err());
    assert!(p.query_with_source(&q, uri, &bytes, 8).is_err());
    assert!(p.query_with_source(&q, uri, &archive(" "), 4096).is_err());
    assert!(
        p.query_with_source(&q, "jar:file:///other.jar!/lib/Api.java", &bytes, 4096)
            .is_err()
    );
    // A host-granted URI with identical bytes cannot consume archive pages.
    let grant = hyper_lsp_core::MemoryHost::new("file:///w/", 65536, 1, Default::default())
        .with_dependencies(std::collections::BTreeMap::from([(
            uri.into(),
            "package lib; public interface Api { void run(String s); void run(Long n); }".into(),
        )]));
    let c = hyper_lsp_core::Cancellation::default();
    let foreign = p.query_with_dependency(&q, &grant, uri, &c, 4096).unwrap();
    assert_eq!(foreign["status"], "stale");
    assert_eq!(foreign["complete"], false);
    let mut dep = q.clone();
    dep["cursor"] = json!(null);
    let granted = p
        .query_with_dependency(&dep, &grant, uri, &c, 4096)
        .unwrap();
    assert!(granted["nextCursor"].is_string());
    dep["cursor"] = granted["nextCursor"].clone();
    let foreign = p.query_with_source(&dep, uri, &bytes, 4096).unwrap();
    assert_eq!(foreign["status"], "stale");
    assert_eq!(foreign["items"], json!([]));
    let local = p.query(&q);
    assert_eq!(local["status"], "stale");
    assert_eq!(local["items"], json!([]));
    let second = p.query_with_source(&q, uri, &bytes, 4096).unwrap();
    for page in [&first, &second] {
        assert_eq!(page["status"], "partial");
        assert_eq!(page["complete"], false);
        assert_eq!(page["items"][0]["confidence"], "inferred");
        assert_eq!(page["items"][0]["uri"], uri);
    }
    assert_ne!(first["items"][0]["range"], second["items"][0]["range"]);
    assert!(second["nextCursor"].is_null());
}
