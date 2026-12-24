mod probe;
fn main() {
    let h = hyper_lsp_core::Handle {
        workspace: "W".into(),
        host: probe::host(),
    };
    probe::run(&h, None);
}
