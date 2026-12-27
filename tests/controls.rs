include!("manifest.rs");
#[cfg(all(windows, feature = "persistent"))]
#[test]
fn delivery_controls() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
    const CALL: &str = "file:///fixture/Caller.java";
    struct Input {
        reads: AtomicUsize,
        api: AtomicUsize,
        live: AtomicBool,
        c: Cancellation,
        mode: &'static str,
    }
    impl WorkspaceFiles for Input {
        fn visit(&self, _: &Cancellation, f: &mut dyn FnMut(&str) -> Result<()>) -> Result<()> {
            f(API)?;
            f(CALL)
        }
        fn current(&self) -> bool {
            self.live.load(SeqCst)
        }
        fn read(&self, u: &str) -> Result<Arc<str>> {
            if u == API {
                if self.api.fetch_add(1, SeqCst) == 3 {
                    match self.mode {
                        "end-cancel" => self.c.cancel(),
                        "end-epoch" => self.live.store(false, SeqCst),
                        _ => {}
                    }
                }
                return Files.read(u);
            }
            assert_eq!(u, CALL);
            if self.reads.fetch_add(1, SeqCst) == 1 {
                match self.mode {
                    "cancel"=>self.c.cancel(),
                    "revoke"=>self.live.store(false,SeqCst),
                    "denied"=>return Err(Error::Denied),
                    "utf16"=>return Ok("class Caller {Api api; void f(Long id){\napi.run(id);\naaa\u{1F600}run(id);\n}}".into()),
                    _=>{}
                }
            }
            Ok("class Caller {Api api; void f(Long id){\napi.run(id);\napi.run(id);\n}}".into())
        }
    }
    let mut failures = Vec::new();
    for mode in [
        "valid",
        "cancel",
        "revoke",
        "denied",
        "utf16",
        "foreign",
        "end-cancel",
        "end-epoch",
    ] {
        let rt = Runtime::new("W", "file:///fixture/", Arc::new(Budget::new(32_000_000))).unwrap();
        let java = JavaFacts::install(&rt, 4_000_000).unwrap();
        let c = Cancellation::default();
        let input = Arc::new(Input {
            reads: AtomicUsize::new(0),
            api: AtomicUsize::new(0),
            live: AtomicBool::new(true),
            c: c.clone(),
            mode,
        });
        let p = java.provider_with_files(rt.session("S").unwrap(), input.clone());
        let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
        assert!(h.has_manifest());
        let mut r = request(&h, "references", 0, 20);
        r.limit = Some(200);
        if mode == "foreign" {
            r.session_id = "B".into();
        }
        let mut reply = None;
        p.query(&h, &r, &c, &mut |v| {
            assert!(reply.is_none());
            reply = Some(v)
        });
        let page = reply.unwrap();
        println!(
            "CONTROL {mode} {:?} n={} api={} target={}",
            page.status,
            page.items.len(),
            input.api.load(SeqCst),
            input.reads.load(SeqCst)
        );
        if mode == "valid" {
            assert_eq!(page.status, Status::Ok);
            assert_eq!(page.items.len(), 2);
            if input.reads.load(SeqCst) != 2 {
                failures.push("per-item reads");
            }
        } else {
            if matches!(page.status, Status::Ok | Status::Partial)
                || !page.items.is_empty()
                || page.next_cursor.is_some()
                || page.complete
            {
                failures.push(mode);
            }
        }
    }
    assert!(failures.is_empty(), "{failures:?}");
}
