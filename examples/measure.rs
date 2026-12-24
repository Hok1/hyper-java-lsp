use hyper_java_lsp::create_provider;
use serde_json::{Value, json};
use std::time::Instant;
fn main() {
    let f: Value = serde_json::from_str(include_str!("../docs/fixtures.json")).unwrap();
    let mut docs = f["documents"].clone();
    let n = std::env::args()
        .nth(1)
        .unwrap_or("1000".into())
        .parse::<usize>()
        .unwrap();
    for i in 4..n {
        docs[format!("C{i}.java")] = json!(format!(
            "package sample; class C{i} {{ int value; int get(){{return value;}} }}"
        ))
    }
    let t = Instant::now();
    let mut p = create_provider("W1", 7, "file:///fixture/", &docs).unwrap();
    let cold = t.elapsed();
    drop(docs);
    let mut times = vec![];
    let mut r = f["request"].clone();
    for i in 0..100 {
        r["requestId"] = json!(i);
        let t = Instant::now();
        let a = p.query(&r);
        times.push(t.elapsed().as_micros());
        assert_eq!(a["items"], f["response"]["items"]);
    }
    times.sort_unstable();
    let t = Instant::now();
    p.change(
        "S1",
        "file:///fixture/Api.java",
        2,
        "\ninterface Api { void run(); }",
    )
    .unwrap();
    let change = t.elapsed();
    assert_eq!(p.query(&r)["items"][0]["range"]["start"]["line"], 1);
    println!(
        "{}",
        json!({"javaFiles":n,"coldUs":cold.as_micros(),"definitionP95Us":times[94],"overlayUs":change.as_micros(),"samplesUs":times})
    );
}
