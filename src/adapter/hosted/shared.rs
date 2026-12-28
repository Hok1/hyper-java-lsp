use super::{JavaProvider, Unit, views};
use hyper_lsp_core::{
    Cancellation, Document, Error, Handle, Result,
    shared::{Analysis, Runtime, Session},
};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

// Compute the section offsets without allocating a second serialized payload.
struct Count<'a>(usize, &'a Cancellation);
impl std::io::Write for Count<'_> {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        if self.1.cancelled() {
            return Err(std::io::ErrorKind::Other.into());
        }
        self.0 = self
            .0
            .checked_add(b.len())
            .ok_or(std::io::ErrorKind::Other)?;
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
impl Count<'_> {
    fn through(&mut self, data: &impl serde::Serialize) -> Result<u32> {
        serde_json::to_writer(&mut *self, data).map_err(|_| {
            if self.1.cancelled() {
                Error::Cancelled
            } else {
                Error::BudgetExceeded
            }
        })?;
        u32::try_from(self.0).map_err(|_| Error::BudgetExceeded)
    }
}

/// Install once per authorized runtime. Registration is separate from session attachment.
pub struct JavaFacts {
    working_bytes: usize,
    store_limit: u64,
    analysis: Analysis,
    mapper_analysis: Analysis,
    mapper_calls: Arc<AtomicUsize>,
    parses: Arc<AtomicUsize>,
    extractions: Arc<AtomicUsize>,
}
fn require_java_parser_budget(working_bytes: usize) -> Result<()> {
    if working_bytes < 65536 {
        return Err(Error::BudgetExceeded);
    }
    Ok(())
}
impl JavaFacts {
    pub fn install(rt: &Runtime, working_bytes: usize) -> Result<Self> {
        Self::install_configured(rt, working_bytes, "null")
    }
    /// Stable, non-secret identity for the active Java extraction configuration.
    pub fn install_configured(rt: &Runtime, working_bytes: usize, config: &str) -> Result<Self> {
        if config.trim().is_empty() || config.len() > 256 {
            return Err(Error::Invalid);
        }
        let analysis = Analysis {
            provider: "java".into(),
            version: 11,
            config: format!("java:direct3:tree-sitter-java-0.23.5:{config}"),
        };
        let parses = Arc::new(AtomicUsize::new(0));
        let calls = parses.clone();
        let extractions = Arc::new(AtomicUsize::new(0));
        let full = extractions.clone();
        rt.install_elastic(analysis.clone(), move |uri, text, c, out| {
            if !uri.ends_with(".java") {
                return Err(Error::Invalid);
            }
            require_java_parser_budget(working_bytes)?;
            if c.cancelled() {
                return Err(Error::Cancelled);
            }
            let _work = out.scratch(working_bytes)?;
            let mut parser = tree_sitter::Parser::new();
            parser
                .set_language(&tree_sitter_java::LANGUAGE.into())
                .map_err(|_| Error::Invalid)?;
            calls.fetch_add(1, Ordering::Relaxed);
            full.fetch_add(1, Ordering::Relaxed);
            #[cfg(test)]
            let parse_timer = crate::route_probe::start("tree");
            let tree = parser.parse(text, None).ok_or(Error::Unavailable)?;
            #[cfg(test)]
            drop(parse_timer);
            let mut unit = crate::java::from_tree(&tree, text);
            if c.cancelled() {
                return Err(Error::Cancelled);
            }
            #[cfg(test)]
            let decl_timer = crate::route_probe::start("declarations");
            let file = views::from_tree(
                Document {
                    uri: uri.into(),
                    version: 0,
                },
                text,
                c,
                &tree,
            )
            .map_err(|_| {
                if c.cancelled() {
                    Error::Cancelled
                } else {
                    Error::Invalid
                }
            })?;
            #[cfg(test)]
            drop(decl_timer);
            #[cfg(all(windows, feature = "persistent"))]
            if out.wants_candidate_keys() {
                out.candidate_keys(&inline_keys(&unit, &file)?)?;
            }
            drop(tree);
            // Separate sections so a structure query never needs to materialize a Unit.
            #[cfg(test)]
            let _timer = crate::route_probe::start("encode");
            let routes = std::mem::take(&mut unit.routes);
            let mut count = Count(8, c);
            let routes_end = count.through(&routes)?;
            let boundary = count.through(&unit)?;
            let size = count.through(&file)?;
            out.reserve_output(size as usize)?;
            out.append(&boundary.to_le_bytes())?;
            out.append(&routes_end.to_le_bytes())?;
            // Core checks the writer's sticky error before the closure result.
            // A failed append therefore preserves Cancelled or BudgetExceeded.
            serde_json::to_writer(&mut *out, &routes).map_err(|_| Error::Invalid)?;
            serde_json::to_writer(&mut *out, &unit).map_err(|_| Error::Invalid)?;
            drop(unit);
            serde_json::to_writer(out, &file).map_err(|_| Error::Invalid)
        })?;
        let mapper_analysis = Analysis {
            provider: "java-mybatis".into(),
            version: 1,
            // Hosted keys only changed on Java sources. Preserve the existing
            // Mapper partition, including its user configuration suffix.
            config: format!("java:direct1:tree-sitter-java-0.23.5:{config}"),
        };
        let mapper_calls = Arc::new(AtomicUsize::new(0));
        let xml_calls = mapper_calls.clone();
        rt.install_elastic(mapper_analysis.clone(), move |uri, text, c, out| {
            if !uri.ends_with(".xml") || uri.ends_with("/pom.xml") {
                return Err(Error::Invalid);
            }
            if c.cancelled() {
                return Err(Error::Cancelled);
            }
            let _work = out.scratch(working_bytes)?;
            xml_calls.fetch_add(1, Ordering::Relaxed);
            let row = crate::mybatis::MapperFacts::extract(text);
            #[cfg(all(windows, feature = "persistent"))]
            if out.wants_candidate_keys() {
                if text.contains("<mapper") || text.contains(":mapper") {
                    out.candidate_keys(&["*".into()])?;
                } else {
                    out.candidate_keys(&[])?;
                }
            }
            let size = Count(0, c).through(&row)?;
            out.reserve_output(size as usize)?;
            serde_json::to_writer(out, &row).map_err(|_| Error::Invalid)
        })?;
        // Capacity is a scheduling hint only. No runtime or source is retained.
        #[cfg(all(windows, feature = "persistent"))]
        let store_limit = rt
            .cache_stats()
            .ok()
            .map(|s| s.database_limit)
            .filter(|&n| n > 0)
            .unwrap_or(u64::MAX);
        #[cfg(not(all(windows, feature = "persistent")))]
        let store_limit = u64::MAX;
        Ok(Self {
            store_limit,
            analysis,
            mapper_analysis,
            mapper_calls,
            parses,
            extractions,
            working_bytes,
        })
    }
    pub fn analysis(&self) -> &Analysis {
        &self.analysis
    }
    /// Saved non-POM XML views for the host's existing facts_batch pipeline.
    pub fn mapper_analysis(&self) -> &Analysis {
        &self.mapper_analysis
    }
    pub fn mapper_extractions(&self) -> usize {
        self.mapper_calls.load(Ordering::Relaxed)
    }
    pub fn parses(&self) -> usize {
        self.parses.load(Ordering::Relaxed)
    }
    /// Full shared extractor invocations, excluding parse-only query fallbacks.
    pub fn full_extractions(&self) -> usize {
        self.extractions.load(Ordering::Relaxed)
    }
    /// Bind a complete authorized inventory for exactly one session revision.
    pub fn provider_with_files(
        &self,
        session: Arc<Session>,
        files: Arc<dyn hyper_lsp_core::shared::WorkspaceFiles>,
    ) -> JavaProvider {
        let bound = session.handle_with_files(files);
        let mut p = self.provider(session);
        p.host = bound.host;
        p
    }
    pub fn provider(&self, session: Arc<Session>) -> JavaProvider {
        let mut p = JavaProvider::new(&session.handle().workspace, session.clone());
        p.shared = Some(Shared {
            working_bytes: self.working_bytes,
            store_limit: self.store_limit,
            parses: self.parses.clone(),
            generation: super::generation(),
            session,
            analysis: self.analysis.clone(),
            mapper_analysis: self.mapper_analysis.clone(),
            mapper_calls: self.mapper_calls.clone(),
        });
        p
    }
}
pub(super) struct Shared {
    store_limit: u64,
    working_bytes: usize,
    parses: Arc<AtomicUsize>,
    pub(super) generation: u64,
    session: Arc<Session>,
    analysis: Analysis,
    mapper_analysis: Analysis,
    mapper_calls: Arc<AtomicUsize>,
}
enum Section {
    Routes,
    Unit,
    Scan,
    Declarations,
}
impl Shared {
    #[cfg(all(windows, feature = "persistent"))]
    pub(super) fn mapper_spec(&self) -> &Analysis {
        &self.mapper_analysis
    }
    pub(super) fn spec(&self) -> &Analysis {
        &self.analysis
    }
    fn read<T: serde::de::DeserializeOwned>(
        &self,
        uri: &str,
        c: &Cancellation,
        part: Section,
        (h, id): (&Handle, &str),
        extract: impl FnOnce(&tree_sitter::Tree, &str) -> Result<T>,
    ) -> Result<T> {
        self.read_with(uri, c, part, (h, id), extract, |bytes, _| {
            serde_json::from_slice(bytes).map_err(|_| Error::Invalid)
        })
    }
    fn read_with<T>(
        &self,
        uri: &str,
        c: &Cancellation,
        part: Section,
        (h, id): (&Handle, &str),
        extract: impl FnOnce(&tree_sitter::Tree, &str) -> Result<T>,
        decode: impl FnOnce(&[u8], usize) -> Result<T>,
    ) -> Result<T> {
        #[cfg(test)]
        let fetch = crate::route_probe::start("core_view_and_facts");
        let facts = if h.has_manifest() {
            // A bulk symbol scan must not evict the entire interactive working
            // set. Core's one-shot path still validates and consults SQLite.
            let result = if matches!(part, Section::Scan) {
                h.file_facts(id, &self.analysis, uri, c)
            } else {
                // Core rechecks the grant and digest. Drop source before decode.
                h.read_with_facts(id, &self.analysis, uri, c)
                    .map(|pair| pair.facts)
            };
            match result {
                // The combined encoding can overflow even when one projection fits.
                // Reauthorize, reacquire both allowances and compute only that projection.
                Err(Error::BudgetExceeded) if self.working_bytes >= 65536 => {
                    let _work = h.reserve(self.working_bytes)?;
                    let snap = h.read(id, uri)?;
                    let _source = h.reserve(snap.text.len())?;
                    if c.cancelled() {
                        return Err(Error::Cancelled);
                    }
                    let mut parser = tree_sitter::Parser::new();
                    parser
                        .set_language(&tree_sitter_java::LANGUAGE.into())
                        .map_err(|_| Error::Invalid)?;
                    self.parses.fetch_add(1, Ordering::Relaxed);
                    let tree = parser
                        .parse(snap.text.as_bytes(), None)
                        .ok_or(Error::Unavailable)?;
                    let value = extract(&tree, &snap.text)?;
                    if c.cancelled() {
                        return Err(Error::Cancelled);
                    }
                    if h.revision() != snap.revision {
                        return Err(Error::Stale);
                    }
                    return Ok(value);
                }
                result => result?,
            }
        } else {
            let view = self.session.view(&self.analysis, uri)?;
            self.session.facts(&view, c)?
        };
        #[cfg(test)]
        drop(fetch);
        let bytes = facts.as_slice();
        let section = Self::section(bytes, part)?;
        #[cfg(test)]
        let _timer = crate::route_probe::start("decode");
        decode(section, bytes.len())
    }
    fn section(bytes: &[u8], part: Section) -> Result<&[u8]> {
        let header = bytes.first_chunk::<8>().ok_or(Error::Invalid)?;
        let end = u32::from_le_bytes(header[..4].try_into().unwrap()) as usize;
        let routes_end = u32::from_le_bytes(header[4..].try_into().unwrap()) as usize;
        if routes_end <= 8 || end <= routes_end || end >= bytes.len() {
            return Err(Error::Invalid);
        }
        Ok(match part {
            Section::Routes => &bytes[8..routes_end],
            Section::Unit | Section::Scan => &bytes[routes_end..end],
            Section::Declarations => &bytes[end..],
        })
    }
    pub(super) fn structure_page(
        &self,
        h: &Handle,
        q: &hyper_lsp_core::hosted::HostedQuery,
        c: &Cancellation,
    ) -> hyper_lsp_core::hosted::HostedResult<hyper_lsp_core::hosted::Declaration> {
        let scope = q.scope();
        self.read_with(
            &scope.document.uri,
            c,
            Section::Declarations,
            (h, &scope.session_id),
            |tree, text| {
                Ok(views::from_tree(scope.document.clone(), text, c, tree)
                    .and_then(|file| file.structure_page(q)))
            },
            |bytes, _| Ok(views::decode_page(bytes, q, c)),
        )
        .map_err(super::status)?
    }
    pub(super) fn mapper_unit(
        &self,
        h: &Handle,
        r: &hyper_lsp_core::Request,
        uri: &str,
        c: &Cancellation,
    ) -> Result<Unit> {
        let pair = match h.read_with_facts(&r.session_id, &self.mapper_analysis, uri, c) {
            Ok(pair) => pair,
            Err(Error::BudgetExceeded) => {
                let snap = h.read(&r.session_id, uri)?;
                let _source = h.reserve(snap.text.len())?;
                let _work = h.reserve(self.working_bytes)?;
                if c.cancelled() {
                    return Err(Error::Cancelled);
                }
                if snap.revision != r.revision
                    || r.document
                        .as_ref()
                        .is_some_and(|d| d.uri == uri && d.version != snap.version)
                {
                    return Err(Error::Stale);
                }
                self.mapper_calls.fetch_add(1, Ordering::Relaxed);
                return Ok(crate::mybatis::mapper(&snap.text));
            }
            Err(e) => return Err(e),
        };
        if pair.snapshot.revision != r.revision
            || r.document
                .as_ref()
                .is_some_and(|d| d.uri == uri && d.version != pair.snapshot.version)
        {
            return Err(Error::Stale);
        }
        let row: crate::mybatis::MapperFacts =
            serde_json::from_slice(pair.facts.as_slice()).map_err(|_| Error::Invalid)?;
        Ok(row.into_unit())
    }
    pub(super) fn route_unit(
        &self,
        h: &Handle,
        id: &str,
        uri: &str,
        c: &Cancellation,
    ) -> Result<Unit> {
        Ok(Unit {
            routes: self.read(uri, c, Section::Routes, (h, id), |tree, text| {
                Ok(crate::java::from_tree(tree, text).routes)
            })?,
            ..Unit::default()
        })
    }
    // A first access to an unprojected file must not publish facts and
    // invalidate the very proof driving this request. The same authorized
    // snapshot is also the source for an overlay or a persistent miss.
    #[cfg(all(windows, feature = "persistent"))]
    pub(super) fn selected_declarations(
        &self,
        h: &Handle,
        scope: &hyper_lsp_core::hosted::Scope,
        uri: &str,
        c: &Cancellation,
    ) -> Result<views::File> {
        // A miss must not publish into the generation this query is reading.
        let pair = h.read_cached_facts(&scope.session_id, &self.analysis, uri, c)?;
        let snap = &pair.snapshot;
        if snap.revision != scope.revision
            || (uri == scope.document.uri && snap.version != scope.document.version)
        {
            return Err(Error::Stale);
        }
        let doc = Document {
            uri: uri.into(),
            version: snap.version,
        };
        if let Some(hit) = pair.facts {
            let data = Self::section(hit.as_slice(), Section::Declarations)?;
            let file: views::File = serde_json::from_slice(data).map_err(|_| Error::Invalid)?;
            return Ok(file.bind(doc));
        }
        require_java_parser_budget(self.working_bytes)?;
        let _work = h.reserve(self.working_bytes)?;
        self.parses.fetch_add(1, Ordering::Relaxed);
        views::parse(doc, &snap.text, c).map_err(|_| {
            if c.cancelled() {
                Error::Cancelled
            } else {
                Error::Invalid
            }
        })
    }
    #[cfg(all(windows, feature = "persistent"))]
    pub(super) fn selected_unit(
        &self,
        h: &Handle,
        r: &hyper_lsp_core::Request,
        uri: &str,
        c: &Cancellation,
        method: Option<&super::MethodScan>,
    ) -> Result<Unit> {
        let xml = super::selection::mapper_uri(uri);
        let id = if xml {
            &self.mapper_analysis
        } else {
            &self.analysis
        };
        let pair = h.read_cached_facts(&r.session_id, id, uri, c)?;
        let snap = &pair.snapshot;
        if snap.revision != r.revision
            || r.document
                .as_ref()
                .is_some_and(|d| d.uri == uri && d.version != snap.version)
        {
            return Err(Error::Stale);
        }
        if let Some(hit) = pair.facts {
            if xml {
                let row: crate::mybatis::MapperFacts =
                    serde_json::from_slice(hit.as_slice()).map_err(|_| Error::Invalid)?;
                return Ok(row.into_unit());
            }
            let data = Self::section(hit.as_slice(), Section::Unit)?;
            return match method {
                Some(m) if !m.widen || r.operation != hyper_lsp_core::Operation::Definition => {
                    method_row(data, m, r.operation)
                }
                _ => serde_json::from_slice(data).map_err(|_| Error::Invalid),
            };
        }
        if !xml {
            require_java_parser_budget(self.working_bytes)?;
        }
        let _work = h.reserve(self.working_bytes)?;
        if c.cancelled() {
            return Err(Error::Cancelled);
        }
        if xml {
            self.mapper_calls.fetch_add(1, Ordering::Relaxed);
            return Ok(crate::mybatis::mapper(&snap.text));
        }
        let mut parser = tree_sitter::Parser::new();
        parser
            .set_language(&tree_sitter_java::LANGUAGE.into())
            .map_err(|_| Error::Invalid)?;
        self.parses.fetch_add(1, Ordering::Relaxed);
        let tree = parser
            .parse(snap.text.as_bytes(), None)
            .ok_or(Error::Unavailable)?;
        Ok(crate::java::from_tree(&tree, &snap.text))
    }
    pub(super) fn scan_unit(
        &self,
        h: &Handle,
        id: &str,
        uri: &str,
        c: &Cancellation,
    ) -> Result<Unit> {
        self.read(uri, c, Section::Scan, (h, id), |tree, text| {
            Ok(crate::java::from_tree(tree, text))
        })
    }
    pub(super) fn unit(&self, h: &Handle, id: &str, uri: &str, c: &Cancellation) -> Result<Unit> {
        self.read(uri, c, Section::Unit, (h, id), |tree, text| {
            Ok(crate::java::from_tree(tree, text))
        })
    }
    // SQLite stores the whole v11 payload, including routes and declarations.
    // After a single direct method scan exceeds the entire persistent store,
    // avoid constructing and trying to publish more full v11 blobs. Still
    // authorize and parse each document, including its syntax error state.
    pub(super) fn method_unit(
        &self,
        h: &Handle,
        r: &hyper_lsp_core::Request,
        uri: &str,
        c: &Cancellation,
        method: &mut super::MethodScan,
        parser: &mut tree_sitter::Parser,
    ) -> Result<Unit> {
        // For a memory-only manifest the one-shot tail cannot retain or
        // retrieve these rows. Parse its authorized snapshot directly instead
        // of encoding a Unit, declarations and routes then decoding just Unit.
        let bulk = method.row_bytes >= self.working_bytes as u64;
        let transient = self.store_limit == u64::MAX && method.widen && bulk;
        if (method.row_bytes <= self.store_limit && !transient)
            || require_java_parser_budget(self.working_bytes).is_err()
        {
            let section = if self.store_limit != u64::MAX && bulk {
                Section::Scan
            } else {
                Section::Unit
            };
            return self.read_with(
                uri,
                c,
                section,
                (h, &r.session_id),
                |tree, text| Ok(crate::java::from_tree(tree, text)),
                |bytes, row_len| {
                    method.row_bytes = method.row_bytes.saturating_add(row_len as u64);
                    method_row(bytes, method, r.operation)
                },
            );
        }
        if c.cancelled() {
            return Err(Error::Cancelled);
        }
        let _work = h.reserve(self.working_bytes)?;
        let cached;
        let source;
        let _lease;
        let snap = if transient {
            source = h.read(&r.session_id, uri)?;
            _lease = h.reserve(source.text.len())?;
            &source
        } else {
            // A full database may still have a hit. Never treat a failed
            // probe as permission to reread or bypass the persistent host.
            cached = h.read_cached_facts(&r.session_id, &self.analysis, uri, c)?;
            if cached.snapshot.revision != r.revision {
                return Err(Error::Stale);
            }
            if let Some(hit) = &cached.facts {
                let unit = Self::section(hit.as_slice(), Section::Unit)?;
                return method_row(unit, method, r.operation);
            }
            &cached.snapshot
        };
        if snap.revision != r.revision {
            return Err(Error::Stale);
        }
        if c.cancelled() {
            return Err(Error::Cancelled);
        }
        self.parses.fetch_add(1, Ordering::Relaxed);
        let tree = parser
            .parse(snap.text.as_bytes(), None)
            .ok_or(Error::Unavailable)?;
        let unit = if tree.root_node().has_error() || method.may_contribute(&snap.text, r.operation)
        {
            crate::java::from_tree(&tree, &snap.text)
        } else {
            Unit::default()
        };
        if c.cancelled() {
            return Err(Error::Cancelled);
        }
        if h.revision() != r.revision {
            return Err(Error::Stale);
        }
        Ok(unit)
    }
    pub(super) fn declarations(
        &self,
        h: &Handle,
        id: &str,
        doc: Document,
        c: &Cancellation,
    ) -> Result<views::File> {
        let file: views::File =
            self.read(&doc.uri, c, Section::Declarations, (h, id), |tree, text| {
                views::from_tree(doc.clone(), text, c, tree).map_err(|_| {
                    if c.cancelled() {
                        Error::Cancelled
                    } else {
                        Error::Invalid
                    }
                })
            })?;
        Ok(file.bind(doc))
    }
}

