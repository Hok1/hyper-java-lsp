use super::*;
use hyper_lsp_core::{Budget, shared::WorkspaceFiles};
const URI: &str = "file:///fixture/Z.java";
struct Files;
impl WorkspaceFiles for Files {
    fn visit(&self, _: &Cancellation, f: &mut dyn FnMut(&str) -> Result<()>) -> Result<()> {
        f(URI)
    }
    fn read(&self, _: &str) -> Result<Arc<str>> {
        Ok("class Z implements Api {public void run(){} }".into())
    }
}
#[test]
fn verified_tail_does_not_require_parser_capacity() {
    let path = std::env::temp_dir().join(format!("java-tail-{}", std::process::id()));
    std::fs::create_dir(&path).unwrap();
    let budget = Arc::new(Budget::new(16_000_000));
    {
        let rt = Runtime::open_cached("W", "file:///fixture/", budget.clone(), &path, 8_000_000)
            .unwrap();
        let j = JavaFacts::install(&rt, 4_000_000).unwrap();
        let s = rt.session("S").unwrap();
        let h = s.handle_with_files(Arc::new(Files));
        let c = Cancellation::default();
        h.file_facts("S", j.analysis(), URI, &c).unwrap();
        assert_eq!(rt.cache_stats().unwrap().writes, 1);
        let p = j.provider(s);
        let shared = p.shared.as_ref().unwrap();
        let r=serde_json::from_value(serde_json::json!({"contract":"H1","operation":"implementation","workspaceId":"W","sessionId":"S","revision":h.revision(),"requestId":"x","document":{"uri":"file:///fixture/Api.java","version":1},"position":{"line":0,"character":20},"limit":1})).unwrap();
        let mut method = super::super::MethodScan {
            name: "run".into(),
            owner: "Api".into(),
            zero_arg: true,
            widen: false,
            row_bytes: u64::MAX,
        };
        let held = budget
            .reserve(16_000_000 - budget.in_use() - 1_100_000)
            .unwrap();
        let mut parser = tree_sitter::Parser::new();
        parser
            .set_language(&tree_sitter_java::LANGUAGE.into())
            .unwrap();
        let row = shared
            .method_unit(&h, &r, URI, &c, &mut method, &mut parser)
            .unwrap();
        assert!(row.sites.iter().any(|s| s.name == "run"));
        assert_eq!(j.parses(), 1);
        assert_eq!(rt.cache_stats().unwrap().hits, 1);
        drop(held);
    }
    assert_eq!(budget.in_use(), 0);
    std::fs::remove_dir_all(path).unwrap();
}
