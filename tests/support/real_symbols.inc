use hyper_lsp_core::{
    Budget, Change, Document,
    shared::ProjectionRole,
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
    let mut id = Analysis {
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
    let mut modules = maven::Modules::default();
    let mut contexts = BTreeMap::new();
    for (u, digest) in &files.0 {
        if u.ends_with("/pom.xml") {
            let text = std::fs::read_to_string(format!(
                "{root}/{}",
                u.strip_prefix("file:///fixture/").unwrap()
            ))
            .unwrap();
            roxmltree::Document::parse(&text).unwrap();
            modules.add(u, &text);
            contexts.insert(u.clone(), *digest);
        }
    }
    // Only workspaceSymbol treats Maven inputs as non-producing. All
    // configuration and mapper inputs are evaluated as members.
    let mut classify = |u: &str, d: [u8; 32]| {
        Ok(match contexts.get(u) {
            Some(old) if *old == d => ProjectionRole::VerifiedContext,
            None if !u.ends_with("/pom.xml") && supported(u) => ProjectionRole::Member,
            _ => ProjectionRole::Unknown,
        })
    };
    for wave in 0..3 {
        id.version = if wave == 0 { 1 } else { 2 };
        let warm = wave == 2;
        let counters = Arc::new([const { AtomicUsize::new(0) }; 10]);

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
        let oracle_dir = path.parent().unwrap().join(format!("oracle-{name}"));
        if wave == 1 {
            std::fs::create_dir(&oracle_dir).unwrap();
        }
        let oracle = (wave == 1).then(|| {
            std::sync::Mutex::new(
                queries
                    .iter()
                    .enumerate()
                    .map(|(i, _)| {
                        std::io::BufWriter::new(
                            std::fs::File::create(oracle_dir.join(i.to_string())).unwrap(),
                        )
                    })
                    .collect::<Vec<_>>(),
            )
        });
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
            if wave == 0 {
                out.candidate_keys(&["legacy".into()])?;
                serde_json::to_writer(&mut *out, &unit).map_err(|_| Error::Invalid)?;
                return out.append(&extra);
            }
            let block = pack(uri, &unit, c)?;
            let mut outputs = oracle.as_ref().unwrap().lock().unwrap();
            let mut expected = unit.sites.iter().filter(|s| !s.call);
            let mut keys = std::collections::BTreeSet::from([MARK.to_owned()]);
            let gap = scan(uri, &block, c, |row| {
                let site = expected.next().unwrap();
                assert_eq!(
                    super::super::symbol_value(uri, &row.site()),
                    super::super::symbol_value(uri, site)
                );
                let lower = site.name.to_lowercase();
                for (at, ch) in lower.char_indices() {
                    keys.insert(format!("s:{ch}"));
                    let mut chars = lower[at..].chars();
                    if let (Some(a), Some(b), Some(d)) = (chars.next(), chars.next(), chars.next())
                    {
                        keys.insert(format!("t:{a}{b}{d}"));
                    }
                }
                for (i, q) in queries.iter().enumerate() {
                    if lower.contains(q) {
                        counts[i].fetch_add(1, SeqCst);
                        use std::io::Write;
                        writeln!(outputs[i], "{}", super::super::symbol_value(uri, site)).unwrap();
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
            out.candidate_section(MARK, &block)?;
            serde_json::to_writer(&mut *out, &unit).map_err(|_| Error::Invalid)?;
            out.append(&extra)
        })
        .unwrap();
        let s = rt.session("S").unwrap();
        if !warm {
            let urls = files
                .0
                .keys()
                .filter(|u| !contexts.contains_key(*u))
                .map(String::as_str)
                .collect::<Vec<_>>();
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
            assert_eq!(stats.writes as usize, urls.len());
            println!(
                "MIX wave={wave} contexts={} file_bytes={}",
                contexts.len(),
                std::fs::metadata(path.join("index-v1.sqlite"))
                    .unwrap()
                    .len()
            );
            if wave == 0 {
                let h = s.handle_with_files(files.clone());
                assert!(
                    h.prepare_section("S", &id, MARK, &c, &mut classify)
                        .unwrap()
                        .is_none()
                );
            }
            continue;
        }
        let h = s.handle_with_files(files.clone());
        let open = begin.elapsed();
        let scope = h
            .prepare_section("S", &id, MARK, &c, &mut classify)
            .unwrap()
            .unwrap();
        println!(
            "MIX reopen_ms={} calibrated_ms={} lease={}",
            open.as_millis(),
            begin.elapsed().as_millis(),
            budget.in_use()
        );
        for round in 0..3 {
            for (i, term) in queries.iter().enumerate() {
                use std::io::BufRead;
                let mut oracle = (round == 2).then(|| {
                    std::io::BufReader::new(
                        std::fs::File::open(oracle_dir.join(i.to_string())).unwrap(),
                    )
                    .lines()
                });
                let start = Instant::now();
                let mut ch = term.chars();
                let keys = match (ch.next(), ch.next(), ch.next()) {
                    (Some(a), Some(b), Some(d)) => vec![format!("t:{a}{b}{d}"), "gap".into()],
                    (Some(a), _, _) => vec![format!("s:{a}"), "gap".into()],
                    _ => vec![MARK.into()],
                };
                let q = CandidateQuery {
                    session: "S",
                    revision: h.revision(),
                    analysis: &id,
                    proven_keys: Some(&keys),
                };
                let mut plan = h.plan_projection(&scope, MARK, q, &c).unwrap().unwrap();
                let mut counts = 0usize;
                let (mut visits, mut bytes, mut lease, mut first, mut page, mut prev, mut gap) =
                    (0, 0, 0, None, None, String::new(), false);
                let size = if round == 1 { 150 } else { 100 };
                let mut buffer = Vec::with_capacity(size);
                loop {
                    let more = h
                        .next_section(&scope, &mut plan, &c, &mut |uri, payload| {
                            assert!(prev.as_str() < uri);
                            prev = uri.into();
                            let Projected::Saved(data) = payload else {
                                panic!()
                            };
                            visits += 1;
                            bytes += data.len();
                            lease = lease.max(budget.in_use());
                            gap |= scan(uri, data, &c, |row| {
                                if row.name.to_lowercase().contains(term) {
                                    let value = super::super::symbol_value(uri, &row.site());
                                    if let Some(lines) = oracle.as_mut() {
                                        assert_eq!(
                                            lines.next().unwrap().unwrap(),
                                            value.to_string()
                                        );
                                    }
                                    buffer.push(
                                        serde_json::from_value::<hyper_lsp_core::Item>(value)
                                            .unwrap(),
                                    );
                                    counts += 1;
                                    if buffer.len() == size {
                                        buffer.clear();
                                    }
                                }
                                Ok(())
                            })?;
                            Ok(())
                        })
                        .unwrap();
                    if counts != 0 {
                        first.get_or_insert(start.elapsed().as_micros());
                    }
                    if counts >= size || !more {
                        page.get_or_insert(start.elapsed().as_micros());
                    }
                    if !more {
                        break;
                    }
                }
                let elapsed = start.elapsed().as_micros();
                if let Some(mut lines) = oracle {
                    assert!(lines.next().is_none());
                }
                println!(
                    "MIX r={round} term={term:?} matched={counts} visits={visits} bytes={bytes} first={first:?} page={page:?} total={elapsed} lease={lease} gap={gap} tail={}",
                    buffer.len()
                );
            }
        }
        let q = CandidateQuery {
            session: "S",
            revision: h.revision(),
            analysis: &id,
            proven_keys: Some(&[MARK.into()]),
        };
        let mut plan = h.plan_projection(&scope, MARK, q, &c).unwrap().unwrap();
        files.1.store(false, SeqCst);
        assert!(
            h.next_section(&scope, &mut plan, &c, &mut |_, _| panic!())
                .is_err()
        );
        let stats = rt.cache_stats().unwrap();
        println!(
            "MIX full_hits={} writes={} file={} retired=true",
            stats.hits,
            stats.writes,
            std::fs::metadata(path.join("index-v1.sqlite"))
                .unwrap()
                .len()
        );
        assert_eq!(stats.hits, 0);
        assert_eq!(stats.writes, 0);
    }
}