#[cfg(all(windows, feature = "persistent"))]
impl JavaFacts {
    /// One-shot command adapter. Only trusted, freshly read saved sources are accepted.
    pub fn load_saved(
        &self,
        rt: &Runtime,
        root: &str,
        workspace: &str,
        revision: u64,
        sources: impl IntoIterator<Item = std::result::Result<(String, String), String>>,
    ) -> std::result::Result<crate::Provider, String> {
        let session = rt.session("java-cli").map_err(|e| format!("{e:?}"))?;
        let handle = session.handle();
        let p = self.provider(session);
        let shared = p.shared.as_ref().ok_or("session")?;
        let c = Cancellation::default();
        crate::adapter::load_units(workspace, revision, root, sources, |uri, text| {
            rt.apply(&[hyper_lsp_core::Change::Saved {
                uri: uri.into(),
                text: text.into(),
            }])
            .map_err(|e| format!("{e:?}"))?;
            let mut unit = shared
                .unit(&handle, "java-cli", uri, &c)
                .map_err(|e| format!("{e:?}"))?;
            unit.routes = shared
                .route_unit(&handle, "java-cli", uri, &c)
                .map_err(|e| format!("{e:?}"))?
                .routes;
            Ok(unit)
        })
    }
}

// In v11 every method name (including generated accessors) and shadow
// owner is serialized verbatim. An escape anywhere invalidates that proof.
// Positive/uncertain rows always follow the complete decoder. Negative rows
// still need syntax gaps and the edges of intermediate implementations.
fn method_row(
    bytes: &[u8],
    scan: &super::MethodScan,
    op: hyper_lsp_core::Operation,
) -> Result<Unit> {
    use hyper_lsp_core::Operation;
    #[derive(serde::Deserialize)]
    struct Edges {
        syntax_gap: bool,
        parents: std::collections::BTreeMap<String, Vec<String>>,
        base: std::collections::BTreeMap<String, String>,
    }
    let text = std::str::from_utf8(bytes).map_err(|_| Error::Invalid)?;
    if scan.widen
        || text.contains('\\')
        || text.contains(&scan.name)
        || (op == Operation::References && text.contains(scan.owner.as_ref()))
    {
        return serde_json::from_str(text).map_err(|_| Error::Invalid);
    }
    let row: Edges = serde_json::from_str(text).map_err(|_| Error::Invalid)?;
    Ok(Unit {
        syntax_gap: row.syntax_gap,
        parents: row.parents,
        base: row.base,
        ..Unit::default()
    })
}

