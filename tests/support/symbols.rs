//! Staged file-local workspace symbols. No production analysis or marker yet.
use super::*;

// URI, saved digest and transaction identity belong to Core. Records in
// this block follow Unit order. Lengths and coordinates are independent:
// e.g. normalized configuration keys are shorter than their source spans.
const KINDS: &[&str] = &[
    "class",
    "interface",
    "record",
    "enum",
    "field",
    "parameter",
    "constructor",
    "method",
    "type",
    "property",
    "sql",
    "statement",
    "resultMap",
];
fn role(uri: &str) -> Result<u8> {
    if uri.ends_with(".java") {
        Ok(b'J')
    } else if uri.ends_with("/pom.xml") {
        Ok(b'P')
    } else if uri.ends_with(".xml") {
        Ok(b'M')
    } else if config::supported(uri) {
        Ok(b'C')
    } else {
        Err(Error::Invalid)
    }
}
fn number(buf: &mut Vec<u8>, value: usize) -> Result<()> {
    buf.extend(
        u32::try_from(value)
            .map_err(|_| Error::Invalid)?
            .to_le_bytes(),
    );
    Ok(())
}
fn string(buf: &mut Vec<u8>, value: &str) -> Result<()> {
    number(buf, value.len())?;
    buf.extend(value.as_bytes());
    Ok(())
}
fn pack(uri: &str, unit: &Unit, c: &Cancellation) -> Result<Vec<u8>> {
    if c.cancelled() {
        return Err(Error::Cancelled);
    }
    let tag = role(uri)?;
    if tag == b'P' && (!unit.sites.is_empty() || unit.syntax_gap) {
        return Err(Error::Invalid);
    }
    let mut buf = vec![b'S', 1, tag, u8::from(unit.syntax_gap)];
    number(&mut buf, unit.sites.iter().filter(|s| !s.call).count())?;
    let mut owner = "";
    for s in &unit.sites {
        if c.cancelled() {
            return Err(Error::Cancelled);
        }
        if s.call {
            continue;
        }
        let kind = KINDS
            .iter()
            .position(|&k| k == s.kind)
            .ok_or(Error::Invalid)?;
        let changed = s.owner.as_ref() != owner;
        buf.push(u8::try_from(kind).map_err(|_| Error::Invalid)? | if changed { 128 } else { 0 });
        if changed {
            owner = &s.owner;
            string(&mut buf, owner)?;
        }
        string(&mut buf, &s.name)?;
        for n in [s.line, s.col, s.end] {
            buf.extend(n.to_le_bytes());
        }
    }
    Ok(buf)
}

struct Input<'a>(&'a [u8]);
impl<'a> Input<'a> {
    fn take(&mut self, len: usize) -> Result<&'a [u8]> {
        let (head, rest) = self.0.split_at_checked(len).ok_or(Error::Invalid)?;
        self.0 = rest;
        Ok(head)
    }
    fn num(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(
            self.take(4)?.try_into().map_err(|_| Error::Invalid)?,
        ))
    }
    fn string(&mut self) -> Result<&'a str> {
        let len = self.num()? as usize;
        std::str::from_utf8(self.take(len)?).map_err(|_| Error::Invalid)
    }
}

#[derive(Debug, PartialEq)]
struct Row<'a> {
    kind: &'static str,
    name: &'a str,
    owner: &'a str,
    line: u32,
    col: u32,
    end: u32,
}
impl Row<'_> {
    fn site(&self) -> crate::Site {
        crate::Site {
            kind: self.kind,
            name: self.name.into(),
            owner: self.owner.into(),
            line: self.line,
            col: self.col,
            end: self.end,
            call: false,
            args: Box::default(),
        }
    }
}
// Only staged output is valid, and only after both this scan and the host
// visit succeed. No allocation proportional to a count in the payload.
fn scan(
    uri: &str,
    bytes: &[u8],
    c: &Cancellation,
    mut visit: impl FnMut(Row<'_>) -> Result<()>,
) -> Result<bool> {
    if c.cancelled() {
        return Err(Error::Cancelled);
    }
    let mut input = Input(bytes);
    let tag = role(uri)?;
    if input.take(3)? != [b'S', 1, tag] {
        return Err(Error::Invalid);
    }
    let gap = match input.take(1)?[0] {
        0 => false,
        1 => true,
        _ => return Err(Error::Invalid),
    };
    let count = input.num()?;
    if tag == b'P' && (count != 0 || gap) {
        return Err(Error::Invalid);
    }
    let mut owner = "";
    for _ in 0..count {
        if c.cancelled() {
            return Err(Error::Cancelled);
        }
        let code = input.take(1)?[0];
        let kind = *KINDS.get((code & 127) as usize).ok_or(Error::Invalid)?;
        if code & 128 != 0 {
            owner = input.string()?;
        }
        let name = input.string()?;
        let (line, col, end) = (input.num()?, input.num()?, input.num()?);
        if col > end {
            return Err(Error::Invalid);
        }
        visit(Row {
            kind,
            name,
            owner,
            line,
            col,
            end,
        })?;
    }
    if !input.0.is_empty() {
        return Err(Error::Invalid);
    }
    if c.cancelled() {
        return Err(Error::Cancelled);
    }
    Ok(gap)
}

fn unpack(uri: &str, bytes: &[u8], c: &Cancellation) -> Result<Unit> {
    let mut unit = Unit::default();
    unit.syntax_gap = scan(uri, bytes, c, |row| {
        unit.sites.push(row.site());
        Ok(())
    })?;
    Ok(unit)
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

#[test]
fn refuse_unproven_symbol_blocks() {
    let c = Cancellation::default();
    let mut parser = Parser::new();
    parser
        .set_language(&tree_sitter_java::LANGUAGE.into())
        .unwrap();
    let uri = "file:///a/A.java";
    let unit = source(&mut parser, uri, "class A { int x; }");
    assert!(pack("file:///a/pom.xml", &unit, &c).is_err());
    assert!(pack("file:///a/a.json", &Unit::default(), &c).is_err());
    let block = pack(uri, &unit, &c).unwrap();
    assert!(unpack("file:///a/M.xml", &block, &c).is_err());
    for len in 0..block.len() {
        assert!(unpack(uri, &block[..len], &c).is_err());
    }
    let mut invalid = block.clone();
    invalid.push(0);
    assert!(unpack(uri, &invalid, &c).is_err());
    invalid = block.clone();
    invalid[8] = 127;
    assert!(unpack(uri, &invalid, &c).is_err());
    assert!(matches!(
        scan(uri, &block, &c, |_| {
            c.cancel();
            Ok(())
        }),
        Err(Error::Cancelled)
    ));
    assert!(matches!(pack(uri, &unit, &c), Err(Error::Cancelled)));
}

#[cfg(all(windows,feature="persistent"))]
include!("real_symbols.inc");
