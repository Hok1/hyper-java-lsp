use hyper_java_lsp::JavaProvider;
use hyper_lsp_core::{Cancellation, LanguageProvider, MemoryHost, Request};
use serde_json::{Value, json};
use std::sync::Arc;

fn main() {
    if std::env::args().nth(1).as_deref() == Some("compare") {
        use hyper_lsp_core::Route;
        let pairs: Vec<(Route, Route)> = serde_json::from_reader(std::io::stdin()).unwrap();
        let results: Vec<_> = pairs
            .iter()
            .map(|(a, b)| [a.compatible(b), b.compatible(a)])
            .collect();
        println!("{}", serde_json::to_string(&results).unwrap());
        return;
    }
    let docs: std::collections::BTreeMap<String, String> =
        serde_json::from_reader(std::io::stdin()).unwrap();
    let base = docs
        .into_iter()
        .map(|(path, text)| (format!("file:///fixture/{path}"), Arc::from(text)))
        .collect();
    let lease = 32_000_000;
    let host = Arc::new(MemoryHost::new("file:///fixture/", lease, 7, base));
    let java = JavaProvider::new("W1", host);
    let h = java.attach("W1", Value::Null, lease).unwrap();
    let r: Request = serde_json::from_value(json!({"contract":"H1","operation":"routes","query":"","workspaceId":"W1","sessionId":"S1","revision":7,"requestId":"g2"})).unwrap();
    let facts = java.routes(&h, &r, &Cancellation::default()).unwrap();
    java.release(&h, None, "done");
    println!("{}", serde_json::to_string_pretty(&facts).unwrap());
}
