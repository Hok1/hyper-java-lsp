use hyper_java_lsp::JavaProvider;
use hyper_lsp_core::{
    Cancellation, Change, Document, HostServices, LanguageProvider, MemoryHost, Operation, Request,
    collect,
};
use serde_json::{Value, json};
use std::sync::Arc;
use std::{fs, path::Path, time::Instant};
fn main() {
    let root = std::env::args_os().nth(1).expect("extracted source root");
    let root = Path::new(&root).canonicalize().unwrap();
    let project = std::env::args().nth(2).unwrap();
    let cases: Value = serde_json::from_str(include_str!("../tests/real.json")).unwrap();
    let cases = cases[&project].as_array().expect("unknown project");
    let mut dirs = vec![root.clone()];
    let mut files = vec![];
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(dir).unwrap() {
            let e = entry.unwrap();
            let p = e.path();
            let ty = e.file_type().unwrap();
            if ty.is_symlink() || !p.canonicalize().unwrap().starts_with(&root) {
                continue;
            }
            if ty.is_dir() {
                dirs.push(p)
            } else if ty.is_file()
                && (matches!(p.extension().and_then(|s| s.to_str()), Some("java" | "xml"))
                    || hyper_java_lsp::is_application_config(
                        e.file_name().to_str().unwrap_or_default(),
                    ))
            {
                files.push(
                    p.strip_prefix(&root)
                        .unwrap()
                        .to_str()
                        .unwrap()
                        .replace('\\', "/"),
                );
            }
        }
    }
    files.sort();
    let resolve = |name: &str| {
        let found: Vec<_> = files
            .iter()
            .filter(|f| f.ends_with(&format!("/{name}")))
            .collect();
        assert_eq!(found.len(), 1, "{name}");
        found[0].as_str()
    };
    let t = Instant::now();
    let base = files
        .iter()
        .map(|f| {
            (
                format!("file:///real/{f}"),
                Arc::from(fs::read_to_string(root.join(f)).unwrap()),
            )
        })
        .collect();
    let lease = 32_000_000;
    let host = Arc::new(MemoryHost::new("file:///real/", lease, 1, base));
    let p = JavaProvider::new("W", host.clone());
    let h = p.attach("W", Value::Null, lease).unwrap();
    let c = Cancellation::default();
    let query = |value: &Value| {
        let r: Request = serde_json::from_value(value.clone()).unwrap();
        if r.operation == Operation::Routes {
            let facts = p.routes(&h, &r, &c).unwrap();
            json!({"status":"ok","complete":true,"items":facts,"nextCursor":null})
        } else {
            let page = collect(&p, &h, &r, &c);
            let direct = page.direct(&r).is_some();
            let mut record = serde_json::to_value(page).unwrap();
            // Local benchmark observation, never serialized by the provider.
            record["benchmarkDirect"] = json!(direct);
            record
        }
    };
    let warm = query(
        &json!({"contract":"H1","workspaceId":"W","revision":1,"sessionId":"S","requestId":"build","operation":"workspaceSymbol","query":"__no_such_java_symbol__"}),
    );
    assert_eq!(warm["status"], "ok");
    let index = t.elapsed().as_micros();
    let mut rows = vec![];
    let mut times = vec![];
    let mut by_operation = std::collections::BTreeMap::<&str, Vec<u128>>::new();
    for c in cases {
        let op = c[0].as_str().unwrap();
        let name = c[1].as_str().unwrap();
        let at = |file: &str, n: usize, name: &str| {
            let path = resolve(file);
            let text = fs::read_to_string(root.join(path)).unwrap();
            let line = text.lines().nth(n - 1).unwrap();
            let start = line
                .find(name)
                .unwrap_or_else(|| panic!("{file}:{n} expected {name}"));
            (
                format!("file:///real/{path}"),
                json!({"line":n-1,"character":line[..start].encode_utf16().count()}),
            )
        };
        let (src, pos) = at(
            c[2].as_str().unwrap(),
            c[3].as_u64().unwrap() as usize,
            name,
        );
        let (dst, start) = at(
            c[4].as_str().unwrap(),
            c[5].as_u64().unwrap() as usize,
            name,
        );
        let end = json!({"line":start["line"],"character":start["character"].as_u64().unwrap()+name.encode_utf16().count() as u64});
        let mut r = json!({"contract":"H1","workspaceId":"W","revision":1,"sessionId":"S","operation":op,"document":{"uri":src,"version":1},"position":pos,"query":name});
        if op == "routes" {
            r["query"] = c[6].clone()
        }
        if op == "references" {
            r["includeDeclaration"] = json!(false)
        }
        if project == "mall" && op == "definition" && name == "listAllBrand" {
            let text = fs::read_to_string(root.join(resolve("PmsBrandService.java"))).unwrap();
            p.apply(
                &h,
                &[Change::Edit {
                    session: "S".into(),
                    document: Document {
                        uri: dst.clone(),
                        version: 2,
                    },
                    text: format!("\n\n\n\n\n{text}").into(),
                }],
            )
            .unwrap();
            r["requestId"] = json!("shift");
            assert_eq!(query(&r)["items"][0]["range"]["start"]["line"], 21);
            r["sessionId"] = json!("clean");
            r["requestId"] = json!("clean");
            assert_eq!(query(&r)["items"][0]["range"]["start"]["line"], 16);
            p.apply(
                &h,
                &[Change::Close {
                    session: "S".into(),
                    uri: dst.clone(),
                }],
            )
            .unwrap();
            r["sessionId"] = json!("S");
        }
        let mut a = Value::Null;
        for _ in 0..10 {
            r["requestId"] = json!(times.len().to_string());
            let t = Instant::now();
            let page = query(&r);
            let elapsed = t.elapsed().as_micros();
            times.push(elapsed);
            by_operation.entry(op).or_default().push(elapsed);
            if !a.is_null() {
                assert_eq!(a["items"], page["items"]);
                assert_eq!(a["status"], page["status"]);
                assert_eq!(a["benchmarkDirect"], page["benchmarkDirect"]);
            }
            a = page;
        }
        let items = a["items"].as_array().unwrap();
        let correct = |v: &Value| {
            v["uri"] == dst
                && v["range"]["start"] == start
                && v["range"]["end"] == end
                && (op != "routes"
                    || v["path"] == c[6] && v["method"] == c[7] && v["direction"] == "definition")
        };
        let outcome = if let Some(other) = c[8].as_array() {
            let fragment = other[2].as_str().unwrap();
            let (uri, start) = at(
                other[0].as_str().unwrap(),
                other[1].as_u64().unwrap() as usize,
                fragment,
            );
            let end = json!({"line":start["line"],"character":start["character"].as_u64().unwrap()+fragment.encode_utf16().count() as u64});
            if a["complete"] == true
                && a["status"] == "ok"
                && items.iter().all(|v| v["confidence"] == "exact")
                && items.len() == 2
                && items.iter().any(correct)
                && items.iter().any(|v| {
                    v["uri"] == uri
                        && v["range"]["start"] == start
                        && v["range"]["end"] == end
                        && (op != "routes" || v["method"] == c[7] && v["path"] == c[6])
                        && v["confidence"] == "exact"
                })
                && a["nextCursor"].is_null()
            {
                "expectedMultiple"
            } else {
                "wrongSet"
            }
        } else if items.is_empty() {
            "missing"
        } else if items.len() == 1
            && a["status"] == "ok"
            && a["complete"] == true
            && items[0]["confidence"] == "exact"
            && a["nextCursor"].is_null()
        {
            if correct(&items[0]) { "hit" } else { "wrong" }
        } else if items.iter().any(correct) {
            "candidate"
        } else {
            "badCandidate"
        };
        if op != "routes" {
            assert_eq!(
                a["benchmarkDirect"],
                outcome == "hit",
                "Core direct classification for {c}"
            );
        }
        rows.push(json!({"case":c,"outcome":outcome,"items":items,"coreDirect":a["benchmarkDirect"],"complete":a["complete"],"status":a["status"]}));
    }
    let p95 = by_operation
        .into_iter()
        .map(|(op, mut samples)| {
            samples.sort_unstable();
            (op, samples[(samples.len() * 95).div_ceil(100) - 1])
        })
        .collect::<std::collections::BTreeMap<_, _>>();
    p.release(&h, None, "benchmark complete");
    assert!(host.reserve(lease).is_ok());
    println!(
        "{}",
        json!({"leaseBytes":lease,"project":project,"files":files.len(),"p95Us":p95,"readIndexUs":index,"queryUs":times,"rows":rows})
    );
    if rows
        .iter()
        .any(|v| v["outcome"] != "hit" && v["outcome"] != "expectedMultiple")
    {
        std::process::exit(1)
    }
}