#[test]
fn unrelated_method_rows_skip_site_materialization_but_keep_gaps_edges_and_shadowing() {
    use hyper_lsp_core::Operation::*;
    let mut unit = Unit {
        syntax_gap: true,
        ..Unit::default()
    };
    unit.parents
        .insert("pkg.Child".into(), vec!["pkg.Api".into()]);
    unit.base.insert("pkg.Child".into(), "pkg.Api".into());
    unit.sites.push(crate::Site {
        kind: "interface",
        name: "Child".into(),
        owner: "pkg.Child".into(),
        line: 1,
        col: 0,
        end: 5,
        call: false,
        args: Box::default(),
    });
    let bytes = serde_json::to_vec(&unit).unwrap();
    let mut scan = super::MethodScan {
        name: "otherMethod".into(),
        owner: "pkg.Other".into(),
        zero_arg: true,
        widen: false,
        row_bytes: 0,
    };
    for op in [Definition, Implementation, References] {
        let row = method_row(&bytes, &scan, op).unwrap();
        assert!(row.syntax_gap);
        assert!(row.sites.is_empty(), "unrelated sites decoded for {op:?}");
        if op == Implementation {
            assert_eq!(row.parents, unit.parents);
            assert_eq!(row.base, unit.base);
        }
    }
    assert!(method_row(&bytes[..bytes.len() - 1], &scan, Definition).is_err());
    assert!(method_row(&[0xff], &scan, Definition).is_err());
    let escaped = std::str::from_utf8(&bytes)
        .unwrap()
        .replace("Child", r"\u0043hild");
    scan.name = "Child".into();
    assert_eq!(
        method_row(escaped.as_bytes(), &scan, Definition)
            .unwrap()
            .sites[0]
            .name,
        "Child"
    );
    scan.name = "otherMethod".into();
    scan.owner = "pkg.Child".into();
    assert_eq!(
        method_row(&bytes, &scan, References).unwrap().sites.len(),
        1
    );
    scan.name = "Child".into();
    assert_eq!(
        method_row(&bytes, &scan, Definition).unwrap().sites.len(),
        1
    );
    assert!(method_row(&bytes[..bytes.len() - 1], &scan, Definition).is_err());
}
// Candidate key family for a direct method. Other sources keep
// the full solver. Authoritative text, member overloads and parents are
// resolved by the existing Java Provider from the returned candidates.
#[cfg(all(windows, feature = "persistent"))]
fn inline_keys(unit: &Unit, file: &views::File) -> Result<Vec<String>> {
    if unit.syntax_gap {
        return Ok(vec!["*".into()]);
    }
    let mut keys = std::collections::BTreeSet::new();
    for (i, site) in unit.sites.iter().enumerate() {
        if matches!(site.kind, "class" | "interface" | "record" | "enum") {
            keys.insert(format!("O/{}", site.owner));
        }
        if unit.competing_imports.contains_key(&i) {
            keys.insert(format!("C/{}", site.name));
        }
        if site.kind == "method" {
            if !site.call {
                keys.insert(format!("D/{}", site.name));
            }
            keys.insert(format!("Q/{}/{}", site.name, site.owner));
        }
    }
    for (_, key, _) in unit.accessors.keys() {
        keys.insert(format!("D/{key}"));
    }
    for parent in unit.parents.values().flatten().chain(unit.base.values()) {
        keys.insert(format!("P/{parent}"));
    }
    file.relation_keys(&mut keys);
    Ok(keys.into_iter().collect())
}
