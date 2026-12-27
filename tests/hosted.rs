use hyper_java_lsp::JavaProvider;
use hyper_lsp_core::{hosted::*, *};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};
fn doc(name: &str) -> Document {
    Document {
        uri: format!("file:///fixture/{name}.java"),
        version: 1,
    }
}
fn setup() -> (JavaProvider, Handle) {
    let base=[("Brand","package p; class Brand {\n void deleteBrand(Long id) {\n  return;\n }\n\n void deleteBrand(\n java.util.List<Long> ids) {}\n class A {class Same{}} class B {class Same{}} }"),
("Api","package p; interface Api {void run(Long id);}"),
("A","package p; class A implements Api {public void run(Long id){} public void run(String id){} }"),
("B","package p; class B implements Api {public void run(Long id){} }"),
("Other","package q; interface Api {void run(Long id);} class X implements Api {public void run(Long id){}}"),
("Contract","package service; public interface Contract {void save(Long id);}"),
("Impl","package impls; import service.Contract; public class Impl implements Contract {public void save(Long id){} }"),
("Fake","package impls; import service.Contract; import fake.Long; class Fake implements Contract {public void save(Long id){} }"),
("Bad","class Bad { void broken(")]
.into_iter().map(|(n,t)|(doc(n).uri,Arc::from(t))).collect();
    let p = JavaProvider::new(
        "W",
        Arc::new(MemoryHost::new("file:///fixture/", 4000000, 7, base)),
    );
    let h = p.attach("W", serde_json::Value::Null, 4000000).unwrap();
    (p, h)
}
fn pos(line: u32, character: u32) -> Position {
    Position { line, character }
}
#[test]
fn structure() {
    let (p, h) = setup();
    let epoch = AtomicU64::new(1);
    let gen_now = || epoch.load(Ordering::Relaxed);
    let v = Hosted::new(&h, "S", &gen_now, Some(&p));
    let c = Cancellation::default();
    let q = v.query("s", doc("Brand"), None, 3);
    let page = v.structure(&q, &c);
    assert_eq!(page.status, Status::Ok);
    let a = &page.items[1];
    assert_eq!(a.signature.as_deref(), Some("deleteBrand(Long)"));
    assert_eq!(a.parent_id.as_ref(), Some(&page.items[0].symbol_id));
    assert!(a.contains(pos(2, 3)));
    assert!(!a.contains(pos(4, 0)));
    assert_eq!(a.range.end, pos(3, 2));
    assert_eq!(
        page.items[2].signature.as_deref(),
        Some("deleteBrand(java.util.List<Long>)")
    );
    let next = page.next_query("n").unwrap();
    let more = v.structure(&next, &c);
    assert_ne!(
        more.items[1].symbol_id,
        v.structure(&more.next_query("last").unwrap(), &c).items[0].symbol_id
    );
    let view = v.query(
        "vis",
        doc("Brand"),
        Some(Range {
            start: pos(4, 0),
            end: pos(5, 0),
        }),
        10,
    );
    assert_eq!(v.structure(&view, &c).items.len(), 1);
    assert!(
        v.structure(&v.query("bad", doc("Bad"), None, 10), &c)
            .reason
            .is_some()
    );
    epoch.store(2, Ordering::Relaxed);
    assert_eq!(v.structure(&next, &c).status, Status::Stale);
    c.cancel();
    assert_eq!(v.structure(&q, &c).status, Status::Cancelled);
}
#[test]
fn relations() {
    let (p, h) = setup();
    let v = Hosted::new(&h, "S", &|| 1, Some(&p));
    let c = Cancellation::default();
    let page = v.relations(&v.query("r", doc("Api"), None, 20), &c);
    assert_eq!(page.items.len(), 4);
    assert!(page.items.iter().all(|e|e.target.document.uri==doc("A").uri||e.target.document.uri==doc("B").uri));
    for k in [RelationKind::ImplementedBy, RelationKind::OverriddenBy] {
        assert_eq!(page.items.iter().filter(|e| e.kind == k).count(), 2);
    }
    let inv = v.relations(&v.query("i", doc("A"), None, 20), &c);
    assert_eq!(inv.items.len(), 2);
    for k in [RelationKind::Implements, RelationKind::Override] {
        assert!(inv.items.iter().any(|e| e.kind == k));
    }
    let visible = inv
        .items
        .iter()
        .find(|e| e.kind == RelationKind::Override)
        .unwrap()
        .source
        .selection;
    assert_eq!(
        v.relations(&v.query("w", doc("A"), Some(visible), 1), &c)
            .items
            .len(),
        1
    );
}
#[test]
fn imported_contract_and_shadowed_parameter() {
    let (p, h) = setup();
    let v = Hosted::new(&h, "S", &|| 1, Some(&p));
    let c = Cancellation::default();
    let mut q = v.query("first", doc("Contract"), None, 1);
    let mut targets = vec![];
    loop {
        let page = v.relations(&q, &c);
        assert_eq!(page.status, Status::Partial);
        assert!(!page.reason.as_ref().unwrap().is_empty());
        if page.items[0].kind == RelationKind::OverriddenBy {
            targets.push(page.items[0].target.document.uri.clone())
        }
        let Some(next) = page.next_query("next") else {
            break;
        };
        q = next;
    }
    assert_eq!(targets, vec![doc("Impl").uri]);
}
#[test]
fn utf16_and_snapshot() {
    let (p, h) = setup();
    let mut d = doc("Brand");
    d.version = 2;
    h.apply(&[Change::Edit {
        session: "S".into(),
        document: d.clone(),
        text: "/*😀*/ class Brand { void deleteBrand(Long id){} }".into(),
    }])
    .unwrap();
    let v = Hosted::new(&h, "S", &|| 2, Some(&p));
    let c = Cancellation::default();
    assert_eq!(
        v.structure(&v.query("old", doc("Brand"), None, 20), &c)
            .status,
        Status::Stale
    );
    let page = v.structure(&v.query("fresh", d, None, 20), &c);
    assert_eq!(
        page.items[0].selection,
        Range {
            start: pos(0, 13),
            end: pos(0, 18)
        }
    );
    let method = &page.items[1];
    assert_eq!(method.parameter_types, Some(vec![Some("Long".into())]));
    assert_eq!(method.return_type.as_deref(), Some("void"));
    let other = v.structure(
        &v.query("again", page.query().scope().document.clone(), None, 20),
        &c,
    );
    assert_eq!(method.symbol_id, other.items[1].symbol_id);
}
fn overrides(src: &str) -> Vec<(String, String)> {
    let d = doc("Types");
    let host = MemoryHost::new(
        "file:///fixture/",
        4000000,
        7,
        [(d.uri.clone(), Arc::from(src))].into_iter().collect(),
    );
    let p = JavaProvider::new("W", Arc::new(host));
    let rt =
        shared::Runtime::new("W", "file:///fixture/", Arc::new(Budget::new(12_000_000))).unwrap();
    let facts = hyper_java_lsp::JavaFacts::install(&rt, 4_000_000).unwrap();
    rt.apply(&[Change::Saved {
        uri: d.uri.clone(),
        text: src.into(),
    }])
    .unwrap();
    let shared = facts.provider(rt.session("S").unwrap());
    let query = |p: &JavaProvider| {
        let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
        let epoch = || h.revision();
        let v = Hosted::new(&h, "S", &epoch, Some(p));
        let q = v.query("r", d.clone(), None, 100);
        let page = v.relations(&q, &Cancellation::default());
        assert_eq!(page.status, Status::Partial);
        assert!(page.reason.is_some());
        page.items
            .into_iter()
            .filter(|e| e.kind == RelationKind::Override)
            .map(|e| (e.source.symbol_id, e.target.symbol_id))
            .collect::<Vec<_>>()
    };
    let edges = query(&shared);
    assert_eq!(edges, query(&p));
    assert_eq!(facts.parses(), 1);
    edges
}
#[test]
fn generic_binding() {
    let edges = overrides(
        "interface Repo<T>{void save(T v);} class X implements Repo<Long>{public void save(String s){} public void save(Long id){}}",
    );
    assert_eq!(edges.len(), 1);
    assert!(edges[0].0.ends_with("save(Long)"));
    assert!(edges[0].1.ends_with("save(T)"));
}
#[test]
fn inherited_binding() {
    let edges = overrides(
        "import java.util.List; interface Repo<T>{void save(T v);} interface Mid<U> extends Repo<List<U>>{} abstract class Base<V> implements Mid<V>{public abstract void save(List<V> v);} class X extends Base<Long>{public void save(List<Long> v){} public void save(String v){}}",
    );
    let x: Vec<_> = edges
        .iter()
        .filter(|(s, _)| s.contains("class:X/"))
        .collect();
    assert_eq!(x.len(), 2);
    assert!(x.iter().all(|e| e.0.ends_with("save(List<Long>)")));
}
#[test]
fn covariant() {
    let e = overrides(
        "class Root{} class Mid extends Root{} class Leaf extends Mid{} class Other{} interface Factory{Root make();} class Good implements Factory{public Leaf make(){return null;}} class Bad implements Factory{public Other make(){return null;}}",
    );
    assert_eq!(e.len(), 1);
    assert!(e[0].0.contains("class:Good/"));
}
#[test]
fn bounded() {
    let e = overrides(
        "interface Store<T extends Number>{void put(T x);} class Good implements Store<Long>{public void put(Long x){}} class Bad implements Store<String>{public void put(String x){}}",
    );
    assert_eq!(e.len(), 1);
    assert!(e[0].0.contains("class:Good/"));
}
#[test]
#[ignore = "requires the two local source snapshots"]
fn real_pairs() {
    run_pairs(false)
}
#[test]
#[ignore = "requires the two local source snapshots"]
fn shared_pairs() {
    run_pairs(true)
}
fn run_pairs(shared: bool) {
    for (dir, api, implementation, cases) in [
        (
            "mall-dcaa93b3150352e5044708d7211b5bed0af4509f/mall-admin/src/main/java/com/macro/mall/service",
            "PmsBrandService",
            "PmsBrandServiceImpl",
            [
                ("deleteBrand(Long)", 32, 8, 64, 15),
                ("deleteBrand(List<Long>)", 37, 8, 69, 15),
            ],
        ),
        (
            "RuoYi-Vue-e7e155063cfd8d6993625835b5bd3910260cc981/ruoyi-system/src/main/java/com/ruoyi/system/service",
            "ISysRoleService",
            "SysRoleServiceImpl",
            [
                ("selectRoleById(Long)", 59, 19, 135, 19),
                ("deleteRoleById(Long)", 137, 15, 343, 15),
            ],
        ),
        (
            "mall-dcaa93b3150352e5044708d7211b5bed0af4509f/mall-common/src/main/java/com/macro/mall/common/service",
            "RedisService",
            "RedisServiceImpl",
            [
                ("del(String)", 30, 12, 35, 19),
                ("del(List<String>)", 35, 9, 40, 16),
            ],
        ),
        (
            "RuoYi-Vue-e7e155063cfd8d6993625835b5bd3910260cc981/ruoyi-system/src/main/java/com/ruoyi/system/service",
            "ISysMenuService",
            "SysMenuServiceImpl",
            [
                ("selectMenuList(Long)", 21, 25, 62, 25),
                ("selectMenuList(SysMenu,Long)", 30, 25, 74, 25),
            ],
        ),
    ] {
        let paths = [
            format!("{dir}/{api}.java"),
            format!("{dir}/impl/{implementation}.java"),
        ];
        let docs = paths.each_ref().map(|path| Document {
            uri: format!("file:///fixture/{path}"),
            version: 1,
        });
        let budget = Arc::new(Budget::new(16_000_000));
        let rt = shared::Runtime::new("W", "file:///fixture/", budget.clone()).unwrap();
        let facts = hyper_java_lsp::JavaFacts::install(&rt, 4_000_000).unwrap();
        let base: std::collections::BTreeMap<String, Arc<str>> = paths
            .iter()
            .zip(&docs)
            .map(|(path, d)| {
                (
                    d.uri.clone(),
                    Arc::from(std::fs::read_to_string(format!("target/real/{path}")).unwrap()),
                )
            })
            .collect();
        let p = if shared {
            for (uri, text) in base {
                rt.apply(&[Change::Saved { uri, text }]).unwrap();
            }
            facts.provider(rt.session("S").unwrap())
        } else {
            JavaProvider::new(
                "W",
                Arc::new(MemoryHost::new("file:///fixture/", 4000000, 7, base)),
            )
        };
        let h = p.attach("W", serde_json::Value::Null, 4000000).unwrap();
        let epoch = || h.revision();
        let v = Hosted::new(&h, "S", &epoch, Some(&p));
        let c = Cancellation::default();
        let mut timings = Vec::new();
        for (sig, a, b, x, y) in cases {
            let span = |line, character| Range {
                start: pos(line, character),
                end: pos(line, character + sig.find('(').unwrap() as u32),
            };
            let selections = [span(a, b), span(x, y)];
            for i in 0..2 {
                let q = v.query(
                    format!("{sig}-{i}"),
                    docs[i].clone(),
                    Some(selections[i]),
                    20,
                );
                let start = std::time::Instant::now();
                let structure = v.structure(&q, &c);
                let decl = structure
                    .items
                    .iter()
                    .find(|d| d.selection == selections[i])
                    .expect(sig);
                assert_eq!(decl.signature.as_deref(), Some(sig));
                let page = v.relations(&q, &c);
                assert_eq!(page.items.len(), 1, "{sig} {page:?}");
                let edge = &page.items[0];
                assert_eq!(edge.source.symbol_id, decl.symbol_id);
                assert_eq!(
                    edge.kind,
                    if i == 0 {
                        RelationKind::OverriddenBy
                    } else {
                        RelationKind::Override
                    }
                );
                assert_eq!(edge.confidence, Confidence::Exact);
                assert_eq!(edge.target.document.uri, docs[1 - i].uri);
                assert_eq!(edge.target.selection, selections[1 - i]);
                timings.push(start.elapsed().as_micros());
                {
                    let req=serde_json::from_value(serde_json::json!({"contract":"H1","operation":"documentSymbol","workspaceId":"W","revision":h.revision(),"sessionId":"S","requestId":sig,"document":docs[i],"limit":200})).unwrap();
                    let symbols = collect(&p, &h, &req, &c);
                    assert!(
                        symbols
                            .items
                            .iter()
                            .any(|item| item.range == selections[i] && item.name == decl.name)
                    );
                }
            }
        }
        if shared {
            assert_eq!(facts.parses(), 2);
        }
        eprintln!(
            "{api} shared={shared} pair_us={timings:?} peak={} held={} denials={}",
            budget.peak(),
            budget.in_use(),
            budget.denials()
        );
        p.release(&h, None, "done");
        drop(h);
        drop(p);
        assert_eq!(budget.in_use(), 0);
    }
}
#[test]
fn nested_shadow_does_not_bind_top_level() {
    let e = overrides(
        "interface Api{void save(Long x);} class Base{interface Api{void save(String x);}} class Child extends Base implements Api{public void save(Long x){} public void save(String x){}}",
    );
    assert!(e.is_empty());
}
#[test]
fn worktree_binding_and_release() {
    let (p, h) = setup();
    let (other, k) = setup();
    let c = Cancellation::default();
    let view = Hosted::new(&h, "S", &|| 1, Some(&p));
    let q = view.query("first", doc("Api"), None, 1);
    let next = view.relations(&q, &c).next_query("more").unwrap();
    let foreign = Hosted::new(&k, "S", &|| 1, Some(&other));
    assert_eq!(foreign.relations(&next, &c).status, Status::Stale);
    let crossed = Hosted::new(&k, "S", &|| 1, Some(&p));
    assert_eq!(
        crossed
            .relations(&crossed.query("wrong", doc("Api"), None, 20), &c)
            .status,
        Status::Stale
    );
    p.release(&h, None, "revoked");
    let late = view.relations(&next, &c);
    assert!(late.items.is_empty());
    assert!(matches!(late.status, Status::Error | Status::Stale));
}

