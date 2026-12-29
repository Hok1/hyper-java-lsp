#![cfg(all(windows, feature = "persistent"))]
use hyper_java_lsp::JavaFacts;
use hyper_lsp_core::{hosted::Hosted, shared::Runtime, *};
use serde_json::Value;
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};
struct Cache(PathBuf);
impl Cache {
    fn new() -> Self {
        static ID: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "java-facts-{}-{}",
            std::process::id(),
            ID.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn open(&self, scope: &str) -> Result<Runtime> {
        Runtime::open_cached(
            scope,
            "file:///fixture/",
            Arc::new(Budget::new(32_000_000)),
            &self.0,
            8_000_000,
        )
    }
}
impl Drop for Cache {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap()
    }
}
#[test]
fn sdk_sample_restart() {
    let dir = Cache::new();
    let files = [
        ("pom.xml", include_str!("sample/pom.xml")),
        ("app/pom.xml", include_str!("sample/app/pom.xml")),
        ("api/pom.xml", include_str!("sample/api/pom.xml")),
        (
            "api/src/main/java/Api.java",
            include_str!("sample/api/src/main/java/Api.java"),
        ),
        (
            "app/src/main/java/Caller.java",
            include_str!("sample/app/src/main/java/Caller.java"),
        ),
        (
            "app/src/main/java/Service.java",
            include_str!("sample/app/src/main/java/Service.java"),
        ),
    ];
    let fixture: Value = serde_json::from_str(include_str!("../docs/fixtures.json")).unwrap();
    let mut req: Request = serde_json::from_value(fixture["request"].clone()).unwrap();
    req.document.as_mut().unwrap().uri = "file:///fixture/app/src/main/java/Caller.java".into();
    for (parses, hits) in [(3, 0), (0, 3)] {
        let rt = dir.open("W1").unwrap();
        let java = JavaFacts::install(&rt, 1_000_000).unwrap();
        rt.apply(&files.map(|(path, text)| Change::Saved {
            uri: format!("file:///fixture/{path}"),
            text: text.into(),
        }))
        .unwrap();
        let session = rt.session("S1").unwrap();
        let cancel = Cancellation::default();
        let views = files
            .iter()
            .filter(|(path, _)| path.ends_with(".java"))
            .map(|(path, _)| {
                session
                    .view(java.analysis(), &format!("file:///fixture/{path}"))
                    .unwrap()
            })
            .collect::<Vec<_>>();
        session.facts_batch(&views, &cancel).unwrap();
        assert_eq!(java.parses(), parses);
        assert_eq!(rt.cache_stats().unwrap().hits, hits);
        let java = java.provider(session);
        let h = java.attach("W1", Value::Null, 4_000_000).unwrap();
        req.revision = h.revision();
        let page = collect(&java, &h, &req, &cancel);
        assert_eq!(page.status, Status::Ok, "{page:?}");
        assert_eq!(page.items.len(), 1);
        let item = &page.items[0];
        assert_eq!(item.uri, "file:///fixture/api/src/main/java/Api.java");
        assert_eq!(
            (item.range.start.character, item.range.end.character),
            (21, 24)
        );
        java.release(&h, None, "done");
    }
}
#[test]
fn real_provider_restart() {
    let dir = Cache::new();
    let uri = "file:///fixture/Api.java";
    for (round, expected) in [1, 0, 1, 1, 1, 0].into_iter().enumerate() {
        let rt = dir.open("W").unwrap();
        let java = JavaFacts::install_configured(
            &rt,
            4_000_000,
            if round >= 4 { "changed" } else { "null" },
        )
        .unwrap();
        let text = if round < 2 {
            "interface Api {void run(Long id);}"
        } else {
            "interface Api {void run(String id);}"
        };
        rt.apply(&[Change::Saved {
            uri: uri.into(),
            text: text.into(),
        }])
        .unwrap();
        let mut sessions = vec![];
        for id in ["A", "B"] {
            let p = java.provider(rt.session(id).unwrap());
            let h = p.attach("W", Value::Null, 4_000_000).unwrap();
            let epoch = || h.revision();
            let v = Hosted::new(&h, id, &epoch, Some(&p));
            let q = v.query(
                id,
                Document {
                    uri: uri.into(),
                    version: 1,
                },
                None,
                10,
            );
            let c = Cancellation::default();
            c.cancel();
            assert_eq!(v.structure(&q, &c).status, Status::Cancelled);
            let page = v.structure(&q, &Cancellation::default());
            assert_eq!(
                page.items[1].signature.as_deref(),
                Some(if round < 2 {
                    "run(Long)"
                } else {
                    "run(String)"
                })
            );
            sessions.push((p, h));
        }
        assert_eq!(java.parses(), expected);
        let stats = rt.cache_stats().unwrap();
        assert_eq!(stats.hits, 1 - expected as u64);
        assert_eq!(stats.writes, expected as u64);
        if round == 0 {
            rt.apply(&[Change::Edit {
                session: "A".into(),
                document: Document {
                    uri: uri.into(),
                    version: 2,
                },
                text: "class SecretUnsavedDraft{}".into(),
            }])
            .unwrap();
            let (p, h) = &sessions[0];
            let epoch = || h.revision();
            let v = Hosted::new(h, "A", &epoch, Some(p));
            let q = v.query(
                "draft",
                Document {
                    uri: uri.into(),
                    version: 2,
                },
                None,
                10,
            );
            assert_eq!(
                v.structure(&q, &Cancellation::default()).items[0].name,
                "SecretUnsavedDraft"
            );
            assert_eq!(rt.cache_stats().unwrap().writes, 1);
        }
        if round == 2 {
            rt.invalidate(java.analysis(), &[uri]).unwrap();
        }
    }
    assert!(matches!(dir.open("other-worktree"), Err(Error::Denied)));
    let rt = dir.open("W").unwrap();
    rt.try_revoke().unwrap();
    assert!(rt.session("X").is_err());
}

