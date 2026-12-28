use super::{Provider, Unit, config, mapper, maven, parse};
use hyper_lsp_core::{
    Cancellation, Delivery, Description, Error, Handle, HostServices, LanguageProvider, Operation,
    Page, Request, Result, Status,
};
use serde_json::Value;
use std::{collections::BTreeMap, sync::Arc};
use tree_sitter::Parser;

mod shared;
pub use shared::JavaFacts;

fn generation() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}
fn status(e: Error) -> Status {
    match e {
        Error::Cancelled => Status::Cancelled,
        Error::Stale => Status::Stale,
        Error::BudgetExceeded => Status::BudgetExceeded,
        _ => Status::Error,
    }
}
pub struct JavaProvider {
    covered: Option<CandidateScope>,
    mapper_scope: Option<BTreeMap<String, Lease>>,
    shared: Option<shared::Shared>,
    workspace: String,
    host: Arc<dyn HostServices>,
    handles: Mutex<Vec<Weak<Attached>>>,
}
impl JavaProvider {
    pub fn new(workspace: &str, host: Arc<dyn HostServices>) -> Self {
        Self {
            workspace: workspace.into(),
            shared: None,
            covered: None,
            mapper_scope: None,
            host,
            handles: Mutex::default(),
        }
    }
    /// All authorized facts, before Core applies its own route pagination.
    pub fn routes(
        &self,
        h: &Handle,
        r: &Request,
        c: &Cancellation,
    ) -> Result<Vec<hyper_lsp_core::Route>> {
        use hyper_lsp_core::{Direction, Position, Range, Route};
        if r.operation != Operation::Routes {
            return Err(Error::Invalid);
        }
        let query = r.query.as_deref().ok_or(Error::Invalid)?;
        self.with_engine(h, r, c, |engine, _| {
            // with_engine has already selected this session's authorized snapshots.
            // Core paginates the complete batch. Avoid a JSON round trip per page.
            let mut facts = Vec::new();
            for (uri, unit) in &engine.files {
                for route in &unit.routes {
                    if c.cancelled() {
                        return Err(Error::Cancelled);
                    }
                    if !route.matches_path(query) {
                        continue;
                    }
                    let line = u32::try_from(route.line).map_err(|_| Error::Invalid)?;
                    let position = |column| -> Result<Position> {
                        Ok(Position {
                            line,
                            character: u32::try_from(column).map_err(|_| Error::Invalid)?,
                        })
                    };
                    facts.push(Route {
                        workspace_id: engine.workspace.clone(),
                        revision: engine.revision,
                        method: route.method.clone(),
                        path: route.path.clone(),
                        direction: Direction::Definition,
                        confidence: route.confidence(),
                        uri: uri.clone(),
                        range: Range {
                            start: position(route.col)?,
                            end: position(route.end)?,
                        },
                    });
                }
            }
            Ok(facts)
        })
    }
    fn run(&self, h: &Handle, r: &Request, c: &Cancellation) -> Result<Page> {
        if !self.describe().operations.contains(&r.operation) {
            return Ok(r.page(Status::Unsupported, vec![]));
        }
        match r.operation {
            Operation::WorkspaceSymbol if r.query.is_none() => return Err(Error::Invalid),
            Operation::DocumentSymbol if r.document.is_none() => return Err(Error::Invalid),
            Operation::WorkspaceSymbol | Operation::DocumentSymbol => {}
            Operation::References if r.include_declaration.is_none() => return Err(Error::Invalid),
            _ if r.position.is_none() || r.document.is_none() => return Err(Error::Invalid),
            _ => {}
        }
        self.with_engine(h, r, c, |engine, symbols| {
            if let Some(page) = symbols {
                return Ok(page);
            }
            let req = serde_json::to_value(r).map_err(|_| Error::Invalid)?;
            let value = engine.search(&req, &|| c.cancelled(), usize::MAX, None, true);
            serde_json::from_value(value).map_err(|_| Error::Invalid)
        })
    }
    fn with_engine<T>(
        &self,
        h: &Handle,
        r: &Request,
        c: &Cancellation,
        query: impl FnOnce(&Provider, Option<Page>) -> Result<T>,
    ) -> Result<T> {
        if r.contract != "H1"
            || r.request_id.is_empty()
            || r.session_id.is_empty()
            || h.workspace != self.workspace
            || !(1..=200).contains(&r.limit.unwrap_or(50))
        {
            return Err(Error::Invalid);
        }
        let runtime = self
            .handles
            .lock()
            .map_err(|_| Error::Unavailable)?
            .iter()
            .filter_map(Weak::upgrade)
            .find(|a| Arc::ptr_eq(&(a.clone() as Arc<dyn HostServices>), &h.host))
            .ok_or(Error::Denied)?
            .active()?;
        if r.workspace_id != self.workspace {
            return Err(Error::Denied);
        }
        if c.cancelled() {
            return Err(Error::Cancelled);
        }
        if h.revision() != r.revision {
            return Err(Error::Stale);
        }
        let local = self.shared.is_some() && r.operation == Operation::DocumentSymbol;
        let mut cost = 65536usize;
        let mut inputs = BTreeMap::new();
        #[cfg(test)]
        let input_timer = crate::route_probe::start("inputs");
        let (uris, manifest) = if local {
            (Vec::new(), h.has_manifest())
        } else {
            if let Some(paths) = self.query_keys(h, r, c)? {
                (paths, true)
            } else {
                inventory(h, &r.session_id, r.revision, c)?
            }
        };
        let mut paths: std::collections::BTreeSet<_> = uris.into_iter().collect();
        // Preserve the attachment's serial working allowance. Only the legacy
        // path retains decoded units across requests.
        let mut retained = runtime.cache.lock().map_err(|_| Error::Unavailable)?;
        let mut transient = None;
        let cache = if manifest || self.shared.is_some() {
            &mut transient
        } else {
            &mut *retained
        };
        // A full legacy cache already contains routes. A cold route query
        // must not fill it with unrelated semantic units.
        let route_only =
            r.operation == Operation::Routes && cache.as_ref().is_none_or(|old| old.route_only);
        let epoch = {
            let edits = runtime.edits.lock().map_err(|_| Error::Unavailable)?;
            if let Some(uris) = edits.uris.get(&r.session_id) {
                paths.extend(uris.iter().cloned())
            }
            edits.epoch
        };
        // MemoryHost lists disk paths only. The session may own a new buffer.
        if let Some(d) = &r.document {
            paths.insert(d.uri.clone());
        }
        let mut streamed = if manifest {
            std::mem::take(&mut paths)
        } else {
            Default::default()
        };
        for uri in paths {
            if c.cancelled() {
                return Err(Error::Cancelled);
            }
            if !supported(&uri) {
                continue;
            }
            let snap = h.read(&r.session_id, &uri)?;
            if snap.revision != r.revision {
                return Err(Error::Stale);
            }
            cost = cost
                .saturating_add(1024)
                .saturating_add(snap.text.len().saturating_mul(6));
            if cost > runtime.bytes {
                return Err(Error::BudgetExceeded);
            }
            inputs.insert(uri, snap);
        }
        #[cfg(test)]
        drop(input_timer);
        if !manifest
            && let Some(d) = &r.document
            && inputs.get(&d.uri).ok_or(Error::Missing)?.version != d.version
        {
            return Err(Error::Stale);
        }
        #[cfg(test)]
        let build_timer = crate::route_probe::start("build");
        let mut symbols = if manifest && r.operation == Operation::WorkspaceSymbol {
            Some(SymbolPage::new(r, runtime.generation)?)
        } else {
            None
        };
        if !cache
            .as_ref()
            .is_some_and(|old| old.route_only == route_only && old.matches(r, &inputs))
        {
            // Never accept a cursor from a discarded cache, even at the same disk revision.
            let generation = if manifest {
                runtime.generation
            } else {
                self.shared
                    .as_ref()
                    .map_or_else(generation, |s| s.generation)
            };
            // Keep only units whose URI and immutable source still agree.
            let mut files =
                if let Some(mut old) = cache.take().filter(|old| old.route_only == route_only) {
                    old.engine.files.retain(|uri, _| {
                        inputs
                            .get(uri)
                            .zip(old.inputs.get(uri))
                            .is_some_and(|(new, prior)| {
                                Arc::ptr_eq(&new.text, &prior.text) || new.text == prior.text
                            })
                    });
                    old.engine.files
                } else {
                    BTreeMap::<String, Unit>::new()
                };
            let mut modules = maven::Modules::default();
            let mut parser = Parser::new();
            parser
                .set_language(&tree_sitter_java::LANGUAGE.into())
                .map_err(|_| Error::Invalid)?;
            let java_unit = |shared: &shared::Shared, uri: &str| {
                if manifest && r.operation == Operation::WorkspaceSymbol {
                    shared.scan_unit(h, &r.session_id, uri, c)
                } else {
                    shared.unit(h, &r.session_id, uri, c)
                }
            };
            // Resolve the source first. BTreeMap still orders targets by URI,
            // independent of the order in which their facts are decoded.
            let first = r
                .document
                .as_ref()
                .filter(|d| {
                    d.uri.ends_with(".java")
                        && matches!(
                            r.operation,
                            Operation::Definition
                                | Operation::Implementation
                                | Operation::References
                        )
                })
                .and_then(|d| streamed.take(&d.uri));
            let mut method: Option<MethodScan> = None;
            let mut accept = |files: &mut BTreeMap<String, Unit>,
                              uri: &str,
                              unit: Unit,
                              method: &mut Option<MethodScan>|
             -> Result<()> {
                if let Some(scan) = &mut symbols {
                    scan.consume(uri, unit, c)
                } else {
                    if first.as_deref() == Some(uri) {
                        *method = method_filter(r, &unit);
                    } else if uri.ends_with(".java")
                        && let Some(m) = method.as_ref()
                    {
                        if let Some(target) = method_target(unit, &m.name, &m.owner, r.operation) {
                            files.insert(uri.to_owned(), target);
                        }
                        return Ok(());
                    }
                    files.insert(uri.to_owned(), unit);
                    Ok(())
                }
            };
            for uri in inputs.keys().chain(first.iter()).chain(streamed.iter()) {
                if !supported(uri) {
                    continue;
                }
                if manifest
                    && !route_only
                    && uri.ends_with(".xml")
                    && !uri.ends_with("/pom.xml")
                    && let Some(shared) = &self.shared
                {
                    let unit = shared.mapper_unit(h, r, uri, c)?;
                    accept(&mut files, uri, unit, &mut method)?;
                    continue;
                }
                // Core reauthorizes nonresident text with each fact read. Read
                // separate snapshots only for version checks and text consumers.
                if manifest
                    && !route_only
                    && uri.ends_with(".java")
                    && r.document.as_ref().is_none_or(|d| d.uri != *uri)
                    && let Some(shared) = &self.shared
                {
                    let unit = if let Some(m) = method.as_mut().filter(|m| m.zero_arg) {
                        shared.method_unit(h, r, uri, c, m, &mut parser)?
                    } else {
                        java_unit(shared, uri)?
                    };
                    accept(&mut files, uri, unit, &mut method)?;
                    continue;
                }
                let transient;
                let snap = if let Some(s) = inputs.get(uri) {
                    s
                } else {
                    transient = h.read(&r.session_id, uri)?;
                    if transient.revision != r.revision
                        || r.document
                            .as_ref()
                            .is_some_and(|d| d.uri == *uri && d.version != transient.version)
                    {
                        return Err(Error::Stale);
                    }
                    &transient
                };
                if c.cancelled() {
                    return Err(Error::Cancelled);
                }
                if files.contains_key(uri) {
                    continue;
                }
                let text = &snap.text;
                if route_only {
                    if uri.ends_with(".java") && crate::java::may_map(text) {
                        let unit = if let Some(shared) = &self.shared {
                            shared.route_unit(h, &r.session_id, uri, c)?
                        } else {
                            crate::java::routes(&mut parser, text).ok_or(Error::Unavailable)?
                        };
                        files.insert(uri.clone(), unit);
                    }
                    continue;
                }
                if uri.ends_with("/pom.xml") {
                    modules.add(uri, text);
                    continue;
                }
                let unit = if config::supported(uri) {
                    config::parse(uri, text)
                } else if uri.ends_with(".xml") {
                    mapper(text)
                } else if let Some(shared) = &self.shared {
                    java_unit(shared, uri)?
                } else {
                    parse(&mut parser, text)
                };
                accept(&mut files, uri, unit, &mut method)?;
            }
            modules.resolve();
            let engine = Provider {
                files,
                modules,
                generation,
                overlays: Default::default(),
                workspace: self.workspace.clone(),
                revision: r.revision,
            };
            *cache = Some(Cached {
                route_only,
                engine,
                inputs,
                session: r.session_id.clone(),
            });
        }
        #[cfg(test)]
        drop(build_timer);
        let state = cache.as_ref().ok_or(Error::Unavailable)?;
        #[cfg(test)]
        let query_timer = crate::route_probe::start("output");
        let value = query(&state.engine, symbols.map(|scan| scan.finish(r)))?;
        #[cfg(test)]
        drop(query_timer);
        #[cfg(test)]
        let _timer = crate::route_probe::start("validate");
        for (uri, before) in &state.inputs {
            if c.cancelled() {
                return Err(Error::Cancelled);
            }
            let after = h.read(&r.session_id, uri).map_err(|_| Error::Stale)?;
            if !same(before, &after) {
                return Err(Error::Stale);
            }
        }
        if c.cancelled() {
            return Err(Error::Cancelled);
        }
        if h.revision() != r.revision {
            return Err(Error::Stale);
        }
        if runtime.edits.lock().map_err(|_| Error::Unavailable)?.epoch != epoch {
            return Err(Error::Stale);
        }
        Ok(value)
    }
}
struct MethodScan {
    name: String,
    owner: Arc<str>,
    zero_arg: bool,
    row_bytes: u64,
}
impl MethodScan {
    fn may_contribute(&self, text: &str, op: Operation) -> bool {
        // Direct method names are read verbatim from the tree. Preserve
        // annotation-generated accessors, test-source owner shadowing and
        // every parent edge, including intermediaries with no matching name.
        // java::from_tree only synthesizes accessors from lombok.* imports
        // or qualified annotations. Keep any Lombok spelling conservatively,
        // without treating Javadoc tags and @Override as code generators.
        if text.contains(&self.name) || text.contains("lombok") || text.contains(r"\u") {
            return true;
        }
        match op {
            Operation::Definition => false,
            Operation::References => text.contains(self.owner.rsplit('.').next().unwrap_or("")),
            _ => true,
        }
    }
}
// The single-name projection is safe only for a direct method query.
// Keep the source intact for argument types, competing imports and dispatch.
// Chains, nested arguments, injections and builders require other names.
fn method_filter(r: &Request, source: &Unit) -> Option<MethodScan> {
    let pos = r.position.as_ref()?;
    let (i, hit) = super::site_at(source, pos.line, pos.character as usize)?;
    (hit.kind == "method"
        && hit.name != "builder"
        && !source.chains.contains_key(&i)
        && !source.injections.contains_key(&i)
        && !source.nested.iter().any(|entry| entry.0 == i))
    .then(|| MethodScan {
        name: hit.name.clone(),
        owner: hit.owner.clone(),
        zero_arg: hit.args.is_empty(),
        row_bytes: 0,
    })
}

