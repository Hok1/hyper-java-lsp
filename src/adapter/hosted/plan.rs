#![cfg(all(windows, feature = "persistent"))]
use crate::JavaFacts;
use hyper_lsp_core::{
    editor::{Action, Editor, Scope},
    shared::{Runtime, WorkspaceFiles},
    *,
};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering::Relaxed},
    },
    time::Instant,
};

struct Inputs {
    paths: BTreeMap<String, PathBuf>,
    reads: AtomicUsize,
    stop: AtomicUsize,
    c: Cancellation,
}
impl WorkspaceFiles for Inputs {
    fn visit(&self, c: &Cancellation, f: &mut dyn FnMut(&str) -> Result<()>) -> Result<()> {
        for k in self.paths.keys() {
            if c.cancelled() {
                return Err(Error::Cancelled);
            }
            f(k)?;
        }
        Ok(())
    }
    fn read(&self, u: &str) -> Result<Arc<str>> {
        let path = self.paths.get(u).ok_or(Error::Denied)?;
        if self.reads.fetch_add(1, Relaxed) == self.stop.load(Relaxed) {
            self.c.cancel();
        }
        Ok(std::fs::read_to_string(path).unwrap().into())
    }
}
use super::{Provider, SymbolPage, inventory, method_target};
use crate::{Site, Unit, config, mapper, maven};
use std::collections::HashMap;
#[derive(Default)]
struct Pool {
    map: HashMap<Arc<str>, u32>,
    v: Vec<Arc<str>>,
}
impl Pool {
    fn id(&mut self, x: &str) -> u32 {
        if let Some(id) = self.map.get(x) {
            return *id;
        }
        let id = self.v.len() as u32;
        let a: Arc<str> = x.into();
        self.v.push(a.clone());
        self.map.insert(a, id);
        id
    }
}
#[derive(Default)]
struct Row {
    gap: bool,
    decls: Vec<(u32, u32, u32, u32, u32, &'static str)>,
    names: Vec<(u32, u8)>,
    parents: BTreeMap<String, Vec<String>>,
    base: BTreeMap<String, String>,
}
fn size(mut n: u32) -> usize {
    let mut b = 1;
    while n > 127 {
        b += 1;
        n >>= 7
    }
    b
}
fn decode(blob: &[u8]) -> Unit {
    let right = u32::from_le_bytes(blob[..4].try_into().unwrap()) as usize;
    let left = u32::from_le_bytes(blob[4..8].try_into().unwrap()) as usize;
    serde_json::from_slice(&blob[left..right]).unwrap()
}
fn record(pool: &mut Pool, unit: Unit, sizes: &mut [usize; 7]) -> Row {
    let mut row = Row {
        gap: unit.syntax_gap,
        base: unit.base,
        parents: unit.parents,
        ..Default::default()
    };
    sizes[0] += unit.sites.len();
    let mut last = 0;
    for x in unit.sites {
        if x.call && x.kind!="method"{continue;}
        let name = pool.id(&x.name);
        if !x.call {
            let owner = pool.id(&x.owner);
            row.decls.push((name, owner, x.line, x.col, x.end, x.kind));
            sizes[1] += size(name)
                + size(owner)
                + size(x.line.abs_diff(last) * 2)
                + size(x.col)
                + size(x.end - x.col)
                + 1;
            last = x.line;
        }
        if x.kind == "method" {
            row.names.push((name, if x.call { 1 } else { 2 }));
        }
        if matches!(x.kind, "class" | "interface" | "enum" | "record") {
            row.names.push((pool.id(&x.owner), 4));
        }
    }
    for (_, key, _) in unit.accessors.keys() {
        row.names.push((pool.id(key), 8));
    }
    row.names.sort_unstable();
    row.names.dedup();
    row.names.shrink_to_fit();
    row.decls.shrink_to_fit();
    let mut prev = 0;
    for &(key, _) in &row.names {
        sizes[2] += size(key - prev) + 1;
        prev = key
    }
    for (k, vs) in &row.parents {
        for v in vs {
            sizes[3] += size(pool.id(k)) + size(pool.id(v)) + 1;
            sizes[5] += 1
        }
    }
    for (k, v) in &row.base {
        sizes[3] += size(pool.id(k)) + size(pool.id(v)) + 1;
        sizes[5] += 1
    }
    sizes[4] += row.decls.len();
    sizes[6] += row.names.len();
    row
}

#[test]
fn scale() {
    let name = std::env::var("CASE").unwrap();
    assert_eq!(name, "hadoop");
    let root = std::fs::canonicalize(format!("target/real/{name}")).unwrap();
    let mut paths = BTreeMap::new();
    for rel in std::fs::read_to_string(format!("target/real/{name}.txt"))
        .unwrap()
        .lines()
    {
        let p = root.join(rel).canonicalize().unwrap();
        assert!(p.starts_with(&root));
        let uri = format!(
            "file:///fixture/{}",
            rel.replace(' ', "%20").replace('#', "%23")
        );
        assert!(paths.insert(uri, p).is_none());
    }
    let files = Arc::new(Inputs {
        paths,
        reads: 0.into(),
        stop: usize::MAX.into(),
        c: Cancellation::default(),
    });
    assert_eq!(files.paths.len(), 12509);
    let find = |suffix: &str| {
        files
            .paths
            .keys()
            .find(|p| p.ends_with(suffix))
            .unwrap()
            .clone()
    };
    let (api, caller, imp, method, a, b, d) = {
        (
            find("/hadoop/yarn/util/Clock.java"),
            find("/hadoop/yarn/util/ControlledClock.java"),
            find("/hadoop/yarn/util/SystemClock.java"),
            "getTime",
            31,
            54,
            46,
        )
    };
    let at = |u: &str, n: usize| {
        let text = files.read(u).unwrap();
        let line = text.lines().nth(n - 1).unwrap();
        Position {
            line: (n - 1) as u32,
            character: line[..line.find(method).unwrap()].encode_utf16().count() as u32,
        }
    };
    let api_pos = at(&api, a);
    let caller_pos = at(&caller, b);
    let imp_pos = at(&imp, d);
    let budget = Arc::new(Budget::new(100_000_000));
    let rt = Runtime::new("W", "file:///fixture/", budget.clone()).unwrap();
    let j = JavaFacts::install(&rt, 4_000_000).unwrap();
    let s = rt.session("S").unwrap();
    let h = s.handle_with_files(files.clone());
    let c = Cancellation::default();
    let revision = h.revision();
    let mut pool = Pool::default();
    let mut rows = BTreeMap::new();
    let mut sizes = [0usize; 7];
    let mut nanos = 0;
    let start = Instant::now();
    let (paths, manifest) = inventory(&h, "S", revision, &c).unwrap();
    assert!(manifest);
    assert_eq!(paths.len(), files.paths.len());
    let mut model = maven::Modules::default();
    let mut nonempty = std::collections::HashSet::new();
    for u in paths {
        let unit = if u.ends_with(".java") {
            let t = Instant::now();
            let blob = h.file_facts("S", j.analysis(), &u, &c).unwrap();
            nanos += t.elapsed().as_nanos();
            decode(blob.as_slice())
        } else {
            let snap = h.read("S", &u).unwrap();
            if u.ends_with("/pom.xml") {
                model.add(&u, &snap.text);
                Unit::default()
            } else if u.ends_with(".xml") {
                mapper(&snap.text)
            } else {
                config::parse(&u, &snap.text)
            }
        };
        if !u.ends_with(".java") && (!unit.sites.is_empty() || unit.syntax_gap) {
            nonempty.insert(u.clone());
        }
        rows.insert(u, record(&mut pool, unit, &mut sizes));
    }
    model.resolve();
    println!("XML nonempty={}", nonempty.len());
    drop(pool.map);
    pool.v.shrink_to_fit();
    let strings: usize = pool.v.iter().map(|x| size(x.len() as u32) + x.len()).sum();
    let dirs: usize = rows
        .values()
        .map(|r| {
            1 + size(r.decls.len() as u32)
                + size(r.names.len() as u32)
                + size(r.parents.len() as u32)
                + size(r.base.len() as u32)
        })
        .sum();
    let uris: usize = rows.keys().map(|k| k.len() + size(k.len() as u32)).sum();
    println!(
        "MODEL {name} cold_us={} facts_us={} parses={} files={} gaps={} sites={} decls={} keys={} edges={} unique_strings={} str_bytes={strings} decl_bytes={} key_bytes={} edge_bytes={} dirs={dirs} uri_bytes={uris} lease={}",
        start.elapsed().as_micros(),
        nanos / 1000,
        j.parses(),
        rows.len(),
        rows.values().filter(|r| r.gap).count(),
        sizes[0],
        sizes[4],
        sizes[6],
        sizes[5],
        pool.v.len(),
        sizes[1],
        sizes[2],
        sizes[3],
        budget.peak()
    );
    let request = |op: &str, u: &str, pos: Position| -> Request {
        serde_json::from_value(serde_json::json!({"contract":"H1","workspaceId":"W","sessionId":"S","requestId":"probe","revision":revision,"operation":op,"document":{"uri":u,"version":1},"position":pos,"includeDeclaration":false,"limit":200})).unwrap()
    };
    let def = request("definition", &caller, caller_pos);
    let mut q = def.clone();
    q.operation = Operation::WorkspaceSymbol;
    q.document = None;
    q.position = None;
    let tail = rows
        .iter()
        .rev()
        .find_map(|(_, row)| row.decls.last().map(|x| pool.v[x.0 as usize].clone()))
        .unwrap();
    let absent = "__absent_case_3141592";
    let queries = {
        vec![
            "get",
            "FSNamesystem",
            "ResourceManagerAdministrationProtocol",
            absent,
            &*tail,
        ]
    };

    for needle in queries {
        q.query = Some(needle.into());
        let key = needle.to_lowercase();
        let total = rows
            .values()
            .flat_map(|r| r.decls.iter())
            .filter(|d| pool.v[d.0 as usize].to_lowercase().contains(&key))
            .count();
        match needle {
            "FSNamesystem" => assert_eq!(total, 28),
            "ResourceManagerAdministrationProtocol" => assert_eq!(total, 7),
            _ if needle == absent => assert_eq!(total, 0),
            _ => assert!(total > 0),
        }
        let mut offsets = vec![0, total.saturating_sub(1) / 200 * 200];
        offsets.dedup();
        for skip in offsets {
            q.cursor = None;
            if skip > 0 {
                let (tag, _) =
                    super::super::page_position(&serde_json::to_value(&q).unwrap(), 1).unwrap();
                q.cursor = Some(format!("{tag}{skip}"));
            }
            let mut times = vec![];
            let n = files.reads.load(Relaxed);
            for _ in 0..20 {
                let t = Instant::now();
                let outer = Delivery::begin(&h, &q, &c);
                let inner = Delivery::begin(&h, &q, &c);
                let mut page = SymbolPage::new(&q, 1).unwrap();
                let ids: Vec<bool> = pool
                    .v
                    .iter()
                    .map(|x| x.to_lowercase().contains(&key))
                    .collect();
                let mut count = 0;
                h.visit_files("S", revision, &c, &mut |uri| {
                    let row = &rows[uri];
                    if row.gap {
                        page.page.status = Status::Partial;
                        page.page.complete = false;
                        page.page.reason =
                            Some("Java syntax errors may hide additional matches".into());
                    }
                    for &(id, owner, line, col, end, kind) in &row.decls {
                        if !ids[id as usize] {
                            continue;
                        }
                        count += 1;
                        if count <= skip || count > skip + 201 {
                            continue;
                        }
                        let x = Site {
                            name: pool.v[id as usize].to_string(),
                            owner: pool.v[owner as usize].clone(),
                            line,
                            col,
                            end,
                            kind,
                            call: false,
                            args: Box::default(),
                        };
                        page.skip = 0;
                        page.matched = count - 1;
                        page.consume(
                            uri,
                            Unit {
                                sites: vec![x],
                                ..Default::default()
                            },
                            &c,
                        )?;
                    }
                    Ok(())
                })
                .unwrap();
                let out = outer.finish(inner.finish(page.finish(&q)));
                times.push(t.elapsed().as_micros());
                assert_eq!(count, total);
                assert_eq!(
                    out.items.len(),
                    (total - skip).min(200),
                    "{needle} {:?}",
                    out.status
                );
                assert_eq!(out.next_cursor.is_some(), total > skip + 200);
            }
            times.sort_unstable();
            println!(
                "SYMBOL {name} needle={needle} total={total} skip={skip} p95_us={} reads20={} raw={times:?}",
                times[18],
                files.reads.load(Relaxed) - n
            );
        }
    }

    for (op, src, pos, total, anchor, at) in [
        ("definition", &caller, caller_pos, 1, &api, api_pos),
        ("implementation", &api, api_pos, 3, &imp, imp_pos),
        ("references", &api, api_pos, 455, &caller, caller_pos),
    ] {
        let mut req = request(op, src, pos);
        let mut times = vec![];
        let mut count = 0;
        for pass in -2i32.. {
            let t = Instant::now();
            let n = files.reads.load(Relaxed);
            let before = j.parses();
            let outer = Delivery::begin(&h, &req, &c);
            let inner = Delivery::begin(&h, &req, &c);
            let mut candidates = BTreeMap::new();
            let mut modules = std::mem::take(&mut model);
            let input = h.read_with_facts("S", j.analysis(), src, &c).unwrap();
            let mut source = Some(decode(input.facts.as_slice()));
            let (key, ty) = super::method_filter(&req, source.as_ref().unwrap()).unwrap();
            let owner = ty.as_ref();
            let name_id = pool
                .v
                .iter()
                .position(|s| s.as_ref() == key.as_str())
                .unwrap() as u32;
            let owner_id = pool.v.iter().position(|s| s.as_ref() == owner).unwrap() as u32;
            let mut pom_ns = 0;
            let mut xml_ns = 0;
            let mut rebuild = maven::Modules::default();
            let mut selected = 0;
            let mut bytes = 0;
            h.visit_files("S", revision, &c, &mut |uri| {
                let row = &rows[uri];
                if uri.ends_with(".java") {
                    let required = uri == src || needed(row, op, name_id, owner_id);
                    if required {
                        selected += 1;
                        let unit = if uri == src {
                            bytes += input.facts.as_slice().len();
                            source.take().unwrap()
                        } else {
                            let pair = h.read_with_facts("S", j.analysis(), uri, &c)?;
                            bytes += pair.facts.as_slice().len();
                            decode(pair.facts.as_slice())
                        };
                        if uri == src {
                            let (key, ty) = super::method_filter(&req, &unit).unwrap();
                            assert_eq!(key, method);
                            assert_eq!(ty.as_ref(), owner);
                            candidates.insert(uri.to_owned(), unit);
                        } else if let Some(target) =
                            method_target(unit, method, owner, req.operation)
                        {
                            candidates.insert(uri.to_owned(), target);
                        }
                    } else if row.gap
                        || op == "implementation"
                            && !(row.parents.is_empty() && row.base.is_empty())
                    {
                        candidates.insert(
                            uri.to_owned(),
                            Unit {
                                syntax_gap: row.gap,
                                parents: row.parents.clone(),
                                base: row.base.clone(),
                                ..Default::default()
                            },
                        );
                    }
                } else {
                    let clock = Instant::now();
                    if uri.ends_with("/pom.xml") {
                        if pass == -2 {
                            let snap = h.read("S", uri)?;
                            rebuild.add(uri, &snap.text);
                        }
                        pom_ns += clock.elapsed().as_nanos();
                    } else if pass < 0 || nonempty.contains(uri) {
                        let snap = h.read("S", uri)?;
                        candidates.insert(
                            uri.to_owned(),
                            if uri.ends_with(".xml") {
                                mapper(&snap.text)
                            } else {
                                config::parse(uri, &snap.text)
                            },
                        );
                        xml_ns += clock.elapsed().as_nanos();
                    }
                }
                Ok(())
            })
            .unwrap();
            if pass == -2 {
                let clock = Instant::now();
                rebuild.resolve();
                pom_ns += clock.elapsed().as_nanos();
                modules = rebuild;
            }
            if pass <= 0 {
                println!("EXTRA {op} pass={pass} pom_ns={pom_ns} xml_ns={xml_ns}");
            }
            let build = t.elapsed().as_micros();
            let p = Provider {
                files: candidates,
                modules,
                generation: 1,
                overlays: Default::default(),
                workspace: "W".into(),
                revision,
            };
            let result = p.search(
                &serde_json::to_value(&req).unwrap(),
                &|| c.cancelled(),
                usize::MAX,
                None,
                true,
            );
            model = p.modules;
            let page: Page = serde_json::from_value(result).unwrap();
            let resolve = t.elapsed().as_micros() - build;
            let page = outer.finish(inner.finish(page));
            let us = t.elapsed().as_micros();
            if pass <= 1 || pass == 20 {
                println!(
                    "METHOD {op} pass={pass} selected={selected} facts={bytes} build_us={build} resolve_us={resolve} us={us} n={} status={:?} complete={} reads={} parses={} peak={}",
                    page.items.len(),
                    page.status,
                    page.complete,
                    files.reads.load(Relaxed) - n,
                    j.parses() - before,
                    budget.peak()
                );
            }
            if pass <= 20 && req.cursor.is_none() {
                assert!(
                    page.items
                        .iter()
                        .any(|i| &i.uri == anchor && i.range.start == at)
                );
                if pass > 0 {
                    times.push(us);
                }
                if pass < 20 {
                    continue;
                }
            }
            count += page.items.len();
            for i in &page.items {
                println!("ENDPOINT {op} {} {:?} {:?}", i.uri, i.range, i.confidence);
            }
            if let Some(cursor) = page.next_cursor {
                req.cursor = Some(cursor);
                continue;
            }
            break;
        }
        assert_eq!(count, total);
        times.sort_unstable();
        println!("P95 {op} us={} raw={times:?}", times[18]);
    }
}

fn needed(row: &Row, op: &str, name_id: u32, owner_id: u32) -> bool {
    row.names.iter().any(|&(id, role)| match role {
        1 => id == name_id && op == "references",
        2 => id == name_id,
        4 => id == owner_id && op == "references",
        8 => id == name_id && op == "definition",
        _ => unreachable!(),
    })
}

#[test]
fn differential() {
    use serde_json::json;
    let cases = [
        (
            "overload",
            "definition",
            json!({"C.java":"import a.Value; class C { Api api; void go(Value v){ api.save(v); } }","Api.java":"class Api {\nvoid save(a.Value v){}\nvoid save(b.Value v){} }"}),
            "C.java",
            "save(v)",
            Some("Api.java"),
        ),
        (
            "boxing",
            "definition",
            json!({"C.java":"class C { Api a; void go(){ a.f(1L); } }","Api.java":"class Api {\n void f(Long x){}\n void f(long x){}\n}"}),
            "C.java",
            "f(1L)",
            Some("Api.java"),
        ),
        (
            "inheritance",
            "implementation",
            json!({"Api.java":"interface Api { Number get(); }","Mid.java":"interface Mid extends Api {}","Impl.java":"class Impl implements Mid {public Integer get(){return 1;}}","Other.java":"class Other { public Integer get(){return 2;} }"}),
            "Api.java",
            "get()",
            Some("Impl.java"),
        ),
        (
            "xml",
            "definition",
            json!({"Mapper.java":"package m; interface Mapper { void list(); }","Mapper.xml":"<mapper namespace=\"m.Mapper\"><select id=\"list\">select 1</select></mapper>"}),
            "Mapper.java",
            "list()",
            Some("Mapper.xml"),
        ),
        (
            "accessor",
            "definition",
            json!({"C.java":"class C { User user; String read(){return user.getName();} }","User.java":"import lombok.Getter; @Getter class User { String name; }"}),
            "C.java",
            "getName()",
            Some("User.java"),
        ),
        (
            "builder",
            "definition",
            json!({"User.java":"import lombok.Builder; @Builder class User {\nString name; }","C.java":"class C { void go(){ User.builder().name(\"X\").build(); } }"}),
            "C.java",
            "build()",
            Some("User.java"),
        ),
        (
            "staticA",
            "references",
            json!({"A.java":"package p; public class A { public static void run(){} }","B.java":"package p; public class B {public static void run(){} }","src/test/java/C.java":"import static p.A.run; import static p.B.run; class C {void go(){run();} }"}),
            "A.java",
            "run()",
            None,
        ),
        (
            "staticB",
            "references",
            json!({"A.java":"package p; public class A { public static void run(){} }","B.java":"package p; public class B {public static void run(){} }","src/test/java/C.java":"import static p.A.run; import static p.B.run; class C {void go(){run();} }"}),
            "B.java",
            "run()",
            None,
        ),
        (
            "missing",
            "definition",
            json!({"C.java":"class C { Api a; void call(){a.run();}}","Other.java":"class Other { void run(){} }"}),
            "C.java",
            "run()",
            None,
        ),
        (
            "genericChain",
            "definition",
            json!({"C.java":"import java.util.List; class C { List<User> users; void call(){users.get(0).go();} }","User.java":"class User {void go(){} }"}),
            "C.java",
            "go()",
            Some("User.java"),
        ),
        (
            "testCaller",
            "references",
            json!({"Clock.java":"interface Clock { void run(); }","src/test/java/Usage.java":"class Usage {Clock clock; void test(){clock.run();} }"}),
            "Clock.java",
            "run()",
            Some("Usage.java"),
        ),
    ];
    for (label, op, docs, src, needle, expected) in cases {
        let mut parser=tree_sitter::Parser::new();
        parser.set_language(&tree_sitter_java::LANGUAGE.into()).unwrap();
        let mut extras=json!({"Broken.java":"class Broken { void go( { new T().run(); }","Pairs.java":"import lombok.Data; @Data class Box<T extends Number> extends Base<T> implements Left<T>, Right<T>{T key; boolean active; @Inject Box(T a){} class Inner {void go(){ Box.this.getKey(); }} }","Utf.java":"class A { /* \u{2603} */ void call() { Runnable r=new Runnable(){ public void run(){} }; } }"});
        if label!="missing"{extras=json!({});}
        for (file,body) in docs.as_object().unwrap().iter().chain(extras.as_object().unwrap()){
            if !file.ends_with(".java"){continue;}
            let src=body.as_str().unwrap();
            let tree=parser.parse(src,None).unwrap();
            let mut a=Pool::default();let mut b=Pool::default();
            assert_eq!(record(&mut a,crate::java::from_tree(&tree,src),&mut [0;7]),record(&mut b,crate::java::field_candidates(&tree,src),&mut [0;7]),"{file}");
            assert_eq!(a.v,b.v,"{file}");
        }
        let mut p = crate::create_provider("W", 1, "file:///src/", &docs).unwrap();
        let uri = format!("file:///src/{src}");
        let char_at = docs[src].as_str().unwrap().find(needle).unwrap();
        let q = json!({"contract":"H1","workspaceId":"W","sessionId":"S","requestId":"probe","revision":1,"operation":op,"document":{"uri":uri,"version":1},"position":{"line":0,"character":char_at},"includeDeclaration":false,"limit":200});
        let r: Request = serde_json::from_value(q.clone()).unwrap();
        let baseline = p.query(&q);
        let filter = super::method_filter(&r, &p.files[&uri]);
        println!(
            "DIFF {label} fast={} status={} n={}",
            filter.is_some(),
            baseline["status"],
            baseline["items"].as_array().unwrap().len()
        );
        if let Some(name) = expected {
            assert_eq!(
                baseline["items"].as_array().unwrap().len(),
                1,
                "{label} {baseline}"
            );
            assert!(
                baseline["items"][0]["uri"]
                    .as_str()
                    .unwrap()
                    .ends_with(name)
            );
        } else {
            assert_eq!(baseline["items"], json!([]));
            assert_eq!(baseline["complete"], false);
        }
        if let Some((key, owner)) = filter {
            let mut pool = Pool::default();
            let id = pool.id(&key);
            let ty = pool.id(&owner);
            for (path, unit) in std::mem::take(&mut p.files) {
                if path == uri || !path.ends_with(".java") {
                    p.files.insert(path, unit);
                    continue;
                }
                let src=docs[path.strip_prefix("file:///src/").unwrap()].as_str().unwrap();
                let tree=parser.parse(src,None).unwrap();
                let copy=crate::java::field_candidates(&tree,src);
                let row = record(&mut pool, copy, &mut [0; 7]);
                if needed(&row, op, id, ty) {
                    if let Some(target) = method_target(unit, &key, &owner, r.operation) {
                        p.files.insert(path, target);
                    }
                } else if row.gap || op == "implementation" {
                    p.files.insert(
                        path,
                        Unit {
                            syntax_gap: row.gap,
                            parents: row.parents,
                            base: row.base,
                            ..Default::default()
                        },
                    );
                }
            }
        }
        assert_eq!(p.query(&q), baseline, "{label}");
    }
}
