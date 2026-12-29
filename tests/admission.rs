use hyper_java_lsp::JavaFacts;
use hyper_lsp_core::{shared::Runtime, *};
use std::sync::Arc;

#[test]
fn pressure_rejects_dense_tree_before_parsing_but_allows_later_navigation() {
    for cap in [100_000_000, 200_000_000] {
        let b = Arc::new(Budget::new(cap));
        {
            let rt = Runtime::new("W", "file:///fixture/", b.clone()).unwrap();
            let j = JavaFacts::install(&rt, 1_000_000).unwrap();
            let s = rt.session("S").unwrap();
            let uri = "file:///fixture/Api.java";
            let dense = format!(
                "interface Api {{{}}}",
                (0..6000)
                    .map(|i| format!("void method{i}(String name);\n"))
                    .collect::<String>()
            );
            rt.apply(&[Change::Saved {
                uri: uri.into(),
                text: dense.clone().into(),
            }])
            .unwrap();
            let c = Cancellation::default();
            let v = s.view(j.analysis(), uri).unwrap();
            let held = b.reserve(cap - b.in_use() - 1_100_000).unwrap();
            let base = b.in_use();
            assert!(matches!(s.facts(&v, &c), Err(Error::BudgetExceeded)));
            assert_eq!(j.parses(), 0);
            assert_eq!(b.in_use(), base);
            drop(held);
            assert!(s.facts(&v, &c).is_ok());
            assert_eq!(j.parses(), 1);
            drop(v);
            rt.apply(&[Change::Edit {
                session: "S".into(),
                document: Document {
                    uri: uri.into(),
                    version: 2,
                },
                text: format!(
                    "class Api {{/*{}*/ void next(){{}}}}",
                    ";".repeat(dense.len())
                )
                .into(),
            }])
            .unwrap();
            let p = j.provider(s.clone());
            let h = p.attach("W", serde_json::Value::Null, 2_000_000).unwrap();
            let held = b.reserve(cap - b.in_use() - 1_500_000).unwrap();
            let r=serde_json::from_value(serde_json::json!({"contract":"H1","operation":"documentSymbol","workspaceId":"W","sessionId":"S","revision":h.revision(),"requestId":"recovery","document":{"uri":uri,"version":2},"limit":20})).unwrap();
            let page = collect(&p, &h, &r, &c);
            assert!(
                page.complete && page.items.iter().any(|i| i.name == "next"),
                "{page:?}"
            );
            drop(held);
        }
        assert_eq!(b.in_use(), 0);
    }
}