fn method_target(mut unit: Unit, name: &str, owner: &str, op: Operation) -> Option<Unit> {
    // Generated accessors need original field indices, boolean alternatives
    // and explicit overrides. Preserve these units without reindexing.
    if op == Operation::Definition && unit.accessors.keys().any(|(_, key, _)| key == name) {
        return Some(unit);
    }
    // Site::accepts checks all same-name overloads, including boxing rivals.
    // Keep order and let search decide ownership, visibility and compatibility.
    let mut target = Unit {
        syntax_gap: unit.syntax_gap,
        ..Unit::default()
    };
    for (index, site) in unit.sites.into_iter().enumerate() {
        let shadow = op == Operation::References
            && site.owner.as_ref() == owner
            && matches!(site.kind, "class" | "interface" | "record" | "enum");
        if shadow || site.name == name && (!site.call || op == Operation::References) {
            // The selected owner alone is not proof when static imports compete.
            if let Some(owners) = unit.competing_imports.remove(&index) {
                target.competing_imports.insert(target.sites.len(), owners);
            }
            target.sites.push(site);
        }
    }
    if op == Operation::Implementation {
        target.parents = unit.parents;
        target.base = unit.base;
    }
    (target.syntax_gap
        || !target.sites.is_empty()
        || !target.parents.is_empty()
        || !target.base.is_empty())
    .then_some(target)
}