#[test]
fn parameterized_return_through_reordered_supertypes() {
    let edges = overrides(
        "import java.util.List;
         interface Pair<A,B>{}
         class Swap<X,Y> implements Pair<Y,List<X>>{}
         class Leaf extends Swap<Long,String>{}
         interface Factory<T>{ Pair<String,List<T>> get(T id); }
         class Good implements Factory<Long>{
             public Leaf get(Long id){return null;}
             public Leaf get(String id){return null;}
         }
         class Wrong implements Factory<Integer>{
             public Leaf get(Integer id){return null;}
         }",
    );
    assert_eq!(edges.len(), 1, "{edges:?}");
    assert!(edges[0].0.contains("class:Good/"));
    assert!(edges[0].0.ends_with("get(Long)"));
    assert!(edges[0].1.ends_with("get(T)"));
}

#[test]
fn q106_tail() {
    let rt =
        shared::Runtime::new("W", "file:///fixture/", Arc::new(Budget::new(64_000_000))).unwrap();
    let facts = hyper_java_lsp::JavaFacts::install(&rt, 4_000_000).unwrap();
    let mut files = std::collections::BTreeMap::new();
    for i in 0..513 {
        files.insert(
            doc(&format!("D{i}")).uri,
            Arc::from(format!("class D{i} {{}}")),
        );
    }
    files.insert(
        doc("Api").uri,
        Arc::from("interface Api {void run(Long id);}"),
    );
    files.insert(
        doc("Z").uri,
        Arc::from("class Z implements Api {public void run(Long id){} }"),
    );
    rt.apply(&[Change::Rescan { files }]).unwrap();
    let p = facts.provider(rt.session("S").unwrap());
    let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
    let epoch = || h.revision();
    let v = Hosted::new(&h, "S", &epoch, Some(&p));
    let q = v.query("tail", doc("Api"), None, 1);
    let r = v.relations(&q, &Cancellation::default());
    assert_eq!(r.items.len(), 1, "{r:?}");
    let second = v.relations(&r.next_query("second").unwrap(), &Cancellation::default());
    assert_eq!(second.items.len(), 1);
    assert!(!second.has_more());
    assert_eq!(second.items[0].kind, RelationKind::OverriddenBy);
    assert_eq!(second.items[0].target.document.uri, doc("Z").uri);
    assert!(
        r.items
            .iter()
            .all(|e| e.target.document.uri == doc("Z").uri)
    );
}

