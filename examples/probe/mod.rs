use hyper_lsp_core::{hosted::*, *};
use std::sync::Arc;
pub fn host() -> Arc<MemoryHost> {
    let src = std::env::args().nth(1).expect("source");
    Arc::new(MemoryHost::new(
        "file:///probe/",
        4000000,
        7,
        [("file:///probe/Test.java".into(), Arc::from(src))]
            .into_iter()
            .collect(),
    ))
}
pub fn run(h: &Handle, p: Option<&dyn HostedProvider>) {
    let v = Hosted::new(h, "S", &|| 1, p);
    let q = v.query(
        "probe",
        Document {
            uri: "file:///probe/Test.java".into(),
            version: 1,
        },
        None,
        50,
    );
    let c = Cancellation::default();
    println!(
        "{} {}",
        v.structure(&q, &c).items.len(),
        v.relations(&q, &c).items.len()
    );
}