// Manifest workspace symbols need no cross-file resolution. Consume the
// sorted inventory one file at a time, including files after the page fills.
struct SymbolPage {
    page: Page,
    needle: String,
    limit: usize,
    skip: usize,
    matched: usize,
    continuation: String,
}
impl SymbolPage {
    fn new(r: &Request, generation: u64) -> Result<Self> {
        let req = serde_json::to_value(r).map_err(|_| Error::Invalid)?;
        let (tag, skip) = super::page_position(&req, generation).ok_or(Error::Stale)?;
        let limit = r.limit.unwrap_or(50);
        Ok(Self {
            page: r.page(Status::Ok, vec![]),
            needle: r.query.as_deref().ok_or(Error::Invalid)?.to_lowercase(),
            limit,
            skip,
            matched: 0,
            continuation: format!("{tag}{}", skip.saturating_add(limit)),
        })
    }

    fn finish(mut self, r: &Request) -> Page {
        // The original H1 search considers all matches, including other pages,
        // when determining the confidence of a mapper result.
        if self.matched > 1
            && (r.document.as_ref().is_some_and(|d| d.uri.ends_with(".xml"))
                || self
                    .page
                    .items
                    .first()
                    .is_some_and(|item| item.uri.ends_with(".xml")))
        {
            self.page.status = Status::Partial;
            self.page.complete = false;
            self.page.reason = Some("ambiguous or incomplete static resolution".into());
            for item in &mut self.page.items {
                item.confidence = hyper_lsp_core::Confidence::Inferred;
            }
        }
        self.page
    }

