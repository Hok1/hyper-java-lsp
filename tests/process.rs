use serde_json::{Value, json};
use std::process::Command;
const BIN: &str = env!("CARGO_BIN_EXE_hyper-java-lsp");
fn root() -> url::Url {
    url::Url::from_directory_path(std::fs::canonicalize("tests/sample").unwrap()).unwrap()
}
fn request() -> Value {
    let mut r =
        serde_json::from_str::<Value>(include_str!("../docs/fixtures.json")).unwrap()["request"]
            .take();
    r["document"]["uri"] = json!(
        root()
            .join("app/src/main/java/Caller.java")
            .unwrap()
            .as_str()
    );
    r
}
#[test]
fn cli() {
    let path = std::env::temp_dir().join(format!("hyper-java-{}.json", std::process::id()));
    std::fs::write(&path, request().to_string()).unwrap();
    let out = Command::new(BIN)
        .args(["query", "--root", "tests/sample", "--request"])
        .arg(&path)
        .arg("--json")
        .output()
        .unwrap();
    std::fs::remove_file(path).unwrap();
    assert!(out.status.success(), "{:?}", out);
    let a: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        a["items"][0]["uri"],
        root().join("api/src/main/java/Api.java").unwrap().as_str()
    );
    assert_eq!(a["items"].as_array().unwrap().len(), 1);
    assert_eq!(
        a["items"][0]["range"],
        json!({"start":{"line":0,"character":21},"end":{"line":0,"character":24}})
    );
    assert_eq!(a["items"][0]["confidence"], "exact");
    assert_eq!(a["status"], "ok");
    assert_eq!(a["complete"], true);
    assert!(a["nextCursor"].is_null());
}
#[test]
fn index() {
    let out = Command::new(BIN)
        .args(["index", "--root", "tests/sample", "--json"])
        .output()
        .unwrap();
    assert!(out.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&out.stdout).unwrap()["files"],
        3
    );
    let v = Command::new(BIN).arg("--version").output().unwrap();
    assert!(v.status.success());
    assert!(
        String::from_utf8(v.stdout)
            .unwrap()
            .contains(env!("CARGO_PKG_VERSION"))
    );
}
#[test]
fn stdio() {
    let a = session("definition", None);
    assert_eq!(
        a[0]["uri"],
        root().join("api/src/main/java/Api.java").unwrap().as_str()
    );
    assert_eq!(a.as_array().unwrap().len(), 1);
    assert_eq!(
        a[0]["range"],
        json!({"start":{"line":0,"character":21},"end":{"line":0,"character":24}})
    );
}
#[test]
fn stdio_overlay() {
    assert_eq!(
        session("definition", Some("class Caller {}".into())),
        json!([])
    );
}
#[test]
fn all_references() {
    let src = format!(
        "class Caller {{ Api api; void go(){{ {} }} }}",
        "api.run(); ".repeat(55)
    );
    assert_eq!(
        session("references", Some(src)).as_array().unwrap().len(),
        55
    );
}
#[test]
fn stdio_references_keep_the_tail_across_ten_thousand_locations() {
    let first = "class Caller { Api api; void go(){ api.run();";
    let src = format!("{first}{} }} }}", "\napi.run();".repeat(10_000));
    let result = session("references", Some(src));
    let locations = result
        .as_array()
        .expect("expected a complete location array");
    assert_eq!(locations.len(), 10_001);
    let uri = root().join("app/src/main/java/Caller.java").unwrap();
    for (line, item) in locations.iter().enumerate() {
        let col = if line == 0 {
            first.find("run").unwrap()
        } else {
            4
        };
        assert_eq!(item["uri"], uri.as_str());
        assert_eq!(
            item["range"],
            json!({"start":{"line":line,"character":col},"end":{"line":line,"character":col+3}})
        );
    }
}
fn session(op: &str, text: Option<String>) -> Value {
    use std::{io::Write, process::Stdio};
    let mut child = Command::new(BIN)
        .arg("--stdio")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let r = request();
    let mut messages = vec![
        json!({"id":1,"method":"initialize","params":{"rootUri":root().as_str()}}),
        json!({"method":"initialized"}),
    ];
    if let Some(text) = text {
        messages.push(json!({"method":"textDocument/didOpen","params":{"textDocument":{"uri":r["document"]["uri"],"version":3,"text":text}}}));
    }
    messages.extend([json!({"id":2,"method":format!("textDocument/{op}"),"params":{"textDocument":r["document"],"position":r["position"],"context":{"includeDeclaration":false}}}),json!({"id":3,"method":"shutdown"}),json!({"method":"exit"})]);
    for mut msg in messages {
        msg["jsonrpc"] = json!("2.0");
        let body = msg.to_string();
        write!(input, "Content-Length: {}\r\n\r\n{}", body.len(), body).unwrap();
    }
    drop(input);
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    let mut s = std::str::from_utf8(&out.stdout).unwrap();
    let mut result = Value::Null;
    for id in 1..=3 {
        let (head, rest) = s.split_once("\r\n\r\n").unwrap();
        let n = head
            .strip_prefix("Content-Length: ")
            .unwrap()
            .parse()
            .unwrap();
        let (body, tail) = rest.split_at(n);
        s = tail;
        let a: Value = serde_json::from_str(body).unwrap();
        assert_eq!(a["id"], id);
        if id == 2 {
            result = a["result"].clone();
        }
    }
    assert!(s.is_empty());
    result
}
#[test]
fn invalid_query() {
    let path = std::env::temp_dir().join(format!("bad-java-{}.json", std::process::id()));
    let mut r = request();
    r["document"]["uri"] = json!("file:///other/Caller.java");
    std::fs::write(&path, r.to_string()).unwrap();
    let out = Command::new(BIN)
        .args(["query", "--root", "tests/sample", "--request"])
        .arg(&path)
        .arg("--json")
        .output()
        .unwrap();
    std::fs::remove_file(path).unwrap();
    assert!(!out.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&out.stdout).unwrap()["status"],
        "error"
    );
}
#[test]
fn oversized() {
    let dir = std::env::temp_dir().join(format!("oversized-java-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("Large.java");
    std::fs::File::create(&path)
        .unwrap()
        .set_len(2 * 1024 * 1024 + 1)
        .unwrap();
    let out = Command::new(BIN)
        .args(["index", "--root"])
        .arg(&dir)
        .arg("--json")
        .output()
        .unwrap();
    std::fs::remove_file(path).unwrap();
    std::fs::remove_dir(dir).unwrap();
    assert!(!out.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&out.stderr).unwrap()["status"],
        "budgetExceeded"
    );
}
#[test]
fn saved_source() {
    use std::{
        io::{BufRead, BufReader, Read, Write},
        process::Stdio,
    };
    let dir = std::env::temp_dir().join(format!("saved-java-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let base = url::Url::from_directory_path(dir.canonicalize().unwrap()).unwrap();
    let file = dir.join("Api.java");
    std::fs::write(&file, "interface Api { void old(); }").unwrap();
    let mid = dir.join("Mid.java");
    let impl_path = dir.join("Z.java");
    let mid_uri = base.join("Mid.java").unwrap().to_string();
    let parent = "interface Mid extends Api {}";
    std::fs::write(&mid, parent).unwrap();
    std::fs::write(&impl_path, "class Z implements Mid {public void next(){}}").unwrap();
    let caller = dir.join("Caller.java");
    let caller_uri = base.join("Caller.java").unwrap().to_string();
    let body = "class Caller { Api a; void f(){ a.next(); } }";
    std::fs::write(&caller, body).unwrap();
    let uri = base.join("Api.java").unwrap().to_string();
    let mut child = Command::new(BIN)
        .arg("--stdio")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut out = BufReader::new(child.stdout.take().unwrap());
    let mut send = |mut msg: Value| {
        msg["jsonrpc"] = json!("2.0");
        let body = msg.to_string();
        write!(input, "Content-Length: {}\r\n\r\n{}", body.len(), body).unwrap();
    };
    let mut read = || -> Value {
        let mut line = String::new();
        out.read_line(&mut line).unwrap();
        let n = line
            .trim()
            .strip_prefix("Content-Length: ")
            .unwrap()
            .parse()
            .unwrap();
        out.read_line(&mut line).unwrap();
        let mut bytes = vec![0; n];
        out.read_exact(&mut bytes).unwrap();
        serde_json::from_slice(&bytes).unwrap()
    };
    send(json!({"id":1,"method":"initialize","params":{"rootUri":base.as_str()}}));
    assert_eq!(read()["id"], 1);
    send(json!({"method":"initialized"}));
    send(
        json!({"method":"textDocument/didOpen","params":{"textDocument":{"uri":uri,"version":2,"text":"interface Api { void saved(); }"}}}),
    );
    std::fs::write(&file, "interface Api { void saved(); }").unwrap();
    send(json!({"method":"textDocument/didSave","params":{"textDocument":{"uri":uri}}}));
    send(json!({"method":"textDocument/didClose","params":{"textDocument":{"uri":uri}}}));
    send(
        json!({"id":2,"method":"textDocument/definition","params":{"textDocument":{"uri":uri},"position":{"line":0,"character":25}}}),
    );
    let a = read();
    // A UTF-8 scalar crosses both the old file boundary and the read chunk.
    let padding = format!("/*{}\u{1f600}*/\r\n", "x".repeat(2 * 1024 * 1024 - 3));
    let probe = |id, col| json!({"id":id,"method":"textDocument/definition","params":{"textDocument":{"uri":uri},"position":{"line":1,"character":col}}});
    for (id, decl, start) in [(4, "void newer();", 21), (5, "void  next();", 22)] {
        let source = format!("{padding}interface Api {{ {decl} }}");
        std::fs::write(&file, source).unwrap();
        send(json!({"method":"textDocument/didSave","params":{"textDocument":{"uri":uri}}}));
        send(probe(id, 25));
        let page = read();
        assert_eq!(page["result"][0]["range"]["start"]["line"], 1, "{page}");
        assert_eq!(
            page["result"][0]["range"]["start"]["character"], start,
            "{page}"
        );
        assert_eq!(page["result"][0]["range"]["end"]["character"], 26, "{page}");
    }
    let call = |id| json!({"method":"textDocument/definition","id":id,"params":{"textDocument":{"uri":caller_uri},"position":{"line":0,"character":body.find("next").unwrap()}}});
    send(call(9));
    assert_eq!(read()["result"][0]["uri"], uri);
    let implementation = |id| json!({"id":id,"method":"textDocument/implementation","params":{"textDocument":{"uri":uri},"position":{"line":1,"character":25}}});
    send(implementation(20));
    assert_eq!(
        read()["result"][0]["uri"],
        base.join("Z.java").unwrap().as_str()
    );
    std::fs::remove_file(&mid).unwrap();
    send(json!({"method":"textDocument/didSave","params":{"textDocument":{"uri":mid_uri}}}));
    send(implementation(21));
    assert_eq!(read()["error"]["code"], -32801);
    send(
        json!({"method":"textDocument/didOpen","params":{"textDocument":{"uri":mid_uri,"version":4,"text":parent}}}),
    );
    send(
        json!({"method":"textDocument/didChange","params":{"textDocument":{"uri":mid_uri,"version":3},"contentChanges":[{"text":"interface Mid {}"}]}}),
    );
    send(implementation(22));
    assert_eq!(
        read()["result"][0]["uri"],
        base.join("Z.java").unwrap().as_str()
    );
    send(
        json!({"method":"textDocument/didChange","params":{"textDocument":{"uri":mid_uri,"version":5},"contentChanges":[{"text":"interface Mid {}"}]}}),
    );
    send(implementation(24));
    assert_eq!(read()["result"], json!([]));
    send(json!({"method":"textDocument/didClose","params":{"textDocument":{"uri":mid_uri}}}));
    send(implementation(23));
    assert_eq!(read()["error"]["code"], -32801);
    std::fs::write(&mid, parent).unwrap();
    send(json!({"method":"textDocument/didSave","params":{"textDocument":{"uri":mid_uri}}}));
    for id in [6, 7] {
        if id == 6 {
            let mut invalid = format!("{padding}interface Api {{ void newer(); }}").into_bytes();
            invalid.push(0xff);
            std::fs::write(&file, invalid).unwrap();
        } else {
            std::fs::remove_file(&file).unwrap();
        }
        send(json!({"method":"textDocument/didSave","params":{"textDocument":{"uri":uri}}}));
        send(probe(id, 25));
        let page = read();
        assert_eq!(page["error"]["code"], -32801, "{page}");
        send(call(id + 10));
        assert_eq!(read()["error"]["code"], -32801);
        assert!(page.get("result").is_none());
    }
    std::fs::write(&file, "// restored\ninterface Api { void valid(); }").unwrap();
    send(json!({"method":"textDocument/didSave","params":{"textDocument":{"uri":uri}}}));
    send(probe(8, 25));
    assert_eq!(read()["result"][0]["range"]["start"]["character"], 21);
    send(json!({"id":3,"method":"shutdown"}));
    assert_eq!(read()["id"], 3);
    send(json!({"method":"exit"}));
    assert!(child.wait().unwrap().success());
    std::fs::remove_file(file).unwrap();
    std::fs::remove_file(mid).unwrap();
    std::fs::remove_file(impl_path).unwrap();
    std::fs::remove_file(caller).unwrap();
    std::fs::remove_dir(dir).unwrap();
    assert_eq!(a["result"][0]["range"]["end"]["character"], 26);
}
#[test]
fn config_cli() {
    let dir = std::env::temp_dir().join(format!("config-java-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let source = dir.join("C.java");
    let yaml = dir.join("application.yml");
    let request = dir.join("request.json");
    std::fs::write(
        &source,
        r#"class C { @Value("${mail.key}") String token; }"#,
    )
    .unwrap();
    std::fs::write(&yaml, "mail:\n  key: never-export").unwrap();
    let mut r = self::request();
    r["document"]["uri"] = json!(
        url::Url::from_file_path(source.canonicalize().unwrap())
            .unwrap()
            .as_str()
    );
    r["position"]["character"] = json!(21);
    std::fs::write(&request, r.to_string()).unwrap();
    let out = Command::new(BIN)
        .args(["query", "--root"])
        .arg(&dir)
        .arg("--request")
        .arg(&request)
        .arg("--json")
        .output()
        .unwrap();
    for f in [source, yaml, request] {
        std::fs::remove_file(f).unwrap()
    }
    std::fs::remove_dir(dir).unwrap();
    let a: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(
        a["items"][0]["uri"]
            .as_str()
            .unwrap_or("")
            .ends_with("application.yml"),
        "{a}"
    );
    assert!(!a.to_string().contains("never-export"));
}