#[test]
fn q106_large() {
    let src = format!(
        "/*{}*/\ninterface Api {{void run(Long id);}} class Z implements Api {{public void run(Long id){{}} }}",
        "x".repeat(524289)
    );
    assert_eq!(overrides(&src).len(), 1);
}

#[test]
fn dense_tail() {
    let rt =
        shared::Runtime::new("W", "file:///fixture/", Arc::new(Budget::new(64_000_000))).unwrap();
    let facts = hyper_java_lsp::JavaFacts::install(&rt, 4_000_000).unwrap();
    let mut text = String::from("class Dense {\n");
    for i in 0..2050 {
        text.push_str(&format!("void f{i}() {{}}\n"));
    }
    text.push('}');
    rt.apply(&[Change::Saved {
        uri: doc("Dense").uri,
        text: text.into(),
    }])
    .unwrap();
    let p = facts.provider(rt.session("S").unwrap());
    let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
    let epoch = || h.revision();
    let v = Hosted::new(&h, "S", &epoch, Some(&p));
    let q = v.query(
        "tail",
        doc("Dense"),
        Some(Range {
            start: pos(2050, 0),
            end: pos(2051, 0),
        }),
        200,
    );
    let page = v.structure(&q, &Cancellation::default());
    assert!(
        page.items
            .iter()
            .any(|s| s.signature.as_deref() == Some("f2049()")),
        "{:?}",
        page.status
    );
    let mut q = v.query("all", doc("Dense"), None, 200);
    let mut count = 0;
    loop {
        let page = v.structure(&q, &Cancellation::default());
        assert_eq!(page.status, Status::Ok);
        for item in &page.items {
            assert_eq!(item.selection.start.line, count);
            count += 1;
        }
        let Some(next) = page.next_query("next") else {
            break;
        };
        q = next;
    }
    assert_eq!(count, 2051);
    assert_eq!(facts.parses(), 1);
}