#[test]
fn route_restart_changes_only_one_saved_file() {
    check_route_restart(false);
}

#[test]
fn batched_java_facts_feed_routes_across_restarts() {
    check_route_restart(true);
}

fn check_route_restart(batch: bool) {
    let dir = Cache::new();
    for (path, parses, hits) in [
        ("/list", 2, 0),
        ("/list", 0, 2),
        ("/new", 1, 1),
        ("/new", 0, 2),
    ] {
        let rt = dir.open("W").unwrap();
        let java = JavaFacts::install(&rt, 4_000_000).unwrap();
        for (name, suffix) in [("A", path), ("B", "/fixed")] {
            rt.apply(&[Change::Saved {
                uri: format!("file:///fixture/{name}.java"),
                text: format!(r#"@RequestMapping("/api") class {name} {{ @GetMapping("{suffix}") void run(){{}} }}"#).into(),
            }]).unwrap();
        }
        let session = rt.session("A").unwrap();
        let uris = ["file:///fixture/B.java", "file:///fixture/A.java"];
        let cancel = Cancellation::default();
        let revision = session.revision();
        if batch {
            let views = uris.map(|uri| session.view(java.analysis(), uri).unwrap());
            let facts = session.facts_batch(&views, &cancel).unwrap();
            assert_eq!(facts.len(), views.len());
            for (view, fact) in views.iter().zip(facts) {
                assert!(Arc::ptr_eq(&fact, &session.facts(view, &cancel).unwrap()));
            }
            assert_eq!(java.parses(), parses);
        }
        let p = java.provider(session.clone());
        let h = p.attach("W", Value::Null, 4_000_000).unwrap();
        let req = serde_json::from_value(serde_json::json!({
            "contract":"H1","operation":"routes","query":"/","workspaceId":"W",
            "sessionId":"A","revision":h.revision(),"requestId":"batch","limit":200
        }))
        .unwrap();
        for _ in 0..2 {
            let rows = p.routes(&h, &req, &Cancellation::default()).unwrap();
            assert_eq!(rows.len(), 2);
            assert_eq!(rows[0].path, format!("/api{path}"));
            assert_eq!(rows[1].path, "/api/fixed");
            assert!(
                rows.iter()
                    .all(|r| r.method == "GET" && r.confidence == Confidence::Exact)
            );
        }
        assert_eq!(java.parses(), parses);
        assert_eq!(rt.cache_stats().unwrap().hits, hits);
        if batch {
            assert!(
                rt.release_saved(&session, revision, &uris, &cancel)
                    .unwrap()
                    > 0
            );
            assert!(h.list().is_empty());
        }
        p.release(&h, None, "done");
    }
}

#[test]
fn released_routes_require_fresh_saved_input() {
    let dir = Cache::new();
    let rt = dir.open("W").unwrap();
    let java = JavaFacts::install(&rt, 4_000_000).unwrap();
    let session = rt.session("A").unwrap();
    let p = java.provider(session.clone());
    let h = p.attach("W", Value::Null, 4_000_000).unwrap();
    let cancel = Cancellation::default();
    let uri = "file:///fixture/Api.java";
    let mut req: Request = serde_json::from_value(serde_json::json!({
        "contract":"H1","operation":"routes","query":"/","workspaceId":"W",
        "sessionId":"A","revision":h.revision(),"requestId":"batch","limit":200
    }))
    .unwrap();
    for (path, parses, hits) in [("/list", 1, 0), ("/list", 1, 1), ("/changed", 2, 1)] {
        let text = format!(r#"class Api {{ @GetMapping("{path}") void list(){{}} }}"#);
        let size = text.len();
        rt.apply(&[Change::Saved {
            uri: uri.into(),
            text: text.into(),
        }])
        .unwrap();
        req.revision = session.revision();
        let rows = p.routes(&h, &req, &cancel).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].path, path);
        assert_eq!(java.parses(), parses);
        assert_eq!(rt.cache_stats().unwrap().hits, hits);
        assert_eq!(
            rt.release_saved(&session, req.revision, &[uri], &cancel),
            Ok(size)
        );
        assert!(matches!(p.routes(&h, &req, &cancel), Err(Error::Stale)));
        req.revision = session.revision();
        assert!(p.routes(&h, &req, &cancel).unwrap().is_empty());
    }
    p.release(&h, None, "done");
}