    fn consume(&mut self, uri: &str, unit: Unit, c: &Cancellation) -> Result<()> {
        if unit.syntax_gap {
            self.page.status = Status::Partial;
            self.page.complete = false;
            self.page.reason = Some("Java syntax errors may hide additional matches".into());
        }
        for site in &unit.sites {
            if c.cancelled() {
                return Err(Error::Cancelled);
            }
            if self.page.next_cursor.is_some() {
                break;
            }
            if site.call || !site.name.to_lowercase().contains(&self.needle) {
                continue;
            }
            self.matched += 1;
            if self.skip > 0 {
                self.skip -= 1;
            } else if self.page.items.len() == self.limit {
                self.page.next_cursor = Some(std::mem::take(&mut self.continuation));
            } else {
                self.page.items.push(
                    serde_json::from_value(super::symbol_value(uri, site))
                        .map_err(|_| Error::Invalid)?,
                );
            }
        }
        Ok(())
    }
}

// Older hosts only expose resident inputs. An interrupted manifest must
// never become a successful query against just that resident subset.
fn inventory(h: &Handle, id: &str, revision: u64, c: &Cancellation) -> Result<(Vec<String>, bool)> {
    if !h.has_manifest() {
        return Ok((h.list(), false));
    }
    let mut paths = Vec::new();
    h.visit_files(id, revision, c, &mut |uri| {
        if supported(uri) {
            paths.push(uri.to_owned())
        }
        Ok(())
    })?;
    Ok((paths, true))
}
fn supported(uri: &str) -> bool {
    uri.ends_with(".java") || uri.ends_with(".xml") || config::supported(uri)
}
impl LanguageProvider for JavaProvider {
    fn describe(&self) -> Description {
        Description {
            provider_id: "java".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            languages: vec!["java".into()],
            operations: vec![
                Operation::Definition,
                Operation::Implementation,
                Operation::References,
                Operation::Hover,
                Operation::TypeDefinition,
                Operation::DocumentSymbol,
                Operation::WorkspaceSymbol,
            ],
            config_version: 1,
            index_version: 1,
        }
    }
    fn attach(&self, workspace: &str, config: Value, limit: usize) -> Result<Handle> {
        if workspace != self.workspace || !config.is_null() {
            return Err(Error::Denied);
        }
        if limit == 0 {
            return Err(Error::BudgetExceeded);
        }
        let mut handles = self.handles.lock().map_err(|_| Error::Unavailable)?;
        handles.retain(|v| v.strong_count() > 0);
        let runtime = match handles
            .iter()
            .filter_map(Weak::upgrade)
            .find_map(|a| a.active().ok())
        {
            Some(rt) if rt.bytes == limit => rt,
            Some(_) => return Err(Error::Conflict),
            None => Arc::new(Runtime {
                generation: generation(),
                edits: Mutex::default(),
                cache: Mutex::default(),
                bytes: limit,
                _lease: self.host.reserve(limit)?,
            }),
        };
        let host = Arc::new(Attached {
            host: self.host.clone(),
            runtime: Mutex::new(Some(runtime)),
        });
        handles.push(Arc::downgrade(&host));
        Ok(Handle {
            workspace: workspace.into(),
            host,
        })
    }
    fn query(&self, h: &Handle, r: &Request, c: &Cancellation, send: &mut dyn FnMut(Page)) {
        let guard = Delivery::begin(h, r, c);
        let page = self
            .run(h, r, c)
            .unwrap_or_else(|e| r.page(status(e), vec![]));
        send(guard.finish(page))
    }
}

