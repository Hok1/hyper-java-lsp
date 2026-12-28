use hyper_java_lsp::JavaFacts;
use hyper_lsp_core::{
    shared::{Runtime, WorkspaceFiles},
    *,
};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering::Relaxed},
};

const MID: &str = "file:///fixture/Mid.java";
const ROOT: &str = "file:///fixture/";
const API: &str = "file:///fixture/Api.java";
const TAIL: &str = "file:///fixture/Z.java";
const EXTRA: &str = "file:///fixture/Y.java";
#[derive(Default)]
struct Work {
    reads: usize,
    bytes: usize,
    visits: usize,
    entries: usize,
    unrelated: usize,
}
struct Host {
    noise: usize,
    expanded: bool,
    lost: AtomicBool,
    work: Mutex<Work>,
}
impl WorkspaceFiles for Host {
    fn trusted_epoch(&self) -> Option<u64> {
        self.current().then_some(1)
    }
    fn current(&self) -> bool {
        !self.lost.load(Relaxed)
    }
    fn visit(&self, c: &Cancellation, f: &mut dyn FnMut(&str) -> Result<()>) -> Result<()> {
        self.work.lock().unwrap().visits += 1;
        if self.lost.load(Relaxed) {
            return Err(Error::Stale);
        }
        let mut emit = |uri: &str| {
            if c.cancelled() {
                return Err(Error::Cancelled);
            }
            self.work.lock().unwrap().entries += 1;
            f(uri)
        };
        emit(API)?;
        for i in 0..self.noise {
            emit(&format!("{ROOT}F{i:05}.java"))?;
        }
        emit(MID)?;
        if self.expanded {
            emit(EXTRA)?;
        }
        emit(TAIL)
    }
    fn read(&self, u: &str) -> Result<Arc<str>> {
        let mut work = self.work.lock().unwrap();
        work.reads += 1;
        if self.lost.load(Relaxed) {
            return Err(Error::Stale);
        }
        let text = match u {
            API => "interface Api {void run();}",
            MID => "abstract class Mid implements Api {}",
            TAIL => "class Z extends Mid {public void run(){}}",
            EXTRA if self.expanded => "class Y extends Mid {public void run(){}}",
            _ if u.starts_with("file:///fixture/F") => {
                work.unrelated += 1;
                let name = u.rsplit('/').next().unwrap().trim_end_matches(".java");
                let text: Arc<str> = format!("class {name} extends Other {{}}").into();
                work.bytes += text.len();
                return Ok(text);
            }
            _ => return Err(Error::Denied),
        };
        work.bytes += text.len();
        Ok(text.into())
    }
}