#[test]
fn scoped_generic_upgrades_only_on_demand() {
    let dir = Cache::new();
    let caller = "class C { static class Box<T> {} lib.Box<String> value; }";
    let use_uri = "file:///fixture/Caller.java";
    let api = "file:///fixture/Box.java";
    let owner = "A".repeat(4100);
    let library =
        format!("package lib; public class Box<T> {{}} class {owner} {{ class Inner {{}} }}");
    let files = || {
        [(use_uri, caller), (api, library.as_str())].map(|(uri, text)| Change::Saved {
            uri: uri.into(),
            text: text.into(),
        })
    };
    let c = Cancellation::default();
    {
        let rt = dir.open("W").unwrap();
        let old = hyper_lsp_core::shared::Analysis {
            provider: "java".into(),
            version: 10,
            config: "java:tree-sitter-java-0.23.5:null".into(),
        };
        // Poison the old namespace so any attempted reuse is observable.
        rt.install(old.clone(), 65536, |_, _, _| Ok(vec![0xff]))
            .unwrap();
        rt.apply(&files()).unwrap();
        let s = rt.session("S").unwrap();
        let views = [use_uri, api].map(|uri| s.view(&old, uri).unwrap());
        assert_eq!(s.facts_batch(&views, &c).unwrap().len(), 2);
        assert_eq!(rt.cache_stats().unwrap().writes, 2);
    }
    for (parses, hits) in [(2, 0), (0, 2)] {
        let rt = dir.open("W").unwrap();
        let java = JavaFacts::install(&rt, 4_000_000).unwrap();
        assert_eq!(java.analysis().version, 11);
        rt.apply(&files()).unwrap();
        let p = java.provider(rt.session("S").unwrap());
        let h = p.attach("W", Value::Null, 4_000_000).unwrap();
        assert_eq!(java.parses(), 0);
        let req=serde_json::from_value(serde_json::json!({"contract":"H1","operation":"typeDefinition","workspaceId":"W","sessionId":"S","revision":h.revision(),"requestId":"type","document":{"uri":use_uri,"version":1},"position":{"line":0,"character":caller.find("value").unwrap()}})).unwrap();
        let page = collect(&p, &h, &req, &c);
        assert_eq!(page.status, Status::Ok, "{page:?}");
        assert!(page.complete);
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].uri, api);
        assert_eq!(page.items[0].confidence, Confidence::Exact);
        assert_eq!(java.parses(), parses);
        assert_eq!(rt.cache_stats().unwrap().hits, hits);
        let hosted = Hosted::new(&h, "S", &|| 1, Some(&p));
        let q = hosted.query(
            "long",
            Document {
                uri: api.into(),
                version: 1,
            },
            None,
            10,
        );
        let structure = hosted.structure(&q, &c);
        assert_eq!(structure.items.len(), 3);
        assert_eq!(structure.items[1].name, owner);
        assert_eq!(structure.items[2].name, "Inner");
        assert_eq!(
            structure.items[2].parent_id.as_ref(),
            Some(&structure.items[1].symbol_id)
        );
        assert_eq!(java.parses(), parses);
    }
}

