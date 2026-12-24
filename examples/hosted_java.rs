mod probe;
use hyper_lsp_core::LanguageProvider;
fn main() {
    let java = hyper_java_lsp::JavaProvider::new("W", probe::host());
    let h = java.attach("W", serde_json::Value::Null, 4000000).unwrap();
    probe::run(&h, Some(&java));
    java.release(&h, None, "done");
}
