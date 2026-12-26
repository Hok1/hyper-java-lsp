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
    assert_eq!(result["items"][0]["uri"], uri);
    assert_eq!(result["items"][0]["range"]["start"]["character"], 41);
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
