use hyper_java_lsp::create_provider;
use serde_json::{Value, json};
fn fixture() -> Value {
    serde_json::from_str(include_str!("../docs/fixtures.json")).unwrap()
}
#[test]
fn definition() {
    let f = fixture();
    let p = create_provider("W1", 7, "file:///fixture/", &f["documents"]).unwrap();
    assert_eq!(p.query(&f["request"]), f["response"]);
}
#[test]
fn implementation() {
    let mut f = fixture();
    f["request"]["operation"] = json!("implementation");
    let p = create_provider("W1", 7, "file:///fixture/", &f["documents"]).unwrap();
    let a = p.query(&f["request"]);
    for k in ["uri", "range"] {
        assert_eq!(a["items"][0][k], f["expectedImplementation"][k]);
    }
}
#[test]
fn references() {
    let mut f = fixture();
    let r = &mut f["request"];
    r["operation"] = json!("references");
    r["includeDeclaration"] = json!(false);
    let p = create_provider("W1", 7, "file:///fixture/", &f["documents"]).unwrap();
    let a = p.query(&f["request"]);
    assert_eq!(a["items"][0]["uri"], "file:///fixture/Caller.java");
    assert_eq!(a["items"].as_array().unwrap().len(), 1);
}
#[test]
fn overload() {
    let mut f = fixture();
    f["documents"]["Api.java"] =
        json!("interface Api { void run(Long id); void run(List<Long> ids); }");
    for (arg, count, status) in [
        ("1L", 1, "ok"),
        ("unknown", 2, "partial"),
        ("null", 2, "partial"),
    ] {
        f["documents"]["Caller.java"] = json!(format!(
            "class Caller {{ Api api; void go(){{ api.run({arg}); }} }}"
        ));
        let p = create_provider("W1", 7, "file:///fixture/", &f["documents"]).unwrap();
        let a = p.query(&f["request"]);
        assert_eq!(a["items"].as_array().unwrap().len(), count);
        assert_eq!(a["status"], status);
        assert_eq!(a["items"][0]["range"]["start"]["character"], 21);
        if count == 2 {
            assert_eq!(a["items"][0]["confidence"], "inferred");
            assert!(a["reason"].is_string());
        }
    }
}
#[test]
fn module_import() {
    let mut f = fixture();
    let docs = json!({
"api/src/main/java/a/Api.java":"package a; public interface Api { void run(); }",
"app/src/main/java/b/Api.java":"package b; public interface Api { void run(); }",
"api/src/test/java/a/Api.java":"package a; public interface Api { void run(); }",
"app/src/main/java/b/Caller.java":"package b; import a.Api;\r\nclass Caller { void go(Api api){ /*\u{1f680}*/ api.run(); } }"});
    let p = create_provider("W1", 7, "file:///fixture/", &docs).unwrap();
    f["request"]["document"]["uri"] = json!("file:///fixture/app/src/main/java/b/Caller.java");
    f["request"]["position"] = json!({"line":1,"character":45});
    let a = p.query(&f["request"]);
    assert_eq!(a["items"].as_array().unwrap().len(), 1);
    assert_eq!(
        a["items"][0]["uri"],
        "file:///fixture/api/src/main/java/a/Api.java"
    );
}
#[test]
fn stale() {
    let mut f = fixture();
    let p = create_provider("W1", 7, "file:///fixture/", &f["documents"]).unwrap();
    f["request"]["revision"] = json!(6);
    let a = p.query(&f["request"]);
    assert_eq!(a["status"], "stale");
    assert_eq!(a["items"], json!([]));
}
#[test]
fn cancel_budget() {
    let f = fixture();
    let p = create_provider("W1", 7, "file:///fixture/", &f["documents"]).unwrap();
    for (cancel, limit, status) in [(true, 100, "cancelled"), (false, 0, "budgetExceeded")] {
        let a = p.query_with(
            &f["request"],
            &std::sync::atomic::AtomicBool::new(cancel),
            limit,
        );
        assert_eq!(a["status"], status);
        assert_eq!(a["items"], json!([]));
    }
}
#[test]
fn sessions() {
    let mut f = fixture();
    let mut p = create_provider("W1", 7, "file:///fixture/", &f["documents"]).unwrap();
    let uri = "file:///fixture/Caller.java";
    p.change("S1", uri, 2, "class Caller {}").unwrap();
    assert!(p.change("S1", uri, 1, "").is_err());
    let r = &mut f["request"];
    assert_eq!(p.query(r)["status"], "stale");
    r["document"]["version"] = json!(2);
    assert_eq!(p.query(r)["items"], json!([]));
    r["sessionId"] = json!("S2");
    r["document"]["version"] = json!(1);
    assert_eq!(p.query(r)["items"][0]["name"], "run");
    p.close("S1", uri);
    r["sessionId"] = json!("S1");
    assert_eq!(p.query(r)["items"][0]["name"], "run");
}
#[test]
fn routes() {
    let f = fixture();
    let p = create_provider("W1", 7, "file:///fixture/", &f["documents"]).unwrap();
    let r = json!({"contract":"H1","requestId":"r2","workspaceId":"W1","revision":7,"sessionId":"S1","operation":"routes","query":"/users"});
    assert_eq!(p.query(&r)["items"], json!([f["routes"][0]]));
}
#[test]
fn controller() {
    let p=create_provider("W1",7,"file:///fixture/",&json!({"C.java":r#"@RequestMapping("/system/user") class C { @PostMapping(path="/list") void list(){} @RequestMapping("/any") void any(){} }"#})).unwrap();
    let r = json!({"contract":"H1","requestId":"r2","workspaceId":"W1","revision":7,"sessionId":"S1","operation":"routes","query":"/system/user"});
    let a = p.query(&r);
    assert_eq!(a["items"][0]["path"], "/system/user/list");
    assert_eq!(a["items"][0]["method"], "POST");
    assert_eq!(a["items"][1]["method"], "ANY");
    assert_eq!(a["items"][1]["confidence"], "inferred");
}
#[test]
fn unsupported() {
    let mut f = fixture();
    let p = create_provider("W1", 7, "file:///fixture/", &f["documents"]).unwrap();
    f["request"]["operation"] = json!("future");
    assert_eq!(p.query(&f["request"])["status"], "unsupported");
    assert!(create_provider("W1", 7, "file:///fixture/", &json!({"../outside.java":""})).is_err());
}
#[test]
fn mybatis() {
    let docs = json!({"Mapper.java":"package a; interface Mapper { void find(); }","Mapper.xml":r#"<mapper namespace="a.Mapper"><select id="find">select 1</select></mapper>"#});
    let p = create_provider("W1", 7, "file:///fixture/", &docs).unwrap();
    let mut r = fixture()["request"].take();
    for (file, col, target, at) in [
        ("Mapper.java", 35, "Mapper.xml", 41),
        ("Mapper.xml", 41, "Mapper.java", 35),
    ] {
        r["document"]["uri"] = json!(format!("file:///fixture/{file}"));
        r["position"]["character"] = json!(col);
        let a = p.query(&r);
        assert_eq!(a["items"][0]["uri"], format!("file:///fixture/{target}"));
        assert_eq!(a["items"][0]["range"]["start"]["character"], at);
    }
}
#[test]
fn symbols() {
    let f = fixture();
    let p = create_provider("W1", 7, "file:///fixture/", &f["documents"]).unwrap();
    let mut r = f["request"].clone();
    r["operation"] = json!("workspaceSymbol");
    r["query"] = json!("run");
    assert_eq!(p.query(&r)["items"].as_array().unwrap().len(), 2);
    r["operation"] = json!("documentSymbol");
    r["query"] = json!("");
    assert_eq!(p.query(&r)["items"][0]["name"], "Caller");
}
#[test]
fn pages() {
    let f = fixture();
    let p = create_provider("W1", 7, "file:///fixture/", &f["documents"]).unwrap();
    let mut r = f["request"].clone();
    r["operation"] = json!("workspaceSymbol");
    r["query"] = json!("run");
    r["limit"] = json!(1);
    let a = p.query(&r);
    assert_eq!(a["items"].as_array().unwrap().len(), 1);
    assert_eq!(a["complete"], true);
    r["cursor"] = a["nextCursor"].clone();
    r["requestId"] = json!("r2");
    let b = p.query(&r);
    assert_eq!(b["items"][0]["uri"], "file:///fixture/Service.java");
    assert!(b["nextCursor"].is_null());
    r["sessionId"] = json!("S2");
    assert_eq!(p.query(&r)["status"], "stale");
}
#[test]
fn maven_visibility() {
    let docs = json!({
"app/pom.xml":"<project><artifactId>app</artifactId><dependencies><dependency><groupId>g</groupId><artifactId>api</artifactId></dependency></dependencies></project>",
"api/pom.xml":"<project><groupId>g</groupId><artifactId>api</artifactId></project>",
"other/pom.xml":"<project><groupId>g</groupId><artifactId>other</artifactId></project>",
"app/src/main/java/Caller.java":fixture()["documents"]["Caller.java"],
"api/src/main/java/Api.java":fixture()["documents"]["Api.java"],
"other/src/main/java/Api.java":fixture()["documents"]["Api.java"]});
    let p = create_provider("W1", 7, "file:///fixture/", &docs).unwrap();
    let mut r = fixture()["request"].take();
    r["document"]["uri"] = json!("file:///fixture/app/src/main/java/Caller.java");
    let a = p.query(&r);
    assert_eq!(a["items"].as_array().unwrap().len(), 1);
    assert_eq!(
        a["items"][0]["uri"],
        "file:///fixture/api/src/main/java/Api.java"
    );
}
#[test]
fn lombok() {
    let mut f = fixture();
    let src = "import lombok.Data; @Data class User { String name; } class C { User user; void go(){ user.getName(); } }";
    let docs = json!({"Caller.java":src});
    let p = create_provider("W1", 7, "file:///fixture/", &docs).unwrap();
    f["request"]["position"]["character"] = json!(src.find("getName").unwrap());
    let a = p.query(&f["request"]);
    assert_eq!(a["items"][0]["name"], "name");
    assert_eq!(a["items"][0]["range"]["start"]["character"], 46);
}
#[test]
fn bean_candidates() {
    let mut f = fixture();
    let src = "class C { @Autowired Api api; }";
    f["documents"]["Caller.java"] = json!(src);
    f["documents"]["Beans.java"] =
        json!("@Service class A implements Api {} @Service class B implements Api {}");
    let p = create_provider("W1", 7, "file:///fixture/", &f["documents"]).unwrap();
    f["request"]["position"]["character"] = json!(src.find("api").unwrap());
    let a = p.query(&f["request"]);
    assert_eq!(a["status"], "partial");
    assert_eq!(a["items"].as_array().unwrap().len(), 2);
    assert_eq!(a["items"][0]["confidence"], "inferred");
}
#[test]
fn type_and_hover() {
    let mut f = fixture();
    let p = create_provider("W1", 7, "file:///fixture/", &f["documents"]).unwrap();
    let r = &mut f["request"];
    r["operation"] = json!("typeDefinition");
    r["position"]["character"] = json!(19);
    assert_eq!(p.query(r)["items"][0]["name"], "Api");
    r["operation"] = json!("hover");
    r["position"]["character"] = json!(39);
    assert_eq!(p.query(r)["items"][0]["text"], "Api.run()");
}
#[test]
fn missing_dependency() {
    let mut f = fixture();
    f["documents"].as_object_mut().unwrap().remove("Api.java");
    let p = create_provider("W1", 7, "file:///fixture/", &f["documents"]).unwrap();
    let a = p.query(&f["request"]);
    assert_eq!(a["status"], "partial");
    assert_eq!(a["items"], json!([]));
    assert!(a["reason"].is_string());
}
#[test]
fn out_of_scope() {
    let mut f = fixture();
    let p = create_provider("W1", 7, "file:///fixture/", &f["documents"]).unwrap();
    let r = &mut f["request"];
    r["document"]["uri"] = json!("file:///another/Caller.java");
    assert_eq!(p.query(r)["status"], "error");
    r["operation"] = json!("routes");
    r["query"] = json!("");
    r.as_object_mut().unwrap().remove("document");
    assert_eq!(
        p.query_with(r, &std::sync::atomic::AtomicBool::new(false), 0)["status"],
        "budgetExceeded"
    );
}
#[test]
fn chain() {
    let mut f = fixture();
    let src = "class Caller { Factory factory; void f() { factory.get().run(); } } class Factory { Api get(){return null;} }";
    f["documents"]["Caller.java"] = json!(src);
    let p = create_provider("W1", 7, "file:///fixture/", &f["documents"]).unwrap();
    f["request"]["position"]["character"] = json!(src.find("run").unwrap());
    assert_eq!(p.query(&f["request"]), f["response"]);
}
#[test]
fn inheritance() {
    let mut f = fixture();
    let src = "class Caller extends Base { void f(){ run(); } } class Base { void run(){} }";
    f["documents"]["Caller.java"] = json!(src);
    let p = create_provider("W1", 7, "file:///fixture/", &f["documents"]).unwrap();
    f["request"]["position"]["character"] = json!(src.find("run").unwrap());
    assert_eq!(
        p.query(&f["request"])["items"][0]["range"]["start"]["character"],
        src.rfind("run").unwrap()
    );
}
#[test]
fn stream_snapshot() {
    let f = fixture();
    let files = f["documents"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(name, src)| Ok((name.clone(), src.as_str().unwrap().to_owned())));
    let p = hyper_java_lsp::from_sources("W1", 7, "file:///fixture/", files).unwrap();
    assert_eq!(p.query(&f["request"]), f["response"]);
}
#[test]
fn mapper_doctype() {
    let mut f = fixture();
    let docs = json!({"Caller.java":"interface Api { void run(); }","Api.xml":r#"<?xml version="1.0"?><!DOCTYPE mapper PUBLIC "-//mybatis.org//DTD Mapper 3.0//EN" "https://mybatis.org/dtd/mybatis-3-mapper.dtd"><mapper namespace="Api"><select id="run"/></mapper>"#});
    let p = create_provider("W1", 7, "file:///fixture/", &docs).unwrap();
    f["request"]["position"]["character"] = json!(21);
    assert_eq!(p.query(&f["request"])["items"][0]["kind"], "statement");
}
#[test]
fn subtype_argument_definition() {
    let mut f = fixture();
    let caller = "package p; class Caller { private Api real; void call() { Impl request = new Impl(); real.refreshQueues(request); } }";
    f["request"]["position"] = json!({"line":0,"character":91});
    for (parents, methods, n) in [
        ("extends Request", "void refreshQueues(Request request);", 1),
        (
            "extends Mid",
            "void refreshQueues(Request request); void refreshQueues(Mid request); <Mid> void other();",
            1,
        ),
        (
            "implements Left, Right",
            "void refreshQueues(Left request); void refreshQueues(Right request);",
            2,
        ),
        (
            "extends Child implements Left { <Child> void other(){} } //",
            "void refreshQueues(Left request); void refreshQueues(Child request);",
            1,
        ),
        ("implements Left", "void refreshQueues(Right request);", 0),
    ] {
        f["documents"] = json!({"Caller.java":caller,"Api.java":format!("package p; public interface Api {{ {methods} }}"),"Request.java":"package p; public class Request {}","Impl.java":format!("package p; public class Impl {parents} {{}}")});
        if parents != "extends Request" {
            f["documents"]["Types.java"] = json!(
                "package p; class Mid extends Request {} interface Left{} interface Right{} class Child implements Left {}"
            );
        }
        let p = create_provider("W1", 7, "file:///fixture/", &f["documents"]).unwrap();
        let page = p.query(&f["request"]);
        assert_eq!(page["items"].as_array().unwrap().len(), n, "{page}");
        if n == 1 {
            assert_eq!(page["items"][0]["confidence"], "exact", "{page}");
            assert_eq!(
                page["items"][0]["range"]["start"]["character"],
                f["documents"]["Api.java"]
                    .as_str()
                    .unwrap()
                    .rfind("refreshQueues")
                    .unwrap()
            );
        } else {
            assert_eq!(page["status"], "partial", "{page}");
        }
    }
}

#[test]
fn masked_type_parameter_is_not_a_package_subclass() {
    let mut f = fixture();
    let caller = "package p; class Caller<T> { Api real; void call(T request) { real.refreshQueues(request); } }";
    f["request"]["position"] = json!({"line":0,"character":caller.find("refreshQueues").unwrap()});
    f["documents"] = json!({"Caller.java":caller,"Api.java":"package p; interface Api { void refreshQueues(Request request); }","Request.java":"package p; class Request {}","T.java":"package p; class T extends Request {}"});
    let page = create_provider("W1", 7, "file:///fixture/", &f["documents"])
        .unwrap()
        .query(&f["request"]);
    assert_eq!(page["status"], "partial", "{page}");
    assert!(page["items"].as_array().unwrap().is_empty());
}