#[test]
fn tail_pages_survive_scale_and_a_lost_inventory_cannot_replay_a_page() {
    let mut violations = Vec::new();
    let mut work_by_graph = std::collections::BTreeMap::new();
    for noise in [100, 10000] {
        for expanded in [false, true] {
            let dir = std::env::current_dir()
                .unwrap()
                .join(format!("target/edges-{noise}-{expanded}"));
            std::fs::create_dir(&dir).unwrap();
            for reopened in [false, true] {
                let rt = Runtime::open_managed(
                    "W",
                    ROOT,
                    Arc::new(Budget::new(64_000_000)),
                    &dir,
                    3 << 30,
                )
                .unwrap();
                let j = JavaFacts::install(&rt, 1_000_000).unwrap();
                let session = rt.session("S").unwrap();
                let files = Arc::new(Host {
                    noise,
                    expanded,
                    lost: false.into(),
                    work: Mutex::default(),
                });
                let c = Cancellation::default();
                if !reopened {
                    let mut paths = Vec::new();
                    files
                        .visit(&c, &mut |u| {
                            paths.push(u.to_owned());
                            Ok(())
                        })
                        .unwrap();
                    for chunk in paths.chunks(32) {
                        let names = chunk.iter().map(String::as_str).collect::<Vec<_>>();
                        rt.apply(
                            &names
                                .iter()
                                .map(|u| Change::Saved {
                                    uri: u.to_string(),
                                    text: files.read(u).unwrap(),
                                })
                                .collect::<Vec<_>>(),
                        )
                        .unwrap();
                        let rev = session.revision();
                        let views = names
                            .iter()
                            .map(|u| session.view(j.analysis(), u).unwrap())
                            .collect::<Vec<_>>();
                        drop(session.facts_batch(&views, &c).unwrap());
                        drop(views);
                        rt.release_saved(&session, rev, &names, &c).unwrap();
                    }
                }
                let mut p = j.provider_with_files(session.clone(), files.clone());
                let calibration = std::time::Instant::now();
                p.calibrate(session.clone(), files.clone(), &c, false)
                    .unwrap();
                println!(
                    "CALIBRATION reopened={reopened} noise={noise} expanded={expanded} us={} parses={} db={}",
                    calibration.elapsed().as_micros(),
                    j.parses(),
                    rt.cache_stats().unwrap().database_bytes
                );
                if reopened {
                    assert_eq!(j.parses(), 0);
                }
                let h = p.attach("W", serde_json::Value::Null, 1_000_000).unwrap();
                let initial: Request = serde_json::from_value(serde_json::json!({
                    "contract":"H1","operation":"implementation","workspaceId":"W","sessionId":"S",
                    "revision":h.revision(),"requestId":"tail","document":{"uri":API,"version":1},
                    "position":{"line":0,"character":20},"limit":1,"includeDeclaration":false
                }))
                .unwrap();
                let c = Cancellation::default();
                let mut late = initial.clone();
                for round in 0..2 {
                    let mut query = initial.clone();
                    let expected = if expanded {
                        vec![EXTRA, TAIL]
                    } else {
                        vec![TAIL]
                    };
                    for (i, uri) in expected.iter().enumerate() {
                        *files.work.lock().unwrap() = Work::default();
                        let before = j.parses();
                        let now = std::time::Instant::now();
                        let page = collect(&p, &h, &query, &c);
                        let us = now.elapsed().as_micros();
                        let work = std::mem::take(&mut *files.work.lock().unwrap());
                        println!(
                            "TRACE noise={noise} expanded={expanded} round={round} page={i} calls={} bytes={} visits={} entries={} unrelated={} parses={} us={us}",
                            work.reads,
                            work.bytes,
                            work.visits,
                            work.entries,
                            work.unrelated,
                            j.parses() - before
                        );
                        assert_eq!(page.status, Status::Ok, "{page:?}");
                        assert!(page.complete);
                        assert_eq!(page.items.len(), 1);
                        let item = &page.items[0];
                        assert_eq!(item.uri, *uri);
                        assert_eq!(item.confidence, Confidence::Exact);
                        assert_eq!(
                            (
                                item.range.start.line,
                                item.range.start.character,
                                item.range.end.character
                            ),
                            (0, 33, 36)
                        );
                        assert_eq!(page.next_cursor.is_some(), i + 1 < expected.len());
                        query.cursor = page.next_cursor;
                        if query.cursor.is_some() {
                            late = query.clone();
                        }
                        let measured = (
                            work.reads,
                            work.bytes,
                            work.visits,
                            work.entries,
                            j.parses() - before,
                        );
                        assert_eq!(
                            *work_by_graph.entry((expanded, i)).or_insert(measured),
                            measured
                        );
                        if work.visits > 0
                            || work.entries > 0
                            || work.unrelated > 0
                            || j.parses() != before
                        {
                            violations.push((noise, expanded, i));
                        }
                    }
                }
                let old = collect(&p, &h, &late, &c);
                assert_eq!(old.items[0].uri, TAIL);
                let delivery = Delivery::begin(&h, &late, &c);
                *files.work.lock().unwrap() = Work::default();
                files.lost.store(true, Relaxed);
                let rejected = delivery.finish(old);
                assert_eq!(rejected.status, Status::Stale);
                assert!(
                    !rejected.complete
                        && rejected.items.is_empty()
                        && rejected.next_cursor.is_none()
                );
                let refused = collect(&p, &h, &late, &c);
                assert_ne!(refused.status, Status::Ok, "{refused:?}");
                assert!(
                    refused.items.is_empty() && refused.next_cursor.is_none() && !refused.complete,
                    "{refused:?}"
                );
                assert_eq!(files.work.lock().unwrap().bytes, 0);
                assert_eq!(files.work.lock().unwrap().reads, 0);
                if !reopened {
                    continue;
                }
                rt.try_revoke().unwrap();
                files.lost.store(false, Relaxed); // the revoked Runtime must reject even a live host
                let denied = collect(&p, &h, &initial, &c);
                assert_ne!(denied.status, Status::Ok);
                assert!(denied.items.is_empty() && denied.next_cursor.is_none());
                assert_eq!(files.work.lock().unwrap().reads, 0);
                println!(
                    "LOST noise={noise} expanded={expanded} late={:?} retry={:?} revoked={:?} calls=0",
                    rejected.status, refused.status, denied.status
                );
                assert_eq!(files.work.lock().unwrap().bytes, 0);
            }
        }
    }
    assert!(
        violations.is_empty(),
        "full work despite exact endpoints: {violations:?}"
    );
}
