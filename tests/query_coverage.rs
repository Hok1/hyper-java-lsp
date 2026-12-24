#[path = "support/query_coverage.rs"]
pub mod coverage;
use coverage::{Expected, check};
use hyper_java_lsp::JavaProvider;
use hyper_lsp_core::*;
use serde_json::Value;
use std::sync::Arc;
const API: &str = "file:///fixture/Api.java";
const RUN: Range = Range {
    start: Position {
        line: 0,
        character: 21,
    },
    end: Position {
        line: 0,
        character: 24,
    },
};
fn setup(extra: &str) -> (JavaProvider, Handle, Request) {
    let f: Value = serde_json::from_str(include_str!("../docs/fixtures.json")).unwrap();
    let mut docs: std::collections::BTreeMap<_, _> = ["Api.java", "Caller.java"]
        .into_iter()
        .map(|k| {
            (
                format!("file:///fixture/{k}"),
                Arc::from(f["documents"][k].as_str().unwrap()),
            )
        })
        .collect();
    docs.insert("file:///fixture/Other.java".into(), Arc::from(extra));
    let p = JavaProvider::new(
        "W1",
        Arc::new(MemoryHost::new("file:///fixture/", 1_000_000, 7, docs)),
    );
    let h = p.attach("W1", Value::Null, 1_000_000).unwrap();
    (p, h, serde_json::from_value(f["request"].clone()).unwrap())
}
#[test]
fn direct_until_the_dependency_on_the_path_disappears() {
    let (p, h, mut r) = setup("import absent.Lib; class Other { Lib lib; }");
    let c = Cancellation::default();
    check(&r, &collect(&p, &h, &r, &c), Expected::Direct(API, RUN)).unwrap();
    r.revision = p
        .apply(&h, &[Change::Deleted { uri: API.into() }])
        .unwrap()
        .revision;
    r.request_id = "missing".into();
    let page = collect(&p, &h, &r, &c);
    check(&r, &page, Expected::Unresolved).unwrap();
    assert!(page.items.is_empty());
}
#[test]
fn missing_static_competitor_cannot_be_hidden_by_import_order() {
    for imports in [
        "import static absent.Other.run; import static local.Api.run;",
        "import static local.Api.run; import static absent.Other.run;",
    ] {
        let (p, h, mut r) = setup("class Other {}");
        r.revision = p
            .apply(
                &h,
                &[
                    Change::Saved {
                        uri: API.into(),
                        text: "package local; public class Api { public static void run(){} }"
                            .into(),
                    },
                    Change::Saved {
                        uri: r.document.as_ref().unwrap().uri.clone(),
                        text: format!("{imports}\nclass C {{void f(){{run();}}}}").into(),
                    },
                ],
            )
            .unwrap()
            .revision;
        r.position = Some(Position {
            line: 1,
            character: 18,
        });
        let a = collect(&p, &h, &r, &Cancellation::default());
        check(&r, &a, Expected::Competition).unwrap();
        assert_eq!(a.items.len(), 1);
        assert_eq!(a.items[0].confidence, Confidence::Inferred);
    }
}
#[test]
fn malformed_other_source_only_blocks_enumeration() {
    let (p, h, r) = setup("class Other { void unfinished(Api api){ api.");
    let c = Cancellation::default();
    let local = collect(&p, &h, &r, &c);
    for operation in [Operation::WorkspaceSymbol, Operation::References] {
        let mut global = r.clone();
        global.operation = operation;
        global.request_id = format!("{operation:?}");
        if operation == Operation::WorkspaceSymbol {
            global.document = None;
            global.position = None;
            global.query = Some("run".into());
        } else {
            global.include_declaration = Some(false);
        }
        let page = collect(&p, &h, &global, &c);
        coverage::check_pair((&r, &local), (&global, &page), API, RUN).unwrap();
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].confidence, Confidence::Exact);
    }
}
#[test]
fn unresolved_argument_preserves_both_overloads() {
    let (p, h, mut r) = setup("class Other {}");
    r.revision = p
        .apply(
            &h,
            &[
                Change::Saved {
                    uri: API.into(),
                    text: "interface Api {void run(Long n);void run(String s);}".into(),
                },
                Change::Saved {
                    uri: r.document.as_ref().unwrap().uri.clone(),
                    text: "class Caller { Api api; void go(){ api.run(unknown); } }".into(),
                },
            ],
        )
        .unwrap()
        .revision;
    let a = collect(&p, &h, &r, &Cancellation::default());
    check(&r, &a, Expected::Competition).unwrap();
    assert_eq!(
        a.items
            .iter()
            .map(|i| i.range.start.character)
            .collect::<Vec<_>>(),
        [20, 37]
    );
    assert!(a.items.iter().all(|i| i.confidence == Confidence::Inferred));
}