#[test]
fn direct_v9_upgrade_keeps_roots_and_unsaved_signatures_isolated() {
    const LEFT: &str = "file:///work/left/app/";
    const RIGHT: &str = "file:///work/right/app/";
    let dir = Cache::new();
    let open = |cache: &Cache, root: &str| {
        Runtime::open_cached(
            "W",
            root,
            Arc::new(Budget::new(32_000_000)),
            &cache.0,
            8_000_000,
        )
    };
    let api = format!("{LEFT}Api.java");
    let other = format!("{RIGHT}Api.java");
    let late = format!("{LEFT}Late.java");
    let saved = |uri: &str, text: &str| Change::Saved {
        uri: uri.into(),
        text: text.into(),
    };
    let files = || {
        [
            saved(&api, "interface Api {void run(Long x);}"),
            saved(&late, "interface Late {void load();}"),
        ]
    };
    let c = Cancellation::default();
    {
        let rt = open(&dir, LEFT).unwrap();
        // Match the v9 partition used by 5043ece, with deliberately invalid
        // bytes so any attempt to deserialize it as v11 is observable.
        let old = hyper_lsp_core::shared::Analysis {
            provider: "java".into(),
            version: 9,
            config: "java:tree-sitter-java-0.23.5:null".into(),
        };
        rt.install(old.clone(), 65536, |_, _, _| Ok(vec![0xff]))
            .unwrap();
        rt.apply(&files()).unwrap();
        let session = rt.session("seed").unwrap();
        let views = [&api, &late].map(|uri| session.view(&old, uri).unwrap());
        assert_eq!(session.facts_batch(&views, &c).unwrap().len(), 2);
        assert_eq!(rt.cache_stats().unwrap().writes, 2);
    }
    assert!(matches!(open(&dir, RIGHT), Err(Error::Denied)));
    let check = |session: &Arc<hyper_lsp_core::shared::Session>,
                 java: &JavaFacts,
                 id: &str,
                 uri: &str,
                 version,
                 expected: &str| {
        let p = java.provider(session.clone());
        let h = p.attach("W", Value::Null, 4_000_000).unwrap();
        let epoch = || h.revision();
        let hosted = Hosted::new(&h, id, &epoch, Some(&p));
        let q = hosted.query(
            "structure",
            Document {
                uri: uri.into(),
                version,
            },
            None,
            10,
        );
        let page = hosted.structure(&q, &c);
        assert_eq!(page.status, Status::Ok);
        assert_eq!(page.items[1].signature.as_deref(), Some(expected));
    };
    for cold in [true, false] {
        let rt = open(&dir, LEFT).unwrap();
        let java = JavaFacts::install(&rt, 4_000_000).unwrap();
        assert_eq!(java.analysis().version, 11);
        let clean = rt.session("clean").unwrap();
        assert!(matches!(
            clean.view(java.analysis(), &api),
            Err(Error::Missing)
        ));
        assert_eq!(rt.cache_stats().unwrap().hits, 0);
        rt.apply(&files()).unwrap();
        assert_eq!(java.parses(), 0);
        check(&clean, &java, "clean", &api, 1, "run(Long)");
        assert_eq!(java.parses(), usize::from(cold));
        assert_eq!(rt.cache_stats().unwrap().writes, u64::from(cold));
        check(&clean, &java, "clean", &late, 1, "load()");
        assert_eq!(java.parses(), if cold { 2 } else { 0 });
        assert_eq!(rt.cache_stats().unwrap().hits, if cold { 0 } else { 2 });
        if cold {
            let mut sessions = Vec::new();
            for (id, ty) in [("A", "String"), ("B", "Integer")] {
                sessions.push(rt.session(id).unwrap());
                rt.apply(&[Change::Edit {
                    session: id.into(),
                    document: Document {
                        uri: api.clone(),
                        version: 2,
                    },
                    text: format!("interface Api {{void run({ty} x);}}").into(),
                }])
                .unwrap();
            }
            check(&sessions[0], &java, "A", &api, 2, "run(String)");
            check(&sessions[1], &java, "B", &api, 2, "run(Integer)");
            check(&clean, &java, "clean", &api, 1, "run(Long)");
            assert_eq!(java.parses(), 4);
            assert_eq!(rt.cache_stats().unwrap().writes, 2);
            let sibling = Cache::new();
            let right = open(&sibling, RIGHT).unwrap();
            let right_java = JavaFacts::install(&right, 4_000_000).unwrap();
            right
                .apply(&[saved(&other, "interface Api {void run(Boolean x);}")])
                .unwrap();
            check(
                &right.session("clean").unwrap(),
                &right_java,
                "clean",
                &other,
                1,
                "run(Boolean)",
            );
            assert!(matches!(
                clean.view(java.analysis(), &other),
                Err(Error::Denied)
            ));
        }
    }
}