use hyper_lsp_core::{Applied, Change, Lease, Replacement, Snapshot};
use std::sync::{Mutex, Weak};
fn same(a: &Snapshot, b: &Snapshot) -> bool {
    a.version == b.version
        && a.revision == b.revision
        && (Arc::ptr_eq(&a.text, &b.text) || a.text == b.text)
}
struct Cached {
    route_only: bool,
    engine: Provider,
    inputs: BTreeMap<String, Snapshot>,
    session: String,
}
impl Cached {
    fn matches(&self, r: &Request, inputs: &BTreeMap<String, Snapshot>) -> bool {
        self.session == r.session_id
            && self.engine.revision == r.revision
            && self.inputs.len() == inputs.len()
            && self
                .inputs
                .iter()
                .zip(inputs)
                .all(|((u, a), (v, b))| u == v && same(a, b))
    }
}
#[derive(Default)]
struct Edits {
    epoch: u64,
    uris: BTreeMap<String, std::collections::BTreeSet<String>>,
}
struct Runtime {
    generation: u64,
    edits: Mutex<Edits>,
    cache: Mutex<Option<Cached>>,
    _lease: Lease,
    bytes: usize,
}
struct Attached {
    host: Arc<dyn HostServices>,
    runtime: Mutex<Option<Arc<Runtime>>>,
}
impl Attached {
    fn active(&self) -> Result<Arc<Runtime>> {
        self.runtime
            .lock()
            .map_err(|_| Error::Unavailable)?
            .clone()
            .ok_or(Error::Denied)
    }
}
impl HostServices for Attached {
    fn has_manifest(&self) -> bool {
        self.host.has_manifest()
    }
    fn read_cached_facts(
        &self,
        id: &str,
        analysis: &hyper_lsp_core::shared::Analysis,
        uri: &str,
        c: &Cancellation,
    ) -> Result<hyper_lsp_core::shared::CachedSnapshot> {
        self.active()?;
        self.host.read_cached_facts(id, analysis, uri, c)
    }
    fn read_with_facts(
        &self,
        id: &str,
        analysis: &hyper_lsp_core::shared::Analysis,
        uri: &str,
        c: &Cancellation,
    ) -> Result<hyper_lsp_core::shared::AnalyzedSnapshot> {
        self.active()?;
        self.host.read_with_facts(id, analysis, uri, c)
    }
    fn file_facts(
        &self,
        id: &str,
        analysis: &hyper_lsp_core::shared::Analysis,
        uri: &str,
        c: &Cancellation,
    ) -> Result<Arc<hyper_lsp_core::shared::Facts>> {
        self.active()?;
        self.host.file_facts(id, analysis, uri, c)
    }
    fn visit_files(
        &self,
        id: &str,
        revision: u64,
        c: &Cancellation,
        f: &mut dyn FnMut(&str) -> Result<()>,
    ) -> Result<()> {
        self.active()?;
        self.host.visit_files(id, revision, c, f)
    }
    fn reserve(&self, n: usize) -> Result<Lease> {
        self.active()?;
        self.host.reserve(n)
    }
    fn read(&self, s: &str, u: &str) -> Result<Snapshot> {
        self.active()?;
        self.host.read(s, u)
    }
    fn read_dependency(&self, u: &str) -> Result<Arc<str>> {
        self.active()?;
        self.host.read_dependency(u)
    }
    fn list(&self) -> Vec<String> {
        if self.active().is_ok() {
            self.host.list()
        } else {
            vec![]
        }
    }
    fn subscribe(&self) -> Result<std::sync::mpsc::Receiver<Applied>> {
        self.active()?;
        self.host.subscribe()
    }
    fn revision(&self) -> u64 {
        self.host.revision()
    }
    fn apply(&self, changes: &[Change]) -> Result<Applied> {
        let runtime = self.active()?;
        let mut edits = runtime.edits.lock().map_err(|_| Error::Unavailable)?;
        let applied = self.host.apply(changes)?;
        edits.epoch = edits.epoch.wrapping_add(1);
        for change in changes {
            match change {
                Change::Edit {
                    session, document, ..
                } => {
                    edits
                        .uris
                        .entry(session.clone())
                        .or_default()
                        .insert(document.uri.clone());
                }
                Change::Close { session, uri } => {
                    if let Some(set) = edits.uris.get_mut(session) {
                        set.remove(uri);
                    }
                }
                _ => {}
            }
        }
        Ok(applied)
    }
    fn submit(&self, rev: u64, changes: &[Replacement], c: &Cancellation) -> Result<u64> {
        self.active()?;
        self.host.submit(rev, changes, c)
    }
    fn release(&self, session: Option<&str>) {
        if session.is_none() {
            if let Ok(mut guard) = self.runtime.lock() {
                guard.take();
            }
        } else if let Ok(runtime) = self.active() {
            if let Ok(mut edits) = runtime.edits.lock() {
                self.host.release(session);
                edits.epoch = edits.epoch.wrapping_add(1);
                if let Some(id) = session {
                    edits.uris.remove(id);
                }
            }
            if let Ok(mut cache) = runtime.cache.lock() {
                cache.take();
            }
        }
    }
    fn log(&self, msg: &str) {
        if self.active().is_ok() {
            self.host.log(msg)
        }
    }
    fn progress(&self, done: u64, total: u64) {
        if self.active().is_ok() {
            self.host.progress(done, total)
        }
    }
}
#[cfg(test)]
mod coverage;
mod editor;
mod views;

