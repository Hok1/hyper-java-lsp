#![cfg(all(windows, feature = "persistent"))]
use hyper_java_lsp::JavaFacts;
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
#[test]
fn scale() {
    let name = std::env::var("CASE").unwrap();
    let stress = name == "stress";
    assert!(stress || name == "hadoop");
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
    assert_eq!(files.paths.len(), if stress { 30000 } else { 12509 });
    let find = |suffix: &str| {
        files
            .paths
            .keys()
            .find(|p| p.ends_with(suffix))
            .unwrap()
            .clone()
    };
    let (api, caller, imp, method, a, b, d) = if stress {
        (
            find("/s/Account.java"),
            find("/s/YCaller.java"),
            find("/s/ZImpl.java"),
            "find",
            2,
            2,
            2,
        )
    } else {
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
    let db = std::env::temp_dir().join(format!("mixed-{name}-{}", std::process::id()));
    std::fs::create_dir(&db).unwrap();
    let c = Cancellation::default();
    let open = || {
        let budget = Arc::new(Budget::new(100_000_000));
        let rt = Runtime::open_cached("W", "file:///fixture/", budget.clone(), &db, 100_000_000)
            .unwrap();
        let j = JavaFacts::install(&rt, 4_000_000).unwrap();
        (budget, rt, j)
    };
    {
        let t = Instant::now();
        let (budget, rt, j) = open();
        let s = rt.session("S").unwrap();
        let inputs = files.paths.keys().map(String::as_str).collect::<Vec<_>>();
        let mut failed = 0;
        for chunk in inputs.chunks(32) {
            let changes = chunk
                .iter()
                .map(|&u| Change::Saved {
                    uri: u.into(),
                    text: files.read(u).unwrap(),
                })
                .collect::<Vec<_>>();
            rt.apply(&changes).unwrap();
            drop(changes);
            let views = chunk
                .iter()
                .filter(|u| u.ends_with(".java"))
                .map(|u| s.view(j.analysis(), u).unwrap())
                .collect::<Vec<_>>();
            if !views.is_empty() {
                if let Err(e) = s.facts_batch(&views, &c) {
                    if failed == 0 {
                        println!(
                            "MIX {name} durable batch denied {e:?} at parse {}",
                            j.parses()
                        );
                    }
                    failed += views.len();
                }
            }
            drop(views);
            rt.release_saved(&s, s.revision(), chunk, &c).unwrap();
        }
        assert!(s.handle().list().is_empty());
        let stats = rt.cache_stats().unwrap();
        println!(
            "MIX {name} cold failed_files={failed} ms={} parses={} writes={} disk={} peak={} denials={}",
            t.elapsed().as_millis(),
            j.parses(),
            stats.writes,
            stats.database_bytes,
            budget.peak(),
            budget.denials()
        );
    }
    let t = Instant::now();
    let (budget, rt, j) = open();
    let session = rt.session("S").unwrap();
    let attach = || {
        let p = j.provider_with_files(session.clone(), files.clone());
        let h = p.attach("W", serde_json::Value::Null, 4_000_000).unwrap();
        (p, h)
    };
    let (p, h) = attach();
    println!("MIX {name} reopen us={}", t.elapsed().as_micros());
    let request = |op: &str, u: &str, pos: Position, rev: u64| -> Request {
        serde_json::from_value(serde_json::json!({"contract":"H1","workspaceId":"W","sessionId":"S","requestId":"probe","revision":rev,"operation":op,"document":{"uri":u,"version":1},"position":pos,"includeDeclaration":false,"limit":200})).unwrap()
    };
    let def = request("definition", &caller, caller_pos, h.revision());
    files.stop.store(files.reads.load(Relaxed) + 100, Relaxed);
    let cancelled = collect(&p, &h, &def, &files.c);
    println!(
        "MIX {name} mid_cancel={:?} items={}",
        cancelled.status,
        cancelled.items.len()
    );
    assert_eq!(cancelled.status, Status::Cancelled);
    assert!(cancelled.items.is_empty());
    let run = |p: &hyper_java_lsp::JavaProvider,
               h: &Handle,
               mut r: Request,
               tag: &str,
               target: &str,
               pos: Position| {
        let t = Instant::now();
        let reads = files.reads.load(Relaxed);
        let mut hits = 0;
        let mut total = 0;
        loop {
            let page = collect(p, h, &r, &c);
            hits += page
                .items
                .iter()
                .filter(|i| {
                    i.uri == target
                        && i.range.start == pos
                        && i.range.end.line == pos.line
                        && i.range.end.character == pos.character + method.len() as u32
                        && i.confidence == Confidence::Exact
                })
                .count();
            total += page.items.len();
            println!(
                "MIX {name} {tag} status={:?} complete={} n={total} exact={hits} us={} reads={} parses={} hits={} peak={} denials={} first={:?}",
                page.status,
                page.complete,
                t.elapsed().as_micros(),
                files.reads.load(Relaxed) - reads,
                j.parses(),
                rt.cache_stats().unwrap().hits,
                budget.peak(),
                budget.denials(),
                page.items
                    .first()
                    .map(|i| (&i.uri, i.range.start, i.confidence))
            );
            if page.next_cursor.is_none() {
                break;
            }
            r.cursor = page.next_cursor;
        }
    };
    let mut ws = def.clone();
    ws.operation = Operation::WorkspaceSymbol;
    ws.position = None;
    ws.document = None;
    ws.query = Some(
        if stress {
            "ZImpl"
        } else {
            "ResourceManagerAdministrationProtocol"
        }
        .into(),
    );
    for i in 0..2 {
        let t = Instant::now();
        let page = collect(&p, &h, &ws, &c);
        let matched = page
            .items
            .iter()
            .filter(|x| {
                x.name == *ws.query.as_ref().unwrap()
                    && matches!(x.kind.as_str(), "class" | "interface")
            })
            .count();
        println!(
            "MIX {name} ws-{i} us={} status={:?} complete={} more={} n={} anchors={matched} parses={}",
            t.elapsed().as_micros(),
            page.status,
            page.complete,
            page.next_cursor.is_some(),
            page.items.len(),
            j.parses()
        );
    }
    for i in 0..3 {
        run(
            &p,
            &h,
            def.clone(),
            &format!("definition-{i}"),
            &api,
            api_pos,
        );
    }
    run(
        &p,
        &h,
        request("implementation", &api, api_pos, h.revision()),
        "impl",
        &imp,
        imp_pos,
    );
    run(
        &p,
        &h,
        request("references", &api, api_pos, h.revision()),
        "refs",
        &caller,
        caller_pos,
    );
    let epoch = || h.revision();
    let editor = Editor::new(&h, "S", &epoch, Some(&p));
    for round in 0..2 {
        for (index, action) in [
            Action::Completion {
                position: Position {
                    character: caller_pos.character + 2,
                    ..caller_pos
                },
                trigger: None,
            },
            Action::SignatureHelp(Position {
                character: caller_pos.character + method.len() as u32 + 1,
                ..caller_pos
            }),
            Action::Hover(caller_pos),
            Action::Diagnostics(Scope::File),
        ]
        .into_iter()
        .enumerate()
        {
            let t = Instant::now();
            let q = editor.query(
                "local",
                Some(Document {
                    uri: caller.clone(),
                    version: 1,
                }),
                action,
                200,
            );
            let page = editor.run(q, &c);
            println!(
                "MIX {name} editor-{index} round={round} ms={} status={:?} n={} first={:?}",
                t.elapsed().as_millis(),
                page.status,
                page.items.len(),
                page.items.first()
            );
        }
    }
    let text = files.read(&api).unwrap();
    rt.apply(&[Change::Edit {
        session: "S".into(),
        document: Document {
            uri: api.clone(),
            version: 2,
        },
        text: format!("\n{text}").into(),
    }])
    .unwrap();
    let stale = collect(&p, &h, &def, &c);
    assert_eq!(stale.status, Status::Stale);
    assert!(stale.items.is_empty());
    let (next, handle) = attach();
    run(
        &next,
        &handle,
        request("definition", &caller, caller_pos, handle.revision()),
        "edit",
        &api,
        Position {
            line: api_pos.line + 1,
            ..api_pos
        },
    );
    let epoch = || handle.revision();
    let editor = Editor::new(&handle, "S", &epoch, Some(&next));
    let t = Instant::now();
    let q = editor.query(
        "changed",
        Some(Document {
            uri: caller.clone(),
            version: 1,
        }),
        Action::Diagnostics(Scope::File),
        200,
    );
    let page = editor.run(q, &c);
    println!(
        "MIX {name} changed_diagnostics us={} status={:?} items={}",
        t.elapsed().as_micros(),
        page.status,
        page.items.len()
    );
    rt.revoke();
    let denied = collect(&next, &handle, &def, &c);
    assert!(denied.items.is_empty() && !denied.complete);
    println!(
        "MIX {name} old={:?} revoked={:?} final_parses={}",
        stale.status,
        denied.status,
        j.parses()
    );
}
