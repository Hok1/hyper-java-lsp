use hyper_lsp_core::{
    Budget, Change, Document,
    shared::{Analysis, CandidateQuery, Projected, Runtime, WorkspaceFiles},
};
use std::{
    sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst},
    time::Instant,
};
const MARK: &str = "java/symbol-fixture/v1";
struct Manifest(BTreeMap<String, [u8; 32]>, AtomicBool);
impl WorkspaceFiles for Manifest {
    fn visit(&self, c: &Cancellation, f: &mut dyn FnMut(&str) -> Result<()>) -> Result<()> {
        for u in self.0.keys() {
            if c.cancelled() {
                return Err(Error::Cancelled);
            }
            f(u)?;
        }
        Ok(())
    }
    fn read(&self, _: &str) -> Result<Arc<str>> {
        panic!("unexpected saved read")
    }
    fn trusted_epoch(&self) -> Option<u64> {
        self.1.load(SeqCst).then_some(1)
    }
    fn authorized_digest(&self, u: &str, e: u64) -> Result<Option<[u8; 32]>> {
        if self.trusted_epoch() != Some(e) {
            return Err(Error::Stale);
        }
        Ok(Some(*self.0.get(u).ok_or(Error::Denied)?))
    }
}
#[test]
#[ignore]
fn symbol_projection_real() {
    let name = std::env::var("CASE").unwrap();
    let root = format!("target/real/{name}");
    let path = std::env::current_dir()
        .unwrap()
        .join(format!("target/db-{name}"));
    std::fs::create_dir(&path).unwrap();
    let stamps = std::fs::read(format!("{root}.bin")).unwrap();
    let inputs = std::fs::read_to_string(format!("{root}.txt")).unwrap();
    assert_eq!(inputs.lines().count() * 32, stamps.len());
    let files = Arc::new(Manifest(
        inputs
            .lines()
            .zip(stamps.chunks_exact(32))
            .map(|(p, d)| (format!("file:///fixture/{p}"), d.try_into().unwrap()))
            .collect(),
        true.into(),
    ));
    let id = Analysis {
        provider: "java-symbol-fixture".into(),
        version: 1,
        config: "isolated".into(),
    };
    let c = Cancellation::default();
    let queries = [
        "",
        "a",
        "get",
        "fsnamesystem",
        "sysuser",
        "__no_such_symbol__",
    ];
    let counters = Arc::new([const { AtomicUsize::new(0) }; 10]);
    for warm in [false, true] {
        let begin = Instant::now();
        let budget = Arc::new(Budget::new(100_000_000));
        let rt = Runtime::open_managed(
            "W",
            "file:///fixture/",
            budget.clone(),
            &path,
            3 * 1024 * 1024 * 1024,
        )
        .unwrap();
        let counts = counters.clone();
        rt.install_elastic(id.clone(), move |uri, text, c, out| {
            assert!(!warm);
            let _work = out.scratch(4_000_000)?;
            let mut parser = Parser::new();
            parser
                .set_language(&tree_sitter_java::LANGUAGE.into())
                .unwrap();
            let (unit, extra) = if uri.ends_with(".java") {
                let tree = parser.parse(text, None).unwrap();
                let unit = crate::java::from_tree(&tree, text);
                let views = views::from_tree(
                    Document {
                        uri: uri.into(),
                        version: 0,
                    },
                    text,
                    c,
                    &tree,
                )
                .unwrap();
                (unit, serde_json::to_vec(&views).unwrap())
            } else {
                (source(&mut parser, uri, text), vec![])
            };
            let block = pack(uri, &unit, c)?;
            let mut expected = unit.sites.iter().filter(|s| !s.call);
            let mut keys = std::collections::BTreeSet::from([MARK.to_owned()]);
            let gap = scan(uri, &block, c, |row| {
                let site = expected.next().unwrap();
                assert_eq!(
                    super::super::symbol_value(uri, &row.site()),
                    super::super::symbol_value(uri, site)
                );
                let lower = site.name.to_lowercase();
                for ch in lower.chars() {
                    keys.insert(format!("s:{ch}"));
                }
                for (i, q) in queries.iter().enumerate() {
                    if lower.contains(q) {
                        counts[i].fetch_add(1, SeqCst);
                    }
                }
                Ok(())
            })?;
            assert!(expected.next().is_none());
            assert_eq!(gap, unit.syntax_gap);
            if gap {
                keys.insert("gap".into());
                counts[9].fetch_add(1, SeqCst);
            }
            counts[6].fetch_add(block.len(), SeqCst);
            counts[7].fetch_max(block.len(), SeqCst);
            counts[8].fetch_add(1, SeqCst);
            out.candidate_keys(&keys.into_iter().collect::<Vec<_>>())?;
            out.append(&(block.len() as u32).to_le_bytes())?;
            out.append(&block)?;
            serde_json::to_writer(&mut *out, &unit).map_err(|_| Error::Invalid)?;
            out.append(&extra)
        })
        .unwrap();
        let s = rt.session("S").unwrap();
        if !warm {
            let urls = files.0.keys().map(String::as_str).collect::<Vec<_>>();
            for group in urls.chunks(16) {
                let changes = group
                    .iter()
                    .map(|u| Change::Saved {
                        uri: u.to_string(),
                        text: std::fs::read_to_string(format!(
                            "{root}/{}",
                            u.strip_prefix("file:///fixture/").unwrap()
                        ))
                        .unwrap()
                        .into(),
                    })
                    .collect::<Vec<_>>();
                rt.apply(&changes).unwrap();
                drop(changes);
                let requests = group
                    .iter()
                    .map(|u| s.view(&id, u).unwrap())
                    .collect::<Vec<_>>();
                s.facts_batch(&requests, &c).unwrap();
                drop(requests);
                rt.release_saved(&s, s.revision(), group, &c).unwrap();
            }
            let stats = rt.cache_stats().unwrap();
            println!(
                "MIX cold_ms={} writes={} database={} counts={:?}",
                begin.elapsed().as_millis(),
                stats.writes,
                stats.database_bytes,
                counters
            );
            assert_eq!(stats.writes as usize, files.0.len());
            continue;
        }
        let h = s.handle_with_files(files.clone());
        let open = begin.elapsed();
        let scope = h.prepare_projection("S", &id, MARK, &c).unwrap().unwrap();
        println!(
            "MIX reopen_ms={} calibrated_ms={} lease={}",
            open.as_millis(),
            begin.elapsed().as_millis(),
            budget.in_use()
        );
        for round in 0..2 {
            for (i, term) in queries.iter().enumerate() {
                let keys = match term.chars().next() {
                    None => vec![MARK.to_string()],
                    Some(ch) => vec![format!("s:{ch}"), "gap".to_string()],
                };
                let q = CandidateQuery {
                    session: "S",
                    revision: h.revision(),
                    analysis: &id,
                    proven_keys: Some(&keys),
                };
                let start = Instant::now();
                let (
                    mut matched,
                    mut gaps,
                    mut calls,
                    mut bytes,
                    mut first,
                    mut prior,
                    mut disorder,
                ) = (0, 0, 0, 0, None, String::new(), 0);
                let mut lease = 0;
                assert!(
                    h.visit_projected(&scope, MARK, q, &c, &mut |uri, value| {
                        if prior.as_str() > uri {
                            disorder += 1;
                        }
                        prior = uri.into();
                        let Projected::Saved(data) = value else {
                            panic!()
                        };
                        calls += 1;
                        bytes += data.len();
                        lease = lease.max(budget.in_use());
                        let n = u32::from_le_bytes(data[..4].try_into().unwrap()) as usize;
                        let gap = scan(uri, &data[4..4 + n], &c, |row| {
                            if row.name.to_lowercase().contains(term) {
                                matched += 1;
                                if matched == 100 {
                                    first = Some(start.elapsed().as_micros());
                                }
                            }
                            Ok(())
                        })?;
                        gaps += usize::from(gap);
                        Ok(())
                    })
                    .unwrap()
                );
                println!(
                    "MIX round={round} query={term:?} hits={matched} gaps={gaps} calls={calls} payload={bytes} at100_us={first:?} full_us={} lease={lease} disorder={disorder}",
                    start.elapsed().as_micros()
                );
                assert_eq!(matched, counters[i].load(SeqCst));
                assert_eq!(gaps, counters[9].load(SeqCst));
            }
        }
        files.1.store(false, SeqCst);
        let q = CandidateQuery {
            session: "S",
            revision: h.revision(),
            analysis: &id,
            proven_keys: Some(&[MARK.into()]),
        };
        assert!(
            h.visit_projected(&scope, MARK, q, &c, &mut |_, _| panic!())
                .is_err()
        );
        println!("MIX hits={} retired=true", rt.cache_stats().unwrap().hits);
    }
}