#[path = "support/navigation.rs"]
mod navigation;

#[test]
fn diagnosed_java_pressure_retries_same_saved_view_and_reopens() {
    use hyper_lsp_core::shared::{BatchFailure, BatchStage};
    let uri = "file:///fixture/Api.java";
    let source: Arc<str> = format!(
        "interface Api {{ {} }}",
        (0..1000)
            .map(|i| format!("void f{i}();\n"))
            .collect::<String>()
    )
    .into();
    let cancel = Cancellation::default();
    for cap in [100_000_000, 200_000_000] {
        let dir = Cache::new();
        let b = Arc::new(Budget::new(cap));
        for cold in [true, false] {
            {
                let rt =
                    Runtime::open_cached("W", "file:///fixture/", b.clone(), &dir.0, 8_000_000)
                        .unwrap();
                let java = JavaFacts::install(&rt, 1_000_000).unwrap();
                rt.apply(&[Change::Saved {
                    uri: uri.into(),
                    text: source.clone(),
                }])
                .unwrap();
                let session = rt.session("S").unwrap();
                let views = [session.view(java.analysis(), uri).unwrap()];
                if cold {
                    let held = b.admit(cap - b.in_use() - 1_100_000).unwrap();
                    assert!(matches!(
                        session.facts_batch_diagnosed(&views, &cancel, 1),
                        Err(BatchFailure {
                            stage: BatchStage::Prepare,
                            error: Error::BudgetExceeded
                        })
                    ));
                    assert_eq!(java.parses(), 0);
                    drop(held);
                }
                let rows = session.facts_batch_diagnosed(&views, &cancel, 1).unwrap();
                assert_eq!(rows.len(), 1);
                assert_eq!(java.parses(), usize::from(cold));
                assert_eq!(rt.cache_stats().unwrap().hits, u64::from(!cold));
            }
            assert_eq!(b.in_use(), 0);
        }
    }
}
