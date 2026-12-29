//! Staged file-local workspace symbols. No production analysis or marker yet.
use super::*;

fn pack(_uri: &str, _unit: &Unit, _c: &Cancellation) -> Result<Vec<u8>> {
    Ok(vec![])
}
fn unpack(_uri: &str, _block: &[u8], _c: &Cancellation) -> Result<Unit> {
    Ok(Unit::default())
}

fn source(parser: &mut Parser, uri: &str, text: &str) -> Unit {
    if uri.ends_with("/pom.xml") {
        Unit::default()
    } else if config::supported(uri) {
        config::parse(uri, text)
    } else if uri.ends_with(".xml") {
        mapper(text)
    } else {
        parse(parser, text)
    }
}

fn request(query: &str, limit: usize) -> Request {
    serde_json::from_value(serde_json::json!({"contract":"H1","workspaceId":"W","sessionId":"S","revision":1,"operation":"workspaceSymbol","query":query,"limit":limit,"requestId":"symbols"})).unwrap()
}

#[test]
fn symbol_pages_preserve_mixed_inventory() {
    let mut parser = Parser::new();
    parser
        .set_language(&tree_sitter_java::LANGUAGE.into())
        .unwrap();
    let c = Cancellation::default();
    let many = (0..307)
        .map(|i| format!("void run{i}(){{}}"))
        .collect::<String>();
    let files = [
        (
            "file:///a/F.java",
            "class F { /* 😀 */ void ΟΣ(){} void run() { onlyCall(); } void run(int x){} }",
        ),
        ("file:///b/F.java", "class F { void run() {} }"),
        (
            "file:///c/Map.xml",
            r#"<mapper namespace="p.M"><select id="findA">x</select><select id="findB">y</select></mapper>"#,
        ),
        ("file:///d/application.properties", "server.my-port=1"),
        ("file:///d/pom.xml", "<project/>"),
        ("file:///e/F.java", &format!("class E {{ {many} }}")),
        ("file:///z/Broken.java", "class Broken { void x("),
    ];
    for (query, limit) in [
        ("", 100),
        ("RUN", 150),
        ("ος", 100),
        ("find", 1),
        ("myport", 1),
        ("onlyCall", 1),
    ] {
        let mut r = request(query, limit);
        let mut total = 0;
        loop {
            let mut original = SymbolPage::new(&r, 7).unwrap();
            let mut projected = SymbolPage::new(&r, 7).unwrap();
            for (uri, text) in files {
                let unit = source(&mut parser, uri, text);
                let bytes = pack(uri, &unit, &c).unwrap();
                original.consume(uri, unit, &c).unwrap();
                projected
                    .consume(uri, unpack(uri, &bytes, &c).unwrap(), &c)
                    .unwrap();
            }
            let expected = original.finish(&r);
            let got = projected.finish(&r);
            assert_eq!(got.items.len(), expected.items.len(), "{query:?}");
            assert_eq!(
                serde_json::to_value(got).unwrap(),
                serde_json::to_value(&expected).unwrap()
            );
            assert!(!expected.complete);
            total += expected.items.len();
            r.cursor = expected.next_cursor;
            if r.cursor.is_none() {
                break;
            }
        }
        match query {
            "RUN" => assert_eq!(total, 310),
            "ος" | "myport" => assert_eq!(total, 1),
            "onlyCall" => assert_eq!(total, 0),
            "find" => assert_eq!(total, 2),
            _ => assert!(total > 310),
        }
    }
}