#[cfg(test)]
mod projection_tests {
    use super::*;
    use hyper_lsp_core::{
        Budget, collect,
        shared::{Runtime, WorkspaceFiles},
    };
    const API: &str = "file:///fixture/M.java";
    const CALLER: &str = "file:///fixture/Z.java";
    const IMPL: &str = "file:///fixture/A.java";
    #[test]
    fn direct_method_projection_distinguishes_javadoc_from_generated_methods() {
        let scan = MethodScan {
            name: "getTime".into(),
            owner: "p.Clock".into(),
            zero_arg: true,
            row_bytes: 0,
        };
        let unrelated = "/** @return duration */ @Deprecated class D { @Override public String toString(){return \"d\";} }";
        let mut parser = Parser::new();
        parser
            .set_language(&tree_sitter_java::LANGUAGE.into())
            .unwrap();
        for (source, expected) in [
            (unrelated, false),
            (
                "import lombok.Getter; @Getter class Clock {long time;}",
                true,
            ),
            ("@lombok.Data class Clock {long time;}", true),
            ("@Deprecated class Clock {long getTime(){return 0;}}", true),
        ] {
            let unit = parse(&mut parser, source);
            assert!(!unit.syntax_gap);
            assert_eq!(
                method_target(unit, &scan.name, &scan.owner, Operation::Definition).is_some(),
                expected
            );
            assert_eq!(scan.may_contribute(source, Operation::Definition), expected);
        }
        assert!(!scan.may_contribute(unrelated, Operation::References));
        assert!(scan.may_contribute(
            "package p; @Deprecated interface Clock {}",
            Operation::References
        ));
        assert!(scan.may_contribute(unrelated, Operation::Implementation));
    }
    struct Project;
    impl WorkspaceFiles for Project {
        fn visit(&self, _: &Cancellation, f: &mut dyn FnMut(&str) -> Result<()>) -> Result<()> {
            f(IMPL)?;
            for i in 0..128 {
                f(&format!("file:///fixture/F{i:03}.java"))?;
            }
            f(API)?;
            f(CALLER)
        }
        fn read(&self, u: &str) -> Result<Arc<str>> {
            match u {
                API => Ok("interface M { void find(Long x); void find(String x); }".into()),
                CALLER => Ok("class Z { M m; void go(Long n, String s){m.find(n);m.find(s);} }".into()),
                IMPL => Ok("class A extends F000 { public void find(String s){} public void find(Long n){} }".into()),
                "file:///fixture/F000.java" => Ok("abstract class F000 implements M {}".into()),
                "file:///fixture/F127.java" => Ok("class F127 { void broken(".into()),
                _ if u.starts_with("file:///fixture/F") => {
                    let name = u.rsplit('/').next().unwrap().trim_end_matches(".java");
                    let fields = (0..96).map(|n| format!("int x{n};")).collect::<String>();
                    Ok(format!("class {name} {{ {fields} }}").into())
                }
                _ => Err(Error::Denied)
            }
        }
    }
    #[test]
    fn method_pages_drop_unrelated_sites_before_resolution() {
        let rt = Runtime::new("W", "file:///fixture/", Arc::new(Budget::new(16_000_000))).unwrap();
        let p = JavaFacts::install(&rt, 4_000_000)
            .unwrap()
            .provider_with_files(rt.session("S").unwrap(), Arc::new(Project));
        let h = p.attach("W", Value::Null, 4_000_000).unwrap();
        let c = Cancellation::default();
        let mut resident = vec![];
        for (op, src, dst, needle) in [
            ("definition", CALLER, API, "find(Long"),
            ("implementation", API, IMPL, "find(Long"),
            ("references", API, CALLER, "find(n)"),
        ] {
            let pos = Project.read(src).unwrap().find("find").unwrap();
            let q: Request = serde_json::from_value(serde_json::json!({
                "contract":"H1","operation":op,"workspaceId":"W","sessionId":"S","revision":h.revision(),"requestId":"x",
                "document":{"uri":src,"version":1},"position":{"line":0,"character":pos},"limit":1,"includeDeclaration":false
            })).unwrap();
            let page = collect(&p, &h, &q, &c);
            if op == "references" {
                assert_eq!(page.status, Status::Partial);
                assert!(!page.complete && page.reason.is_some());
            }
            assert_eq!(page.items.len(), 1, "{op} {page:?}");
            assert!(page.next_cursor.is_none());
            assert_eq!(page.items[0].uri, dst);
            assert_eq!(
                page.items[0].range.start.character as usize,
                Project.read(dst).unwrap().find(needle).unwrap()
            );
            resident.push(
                p.with_engine(&h, &q, &c, |engine, _| {
                    Ok(engine.files.values().map(|u| u.sites.len()).sum::<usize>())
                })
                .unwrap(),
            );
        }
        assert!(
            resident.iter().all(|&n| n < 32),
            "retained sites {resident:?}"
        );
    }
}
use hyper_lsp_core::shared::{CandidateQuery, CandidateScope};
impl JavaProvider {
    pub fn calibrate(&mut self, id: &str, c: &Cancellation) -> Result<bool> {
        self.covered = None;
        self.mapper_scope = None;
        let shared = self.shared.as_ref().ok_or(Error::Invalid)?;
        self.covered = self.host.prepare_candidates(id, shared.spec(), c)?;
        // Only retain the XML exception set for this exact bound revision. A
        // write, a different binding, or a lost epoch invalidates the Java scope
        // before it can authorize any negative. No XML fact is a negative
        // without an independent mapper proof. Keep every unprojected XML.
        if self.covered.is_some() && std::env::var("PAIR").as_deref() != Ok("reach") {
            let analysis = shared.mapper_spec();
            if let Some(scope) = self.host.prepare_candidates(id, analysis, c)? {
                let mut keep = BTreeMap::new();
                let complete = self.host.visit_candidates(
                    &scope,
                    CandidateQuery {
                        session: id,
                        revision: self.host.revision(),
                        analysis,
                        proven_keys: Some(&["*".to_owned()]),
                    },
                    c,
                    &mut |uri| {
                        if uri.ends_with(".xml") && !uri.ends_with("/pom.xml") {
                            let lease = self
                                .host
                                .reserve(uri.len() + std::mem::size_of::<(String, Lease)>() * 4)?;
                            keep.insert(uri.to_owned(), lease);
                        }
                        Ok(())
                    },
                )?;
                if complete {
                    self.mapper_scope = Some(keep);
                }
            }
        }
        Ok(self.covered.is_some())
    }
    fn query_keys(&self, h: &Handle, r: &Request, c: &Cancellation) -> Result<Option<Vec<String>>> {
        let (Some(index), Some(shared), Some(doc)) = (&self.covered, &self.shared, &r.document)
        else {
            return Ok(None);
        };
        if !doc.uri.ends_with(".java")
            || !matches!(
                r.operation,
                Operation::Definition | Operation::References | Operation::Implementation
            )
        {
            return Ok(None);
        }
        let unit = shared.unit(h, &r.session_id, &doc.uri, c)?;
        let Some(m) = method_filter(r, &unit).filter(|x| x.zero_arg) else {
            return Ok(None);
        };
        let mut keys = vec!["*".to_owned()];
        if r.operation == Operation::References {
            let pos = r.position.as_ref().ok_or(Error::Invalid)?;
            let (i, site) =
                super::site_at(&unit, pos.line, pos.character as usize).ok_or(Error::Invalid)?;
            if site.call || unit.competing_imports.contains_key(&i) {
                return Ok(None);
            }
            keys.push(format!("Q/{}/{}", m.name, m.owner));
            keys.push(format!("C/{}", m.name));
            keys.push(format!("O/{}", m.owner));
        } else {
            keys.push(format!("D/{}", m.name));
        }
        let select = |keys: &[String], paths: &mut std::collections::BTreeSet<String>| {
            self.host.visit_candidates(
                index,
                CandidateQuery {
                    session: &r.session_id,
                    revision: r.revision,
                    analysis: shared.spec(),
                    proven_keys: Some(keys),
                },
                c,
                &mut |u| {
                    if u.ends_with(".xml")
                        && !u.ends_with("/pom.xml")
                        && self
                            .mapper_scope
                            .as_ref()
                            .is_some_and(|xs| !xs.contains_key(u))
                    {
                        return Ok(());
                    }
                    paths.insert(u.to_owned());
                    Ok(())
                },
            )
        };
        let mut paths = std::collections::BTreeSet::new();
        if !select(&keys, &mut paths)? {
            return Ok(None);
        }
        if r.operation == Operation::Implementation {
            let mut frontier = vec![m.owner.to_string()];
            let mut known = std::collections::BTreeSet::from([m.owner.to_string()]);
            let mut expanded = std::collections::BTreeSet::new();
            let mut edges = std::collections::BTreeMap::<String, Vec<String>>::new();
            let mut scan = paths
                .iter()
                .filter(|uri| uri.ends_with(".java"))
                .cloned()
                .collect::<Vec<_>>();
            let mut probes = 0;
            while !frontier.is_empty() {
                let todo = frontier
                    .iter()
                    .map(|n| format!("P/{n}"))
                    .collect::<Vec<_>>();
                probes += todo.len();
                let mut selected = std::collections::BTreeSet::new();
                if !select(&todo, &mut selected)? {
                    return Ok(None);
                }
                scan.extend(selected.into_iter().filter(|u| u.ends_with(".java")));
                for uri in scan.drain(..) {
                    if c.cancelled() {
                        return Err(Error::Cancelled);
                    }
                    if !expanded.insert(uri.clone()) {
                        continue;
                    }
                    let row = shared.scan_unit(h, &r.session_id, &uri, c)?;
                    paths.insert(uri);
                    for (child, parents) in &row.parents {
                        for parent in parents {
                            edges.entry(parent.clone()).or_default().push(child.clone());
                        }
                    }
                    for (child, parent) in &row.base {
                        edges.entry(parent.clone()).or_default().push(child.clone());
                    }
                }
                // Every uncovered file was included in the initial wildcard set.
                // Later hits can include intermediate classes unrelated to the
                // current owner. Retain edges, but only query reachable parents.
                let mut next = Vec::new();
                for parent in frontier {
                    for child in edges.remove(&parent).unwrap_or_default() {
                        if known.insert(child.clone()) {
                            next.push(child)
                        }
                    }
                }
                frontier = next;
            }
            println!("PROBES owner_keys={probes} files={}", expanded.len());
        }

        Ok(Some(paths.into_iter().collect()))
    }
}