#[test]
fn deep_return() {
    let mut text = String::from("class T0 {} ");
    for i in 1..=80 {
        text.push_str(&format!("class T{i} extends T{} {{}} ", i - 1));
    }
    text.push_str("interface Factory { T0 make(); } class Good implements Factory { public T80 make(){return null;} } class Wrong implements Factory { public String make(){return null;} }");
    let edges = overrides(&text);
    assert_eq!(edges.len(), 1);
    assert!(edges[0].0.contains("class:Good/"));
}

#[test]
fn expanding_cycle_cannot_prove_return_type() {
    assert!(overrides("import java.util.List; class Loop<T> extends Loop<List<T>> {} interface Api { Loop<List<Long>> make(); } class Bad implements Api {public Loop<Long> make(){return null;}}").is_empty());
}

#[test]
fn long_owner_preserves_nested_overloads_across_pages() {
    let name = "A".repeat(4100);
    let other = format!("{name}B");
    let text = format!(
        "class {name} {{ class Inner {{ void run(Long a) {{}} void run(String b) {{}} }} }} class {other} {{}}"
    );
    let base = [(doc("Large").uri, Arc::from(text))].into_iter().collect();
    let p = JavaProvider::new(
        "W",
        Arc::new(MemoryHost::new("file:///fixture/", 4000000, 7, base)),
    );
    let h = p.attach("W", serde_json::Value::Null, 4000000).unwrap();
    let v = Hosted::new(&h, "S", &|| 1, Some(&p));
    let c = Cancellation::default();
    let q = v.query("s", doc("Large"), None, 2);
    let first = v.structure(&q, &c);
    assert_eq!(first.items.len(), 2);
    assert_eq!(first.items[0].name, name);
    assert!(first.items[0].symbol_id.len() <= 4096);
    assert_eq!(first.items[0].selection.end, pos(0, 4106));
    assert_eq!(
        v.structure(&q, &c).items[0].symbol_id,
        first.items[0].symbol_id
    );
    assert_eq!(
        first.items[1].parent_id.as_ref(),
        Some(&first.items[0].symbol_id)
    );
    let methods = v.structure(&first.next_query("m").unwrap(), &c);
    assert_eq!(methods.items.len(), 2);
    for (item, signature) in methods.items.iter().zip(["run(Long)", "run(String)"]) {
        assert_eq!(item.parent_id.as_ref(), Some(&first.items[1].symbol_id));
        assert_eq!(item.signature.as_deref(), Some(signature));
    }
    assert_ne!(methods.items[0].symbol_id, methods.items[1].symbol_id);
    let last = v.structure(&methods.next_query("end").unwrap(), &c);
    assert_eq!(last.items.len(), 1);
    assert_eq!(last.items[0].name, other);
    assert_ne!(last.items[0].symbol_id, first.items[0].symbol_id);
    assert!(last.next_query("none").is_none());
}
