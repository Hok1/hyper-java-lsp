use super::*;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};

// Only unique, source-backed nominal declarations can prove widening.
// Never erase generic arguments or infer a type from its simple name.
#[derive(Default)]
struct Nominal<'a>(HashMap<&'a str, Option<&'a Unit>>);
fn masked(unit: &Unit, name: &str) -> bool {
    unit.conflicting_imports
        .iter()
        .any(|m| m == name.rsplit('.').next().unwrap_or(name))
}
fn masked_args(u: &Unit, s: &Site) -> bool {
    u.masked_args.contains(&(s.line, s.col))
}
fn can_widen(hit: &Site, source: &Unit) -> bool {
    hit.call
        && hit.kind == "method"
        && !masked_args(source, hit)
        && !hit.args.iter().any(|a| a == "?")
        && hit.args.iter().any(|a| {
            !matches!(
                a.as_str(),
                "int"
                    | "long"
                    | "short"
                    | "byte"
                    | "boolean"
                    | "float"
                    | "double"
                    | "char"
                    | "String"
                    | "Long"
                    | "Integer"
                    | "Boolean"
                    | "Short"
                    | "Character"
                    | "Double"
                    | "Float"
                    | "Byte"
                    | "Object"
            )
        })
}
impl Nominal<'_> {
    fn narrower(&self, sub: &str, sup: &str) -> bool {
        if sub == sup {
            return true;
        }
        let mut seen = std::collections::HashSet::new();
        let mut todo = vec![sub];
        while let Some(name) = todo.pop() {
            if !seen.insert(name) {
                continue;
            }
            let Some(Some(unit)) = self.0.get(name) else {
                continue;
            };
            if name == sup {
                return true;
            }
            todo.extend(
                unit.base
                    .get(name)
                    .filter(|n| !masked(unit, n))
                    .map(String::as_str),
            );
            todo.extend(
                unit.parents
                    .get(name)
                    .into_iter()
                    .flatten()
                    .filter(|n| !masked(unit, n))
                    .map(String::as_str),
            );
        }
        false
    }
    fn applicable(&self, actual: &Site, formal: &Site) -> bool {
        actual.args.len() == formal.args.len()
            && actual
                .args
                .iter()
                .zip(&formal.args)
                .all(|(a, b)| self.narrower(a, b))
    }
    fn accepts(&self, m: &Site, call: &Site, unit: &Unit) -> bool {
        let rows = &unit.sites;
        if m.accepts(call, rows) {
            return true;
        }
        if self.0.is_empty()
            || masked_args(unit, m)
            || m.kind != "method"
            || !self.applicable(call, m)
        {
            return false;
        }
        !rows.iter().any(|other| {
            !other.call
                && other.kind == m.kind
                && other.name == m.name
                && other.owner == m.owner
                && other.args != m.args
                && !masked_args(unit, other)
                && self.applicable(call, other)
                && self.applicable(other, m)
                && !self.applicable(m, other)
        })
    }
}

fn site_at(unit: &Unit, line: u32, col: usize) -> Option<(usize, &Site)> {
    unit.sites
        .iter()
        .enumerate()
        .find(|(_, x)| line == x.line && (x.col as usize..x.end as usize).contains(&col))
}

// Mapper type attributes point to a declaration, not a zero-argument call.
// Use only facts from the visible target unit, including its actual modifiers.
fn mapper_type_detail(unit: &Unit, index: usize, site: &Site) -> String {
    let access = if unit.top_level.contains(&(index, true)) {
        "public "
    } else {
        ""
    };
    let mut text = format!("{access}{} {}", site.kind, site.name);
    if let Some(parent) = unit.base.get(site.owner.as_ref())
        && let Some((base, args)) = crate::java::applied(parent)
    {
        text.push_str(" extends ");
        text.push_str(if args.is_empty() {
            base.rsplit('.').next().unwrap_or(base)
        } else {
            parent
        });
    }
    if site.owner.contains('.') {
        text.push('\n');
        text.push_str(&site.owner);
    }
    text
}

fn page_position(r: &Value, generation: u64) -> Option<(String, usize)> {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hash = DefaultHasher::new();
    generation.hash(&mut hash);
    for key in [
        "workspaceId",
        "revision",
        "sessionId",
        "operation",
        "query",
        "document",
        "position",
        "includeDeclaration",
        "limit",
    ] {
        r[key].hash(&mut hash)
    }
    let tag = format!("{:x}-", hash.finish());
    let offset = if r["cursor"].is_null() {
        0
    } else {
        r["cursor"]
            .as_str()?
            .strip_prefix(&tag)?
            .parse::<usize>()
            .ok()?
    };
    Some((tag, offset))
}

fn symbol_value(uri: &str, x: &Site) -> Value {
    json!({
        "uri":uri,"name":x.name,"kind":x.kind,"detail":x.owner.as_ref(),
        "confidence":"exact","providerId":"java",
        "range":{"start":{"line":x.line,"character":x.col},"end":{"line":x.line,"character":x.end}}
    })
}

pub struct Provider {
    modules: maven::Modules,
    generation: u64,
    overlays: HashMap<String, HashMap<String, (u64, Unit)>>,
    workspace: String,
    revision: u64,
    files: BTreeMap<String, Unit>,
}
pub fn create_provider(
    workspace: &str,
    revision: u64,
    root: &str,
    docs: &Value,
) -> Result<Provider, String> {
    let sources = docs
        .as_object()
        .ok_or("documents")?
        .iter()
        .map(|(path, v)| Ok((path.clone(), v.as_str().ok_or("source")?.to_owned())));
    from_sources(workspace, revision, root, sources)
}
/// Consumes one authorized, root-relative UTF-8 source at a time.
pub fn from_sources(
    workspace: &str,
    revision: u64,
    root: &str,
    sources: impl IntoIterator<Item = Result<(String, String), String>>,
) -> Result<Provider, String> {
    let mut parser = Parser::new();
    parser
        .set_language(&tree_sitter_java::LANGUAGE.into())
        .map_err(|e| e.to_string())?;
    load_units(workspace, revision, root, sources, |_, src| {
        Ok(parse(&mut parser, &src))
    })
}

// The CLI owns one short-lived materialization; no decoded project survives the command.
fn load_units(
    workspace: &str,
    revision: u64,
    root: &str,
    sources: impl IntoIterator<Item = Result<(String, String), String>>,
    mut java: impl FnMut(&str, String) -> Result<Unit, String>,
) -> Result<Provider, String> {
    let base = url::Url::parse(root).map_err(|e| e.to_string())?;
    if !root.ends_with('/')
        || base.scheme() != "file"
        || base.query().is_some()
        || base.fragment().is_some()
    {
        return Err("invalid root".into());
    }
    let mut modules = maven::Modules::default();
    let mut files = BTreeMap::new();
    for entry in sources {
        let (path, source) = entry?;
        if config::supported(&path) || path.ends_with(".java") || path.ends_with(".xml") {
            if path.contains(['\\', ':']) || path.split('/').any(|t| matches!(t, "" | "." | "..")) {
                return Err("invalid path".into());
            }
            let mut uri = base.clone();
            uri.path_segments_mut()
                .map_err(|_| "invalid root")?
                .pop_if_empty()
                .extend(path.split('/'));
            let src = source.as_str();
            if uri.as_str().ends_with("/pom.xml") {
                modules.add(uri.as_str(), src);
                continue;
            }
            let unit = if config::supported(&path) {
                config::parse(&path, src)
            } else if path.ends_with(".xml") {
                mapper(src)
            } else {
                java(uri.as_str(), source)?
            };
            files.insert(uri.into(), unit);
        }
    }
    modules.resolve();
    Ok(Provider {
        modules,
        generation: 0,
        overlays: HashMap::new(),
        workspace: workspace.into(),
        revision,
        files,
    })
}
impl Route {
    fn matches_path(&self, query: &str) -> bool {
        #[cfg(test)]
        crate::route_probe::VISITS.with(|n| n.set(n.get() + 1));
        self.path.contains(query)
    }

    fn confidence(&self) -> hyper_lsp_core::Confidence {
        if self.dynamic
            || self.method == "ANY"
            || self.path.contains("${")
            || self.path.contains("#{")
        {
            hyper_lsp_core::Confidence::Inferred
        } else {
            hyper_lsp_core::Confidence::Exact
        }
    }
}

// One source entry can supplement a missing target, never establish
// project-wide coverage or displace an existing local candidate.
fn needs_entry(request: &Value, local: &Value) -> bool {
    matches!(
        request["operation"].as_str(),
        Some("definition" | "typeDefinition" | "hover")
    ) && local["status"] == "partial"
        && local["items"].as_array().is_some_and(Vec::is_empty)
        && request["cursor"].is_null()
}

// The tag detects accidental page reuse. Authority comes from the host
// supplying an authorized entry again on every request, never the cursor.
fn entry_tag(uri: &str, text: &str) -> String {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hash = DefaultHasher::new();
    (uri, text).hash(&mut hash);
    format!("{:x}:", hash.finish())
}

fn mark_entry_page(result: &mut Value, prefix: &str, tag: &str) {
    if result["status"] == "ok" || result["status"] == "partial" {
        result["status"] = json!("partial");
        result["complete"] = json!(false);
        result["reason"] = json!("Only one authorized dependency source was searched");
        if let Some(cursor) = result["nextCursor"].as_str() {
            result["nextCursor"] = json!(format!("{prefix}{tag}{cursor}"));
        }
        if let Some(items) = result["items"].as_array_mut() {
            for item in items {
                item["confidence"] = json!("inferred");
            }
        }
    }
}

impl Provider {
    /// Replace a base document only after the host has read back its saved contents.
    pub fn confirm_saved(&mut self, uri: &str, text: &str) -> Result<u64, String> {
        let base = self.files.get_mut(uri).ok_or("outside snapshot")?;
        let mut parser = Parser::new();
        parser
            .set_language(&tree_sitter_java::LANGUAGE.into())
            .map_err(|e| e.to_string())?;
        *base = if config::supported(uri) {
            config::parse(uri, text)
        } else if uri.ends_with(".xml") {
            mapper(text)
        } else {
            parse(&mut parser, text)
        };
        self.revision += 1;
        self.generation += 1;
        Ok(self.revision)
    }
    pub fn contains(&self, uri: &str) -> bool {
        self.files.contains_key(uri)
    }
    pub fn change(
        &mut self,
        session: &str,
        uri: &str,
        version: u64,
        source: &str,
    ) -> Result<(), String> {
        if !self.files.contains_key(uri) {
            return Err("outside snapshot".into());
        }
        let entries = self.overlays.entry(session.into()).or_default();
        if entries.get(uri).is_some_and(|(v, _)| *v >= version) {
            return Err("stale".into());
        }
        let mut parser = Parser::new();
        parser
            .set_language(&tree_sitter_java::LANGUAGE.into())
            .map_err(|e| e.to_string())?;
        self.generation += 1;
        entries.insert(
            uri.into(),
            (
                version,
                if config::supported(uri) {
                    config::parse(uri, source)
                } else if uri.ends_with(".xml") {
                    mapper(source)
                } else {
                    parse(&mut parser, source)
                },
            ),
        );
        Ok(())
    }
    pub fn close(&mut self, session: &str, uri: &str) {
        if let Some(entries) = self.overlays.get_mut(session) {
            if entries.remove(uri).is_some() {
                self.generation += 1;
            }
            if entries.is_empty() {
                self.overlays.remove(session);
            }
        }
    }
    pub fn query(&self, r: &Value) -> Value {
        self.query_with(r, &AtomicBool::new(false), usize::MAX)
    }
    pub fn query_with(&self, r: &Value, cancel: &AtomicBool, remaining: usize) -> Value {
        self.search(
            r,
            &|| cancel.load(Ordering::Relaxed),
            remaining,
            None,
            false,
        )
    }
    /// A trusted caller supplies the same immutable workspace grant and one
    /// selected dependency URI. Never take this URI from a project or H1 field.
    /// Only the host reads content. A single grant cannot prove classpath coverage.
    pub fn query_with_dependency(
        &self,
        r: &Value,
        host: &dyn hyper_lsp_core::HostServices,
        uri: &str,
        cancel: &hyper_lsp_core::Cancellation,
        limit: usize,
    ) -> hyper_lsp_core::Result<Value> {
        use hyper_lsp_core::Error;
        let guard = || {
            if cancel.cancelled() {
                Err(Error::Cancelled)
            } else if host.revision() != self.revision {
                Err(Error::Stale)
            } else {
                Ok(())
            }
        };
        guard()?;
        let continuation = r["cursor"].as_str().and_then(|v| v.strip_prefix("dep:"));
        let mut request = r.clone();
        if continuation.is_some() {
            request["cursor"] = Value::Null;
        }
        let local = self.search(&request, &|| cancel.cancelled(), usize::MAX, None, false);
        guard()?;
        if !needs_entry(&request, &local) {
            return if continuation.is_some() {
                Err(Error::Stale)
            } else {
                Ok(local)
            };
        }
        if !uri.ends_with(".java") || self.contains(uri) {
            return Err(Error::Invalid);
        }
        let text = host.read_dependency(uri)?;
        guard()?;
        if text.len() > limit.min(2 * 1024 * 1024) {
            return Err(Error::BudgetExceeded);
        }
        let _lease = host.reserve(text.len())?;
        let tag = entry_tag(uri, &text);
        if let Some(cursor) = continuation {
            request["cursor"] = json!(cursor.strip_prefix(&tag).ok_or(Error::Stale)?);
        }
        let mut parser = Parser::new();
        parser
            .set_language(&tree_sitter_java::LANGUAGE.into())
            .map_err(|_| Error::Unavailable)?;
        let unit = parse(&mut parser, &text);
        guard()?;
        let mut result = self.search(
            &request,
            &|| cancel.cancelled(),
            usize::MAX,
            Some((&uri.to_owned(), &unit)),
            false,
        );
        guard()?;
        if host.read_dependency(uri)? != text {
            return Err(Error::Stale);
        }
        guard()?;
        mark_entry_page(&mut result, "dep:", &tag);
        Ok(result)
    }
    /// Search one host-authorized source entry for a definition, type definition or hover.
    /// The host supplies the bytes and the trusted URI. No filesystem lookup occurs.
    #[cfg(feature = "sources-jar")]
    pub fn query_with_source(
        &self,
        r: &Value,
        uri: &str,
        archive: &[u8],
        limit: usize,
    ) -> Result<Value, String> {
        use std::io::{Cursor, Read};
        let continuation = r["cursor"].as_str().and_then(|v| v.strip_prefix("jar:"));
        let mut request = r.clone();
        if continuation.is_some() {
            request["cursor"] = Value::Null;
        }
        let local = self.query(&request);
        if !needs_entry(&request, &local) {
            return if continuation.is_some() {
                Err("stale".into())
            } else {
                Ok(local)
            };
        }
        let (base, path) = uri
            .strip_prefix("jar:")
            .and_then(|s| s.split_once("!/"))
            .ok_or("invalid entry")?;
        if !base.starts_with("file:///")
            || !path.ends_with(".java")
            || path.contains(['%', ':', '\\', '#', '?'])
            || path.split('/').any(|s| matches!(s, "." | ".." | ""))
        {
            return Err("invalid entry".into());
        }
        if archive.len() > 32 * 1024 * 1024 {
            return Err("budgetExceeded".into());
        }
        let mut zip = zip::ZipArchive::new(Cursor::new(archive)).map_err(|_| "invalid archive")?;
        let entry = zip.by_name(path).map_err(|_| "missing source")?;
        let limit = limit.min(2 * 1024 * 1024) as u64;
        if entry.size() > limit {
            return Err("budgetExceeded".into());
        }
        let mut text = String::new();
        entry
            .take(limit + 1)
            .read_to_string(&mut text)
            .map_err(|_| "invalid source")?;
        if text.len() as u64 > limit {
            return Err("budgetExceeded".into());
        }
        let tag = entry_tag(uri, &text);
        if let Some(cursor) = continuation {
            request["cursor"] = json!(cursor.strip_prefix(&tag).ok_or("stale")?);
        }
        let mut parser = Parser::new();
        parser
            .set_language(&tree_sitter_java::LANGUAGE.into())
            .map_err(|e| e.to_string())?;
        let unit = parse(&mut parser, &text);
        let mut result = self.search(
            &request,
            &|| false,
            usize::MAX,
            Some((&uri.to_owned(), &unit)),
            false,
        );
        mark_entry_page(&mut result, "jar:", &tag);
        Ok(result)
    }
    fn search(
        &self,
        r: &Value,
        cancel: &dyn Fn() -> bool,
        mut remaining: usize,
        extra: Option<(&String, &Unit)>,
        hosted: bool,
    ) -> Value {
        let stop = |status: &str| json!({"contract":"H1","requestId":r["requestId"],"workspaceId":r["workspaceId"],"sessionId":r["sessionId"],"revision":r["revision"],"status":status,"complete":false,"nextCursor":null,"items":[]});
        if r["contract"] != "H1"
            || !matches!(
                r["operation"].as_str(),
                Some(
                    "typeDefinition"
                        | "hover"
                        | "workspaceSymbol"
                        | "documentSymbol"
                        | "routes"
                        | "definition"
                        | "implementation"
                        | "references"
                )
            )
        {
            return stop("unsupported");
        }
        if r["sessionId"].as_str().is_none_or(str::is_empty) || r["requestId"].is_null() {
            return stop("error");
        }
        if r["revision"] != self.revision || r["workspaceId"] != self.workspace {
            return stop("stale");
        }
        if cancel() {
            return stop("cancelled");
        }
        if !matches!(r["operation"].as_str(), Some("workspaceSymbol" | "routes"))
            && r["document"]["uri"]
                .as_str()
                .is_none_or(|u| !self.files.contains_key(u))
        {
            return stop("error");
        }
        let session = self
            .overlays
            .get(r["sessionId"].as_str().unwrap_or_default());
        let overlay = |u: &str| session.and_then(|m| m.get(u));
        let current = |u: &str| overlay(u).map(|(_, f)| f).or_else(|| self.files.get(u));
        if !hosted
            && let Some(uri) = r["document"]["uri"].as_str()
            && r["document"]["version"] != overlay(uri).map_or(1, |(v, _)| *v)
        {
            return stop("stale");
        }
        let visible = || {
            self.files
                .iter()
                .map(|(uri, base)| (uri, overlay(uri).map_or(base, |(_, unit)| unit)))
                .chain(extra)
        };
        let mut inferred = false;
        let mut test_gap = false;
        let mut shadowed_test_call = false;
        let mut items: Vec<Value> = vec![];
        let limit = r["limit"].as_u64().unwrap_or(50).clamp(1, 200) as usize;
        let Some((tag, offset)) = page_position(r, self.generation) else {
            return stop("stale");
        };
        let mut total = 0;
        let mut emit = |item: &dyn Fn() -> Value| {
            if total >= offset && items.len() < limit {
                items.push(item())
            }
            total += 1;
        };
        let pos = &r["position"];
        let col = pos["character"].as_u64().unwrap_or(u64::MAX) as usize;
        if matches!(
            r["operation"].as_str(),
            Some("workspaceSymbol" | "documentSymbol")
        ) {
            let q = r["query"].as_str().unwrap_or_default().to_lowercase();
            for (uri, f) in visible() {
                if r["operation"] == "documentSymbol" && r["document"]["uri"] != *uri {
                    continue;
                }
                for x in &f.sites {
                    if cancel() {
                        return stop("cancelled");
                    }
                    if remaining == 0 {
                        return stop("budgetExceeded");
                    }
                    remaining -= 1;
                    if !x.call && x.name.to_lowercase().contains(&q) {
                        emit(&|| symbol_value(uri, x));
                    }
                }
            }
        } else if r["operation"] == "routes" {
            for (uri, f) in visible() {
                for route in &f.routes {
                    if cancel() {
                        return stop("cancelled");
                    }
                    if remaining == 0 {
                        return stop("budgetExceeded");
                    }
                    remaining -= 1;
                    if route.matches_path(r["query"].as_str().unwrap_or_default()) {
                        emit(
                            &|| json!({"workspaceId":self.workspace,"revision":self.revision,"method":route.method,"path":route.path,"direction":"definition","confidence":route.confidence(),"uri":uri,"range":{"start":{"line":route.line,"character":route.col},"end":{"line":route.line,"character":route.end}}}),
                        );
                    }
                }
            }
        } else if let Some((source, index, hit)) = r["document"]["uri"]
            .as_str()
            .and_then(current)
            .and_then(|f| {
                site_at(f, pos["line"].as_u64()?.try_into().ok()?, col)
                    .map(|(i, x)| (f, i, std::borrow::Cow::Borrowed(x)))
                    .or_else(|| {
                        f.type_hit(pos["line"].as_u64()? as usize, col)
                            .map(|x| (f, usize::MAX, std::borrow::Cow::Owned(x)))
                    })
            })
        {
            let mut hit = hit;
            for (site, pos, owner, name) in &source.nested {
                if *site != index {
                    continue;
                }
                let mut returns = Vec::new();
                for (uri, f) in visible() {
                    if cancel() {
                        return stop("cancelled");
                    }
                    if !self
                        .modules
                        .visible(r["document"]["uri"].as_str().unwrap(), uri)
                    {
                        continue;
                    }
                    for (i, m) in f.sites.iter().enumerate() {
                        if remaining == 0 {
                            return stop("budgetExceeded");
                        }
                        remaining -= 1;
                        if !m.call
                            && m.kind == "method"
                            && m.owner.as_ref() == owner
                            && m.name == *name
                            && m.args.is_empty()
                            && let Some(t) = f.type_at(i)
                        {
                            returns.push(t.as_str())
                        }
                    }
                }
                if let [ty] = returns.as_slice() {
                    hit.to_mut().args[*pos] = ty.to_string();
                }
            }
            let hit = hit.as_ref();
            let mut resolved = hit.owner.as_ref();
            let competing = source.competing_imports.get(&index);
            inferred |= competing.is_some();
            // A mapper return supplies candidates, never proof of the configured alias.
            let mut alias_targets = None;
            let from_xml = r["document"]["uri"].as_str().unwrap().ends_with(".xml");
            let mapper_type_hover = from_xml && r["operation"] == "hover" && hit.kind == "class";
            if (r["operation"] == "definition" || mapper_type_hover)
                && let Some(aliases) = &source.xml_aliases
                && let Some(queries) = aliases.queries_for(index)
            {
                inferred = true;
                let targets = alias_targets.insert(std::collections::HashSet::new());
                // Borrow only edges and owners for this one property. Never combine
                // a field in a hidden module with a visible mapper declaration.
                let mut parents = HashMap::new();
                let mut fields = std::collections::HashSet::new();
                for (uri, file) in visible() {
                    if !uri.ends_with(".java")
                        || uri.contains("/src/test/")
                            && !r["document"]["uri"]
                                .as_str()
                                .unwrap()
                                .contains("/src/test/")
                            && !self
                                .modules
                                .both_modeled(r["document"]["uri"].as_str().unwrap(), uri)
                        || !self
                            .modules
                            .visible(r["document"]["uri"].as_str().unwrap(), uri)
                    {
                        continue;
                    }
                    for (i, method) in file.sites.iter().enumerate() {
                        if cancel() {
                            return stop("cancelled");
                        }
                        if remaining == 0 {
                            return stop("budgetExceeded");
                        }
                        remaining -= 1;
                        if hit.kind == "field" && !method.call {
                            let owner = method.owner.as_ref();
                            if method.kind == "class" {
                                let parent = file
                                    .base
                                    .get(owner)
                                    .filter(|_| !file.syntax_gap)
                                    .and_then(|name| crate::java::applied(name))
                                    .map(|(base, _)| base);
                                // Duplicate class definitions cannot prove a superclass.
                                parents
                                    .entry(owner)
                                    .and_modify(|edge| *edge = None)
                                    .or_insert(parent);
                            } else if method.kind == "field" && method.name == hit.name {
                                fields.insert(owner);
                            }
                        }
                        if method.call
                            || method.kind != "method"
                            || method.owner.as_ref() != aliases.namespace
                            || !queries.contains(&method.name)
                        {
                            continue;
                        }
                        if let Some(ty) = file.type_at(i)
                            && let Some((base, args)) = crate::java::applied(ty)
                        {
                            let target = match (base, args.as_slice()) {
                                (
                                    "java.util.List" | "java.util.Collection" | "java.util.Set",
                                    [arg],
                                ) => *arg,
                                (_, []) => base,
                                _ => continue,
                            };
                            if target
                                .rsplit('.')
                                .next()
                                .is_some_and(|short| short.eq_ignore_ascii_case(hit.owner.as_ref()))
                            {
                                targets.insert(target);
                            }
                        }
                    }
                }
                if hit.kind == "field" {
                    let mut visited = std::collections::HashSet::new();
                    for start in std::mem::take(targets) {
                        let mut current = start;
                        while visited.insert(current) {
                            if cancel() {
                                return stop("cancelled");
                            }
                            if fields.contains(current) {
                                targets.insert(current);
                                break;
                            }
                            let Some(&Some(parent)) = parents.get(current) else {
                                break;
                            };
                            current = parent;
                        }
                    }
                }
            }
            // A short alias without a mapped return must not accidentally match
            // a default-package class solely by spelling.
            if mapper_type_hover && !hit.owner.contains('.') && alias_targets.is_none() {
                return stop("partial");
            }
            let chain = source.chains.get(&index);
            let builder = hit.call
                && r["operation"] == "definition"
                && (chain.is_some_and(|v| {
                    v.last()
                        .is_some_and(|step| step.name == "builder" && step.arity == 0)
                }) || hit.name == "builder" && chain.is_none())
                && visible().any(|(_, f)| {
                    f.builders.iter().any(|s| s == hit.owner.as_ref())
                        && !f.sites.iter().any(|v| {
                            v.kind == "method"
                                && !v.call
                                && v.owner == hit.owner
                                && v.name == "builder"
                        })
                });
            if let Some(chain) = chain.filter(|_| !builder) {
                for step in chain.iter().rev() {
                    if let Some((base, args)) = crate::java::applied(resolved) {
                        match (base, step.name.as_str(), step.arity, args.as_slice()) {
                            (
                                "java.util.List" | "java.util.ArrayList" | "java.util.LinkedList",
                                "get",
                                1,
                                [value],
                            )
                            | ("java.util.Optional", "get", 0, [value])
                            | ("java.util.Map" | "java.util.HashMap", "get", 1, [_, value]) => {
                                resolved = value;
                                continue;
                            }
                            _ => {}
                        }
                    }
                    let mut targets = vec![];
                    for (u, f) in visible() {
                        if cancel() {
                            return stop("cancelled");
                        }
                        if !self
                            .modules
                            .visible(r["document"]["uri"].as_str().unwrap(), u)
                        {
                            continue;
                        }

                        for (i, method) in f.sites.iter().enumerate() {
                            if remaining == 0 {
                                return stop("budgetExceeded");
                            }
                            remaining -= 1;
                            if !method.call
                                && method.kind == "method"
                                && method.owner.as_ref() == resolved
                                && method.name == step.name
                                && method.args.len() == step.arity
                                && let Some(t) = f.type_at(i)
                            {
                                targets.push(if t == "$argument" {
                                    step.argument.as_deref().unwrap_or("")
                                } else {
                                    t.as_str()
                                })
                            }
                        }
                    }
                    if let [t] = targets.as_slice() {
                        resolved = t
                    } else {
                        resolved = "";
                        inferred = true;
                        break;
                    }
                }
            }
            if hit.call
                && r["operation"] == "definition"
                && let Some(base) = source.base.get(resolved)
                && !source.sites.iter().any(|v| {
                    !v.call
                        && v.owner.as_ref() == resolved
                        && v.name == hit.name
                        && v.args.len() == hit.args.len()
                })
            {
                resolved = base
            }
            let origin = r["document"]["uri"].as_str().unwrap();
            let mut nominal = Nominal::default();
            if r["operation"] == "definition" && can_widen(hit, source) {
                for (uri, u) in visible() {
                    if cancel() {
                        return stop("cancelled");
                    }
                    if !self.modules.visible(origin, uri)
                        || (uri.contains("/src/test/") && !origin.contains("/src/test/"))
                    {
                        continue;
                    }
                    for d in &u.sites {
                        if matches!(d.kind, "class" | "interface" | "record" | "enum") {
                            nominal
                                .0
                                .entry(&d.owner)
                                .and_modify(|entry| *entry = None)
                                .or_insert((!u.syntax_gap).then_some(u));
                        }
                    }
                }
            }
            let mut callers = self.modules.callers_of(origin);
            let mut descendants = std::collections::HashSet::new();
            if r["operation"] == "implementation" {
                let mut edges: HashMap<&str, Vec<&str>> = HashMap::new();
                for (uri, unit) in visible() {
                    if cancel() {
                        return stop("cancelled");
                    }
                    if !callers(uri) {
                        continue;
                    }
                    for (class, parents) in &unit.parents {
                        for parent in parents {
                            edges.entry(parent).or_default().push(class);
                        }
                    }
                    for (class, parent) in &unit.base {
                        edges.entry(parent).or_default().push(class);
                    }
                }
                let mut queue = vec![resolved];
                while let Some(owner) = queue.pop() {
                    for &child in edges.get(owner).into_iter().flatten() {
                        if child != resolved && descendants.insert(child) {
                            queue.push(child)
                        }
                    }
                }
            }
            let injection = source
                .injections
                .get(&index)
                .filter(|_| r["operation"] == "definition");
            let mut beans = Vec::new();
            let nested_select = from_xml && hit.kind == "statement" && hit.call;
            let xml_link = matches!(hit.kind, "sql" | "resultMap") || nested_select;
            let to_xml = xml_link
                || !from_xml
                    && !hit.call
                    && r["operation"] == "definition"
                    && self.files.keys().filter(|u| u.ends_with(".xml")).any(|u| {
                        current(u).unwrap().sites.iter().any(|x| {
                            x.kind == "statement"
                                && !x.call
                                && x.owner == hit.owner
                                && x.name == hit.name
                        })
                    });
            // Type navigation targets the declaration of the outer type. Keep
            // applied arguments intact for overload resolution and other queries.
            let typed = r["operation"] == "typeDefinition";
            let mut package_shadow = None;
            let declared_owner = if typed {
                source.type_at(index).and_then(|ty| {
                    let (owner, args) = crate::java::applied(ty)?;
                    // An explicit package defeats a short-name collision, but a
                    // local type can itself shadow the first package component.
                    if !args.is_empty() {
                        let scoped = &source.qualified_generic_sites;
                        let shadowable = match scoped.binary_search_by_key(&index, |&(i, _)| i) {
                            Ok(i) if scoped[i].1 => {
                                let head = owner.split('.').next()?;
                                let (top, _) = source.top_level.first()?;
                                let package =
                                    source.sites[*top].owner.rsplit_once('.').map(|(p, _)| p);
                                package_shadow = Some((package, head));
                                head
                            }
                            Ok(_) => return None,
                            Err(_) => owner.rsplit('.').next()?,
                        };
                        if source.sites.iter().any(|site| {
                            matches!(site.kind, "class" | "interface" | "enum" | "record")
                                && site.name == shadowable
                                && site.owner.as_ref() != owner
                        }) {
                            return None;
                        }
                    }
                    Some(owner)
                })
            } else {
                None
            };
            // Test callers can depend on production, even where production
            // cannot see tests. Keep forward navigation's scope unchanged.
            let reverse_method = r["operation"] == "references"
                && hit.kind == "method"
                && !hit.call
                && origin.ends_with(".java")
                && !origin.contains("/src/test/");
            let mut competing_types = Vec::new();
            if reverse_method {
                for (path, file) in visible() {
                    if cancel() {
                        return stop("cancelled");
                    }
                    if path != origin
                        && file.sites.iter().any(|s| {
                            matches!(s.kind, "class" | "interface" | "record" | "enum")
                                && s.owner == hit.owner
                        })
                    {
                        competing_types.push(path);
                    }
                }
            }
            for (uri, f) in visible() {
                if uri.ends_with(".xml") != to_xml {
                    continue;
                }
                if matches!(
                    r["operation"].as_str(),
                    Some("definition" | "typeDefinition" | "hover")
                ) && !self
                    .modules
                    .visible(r["document"]["uri"].as_str().unwrap(), uri)
                {
                    continue;
                }
                let test_caller =
                    reverse_method && uri.contains("/src/test/java/") && uri.ends_with(".java");
                if test_caller {
                    if cancel() {
                        return stop("cancelled");
                    }
                    if !callers(uri) {
                        continue;
                    }
                    test_gap |= f.syntax_gap;
                    let shadow = competing_types
                        .iter()
                        .any(|other| self.modules.visible(uri, other));
                    if shadow
                        && f.sites
                            .iter()
                            .any(|s| s.call && s.name == hit.name && s.owner == hit.owner)
                    {
                        shadowed_test_call = true;
                    }
                    if f.competing_imports.iter().any(|(idx, owners)| {
                        f.sites[*idx].name == hit.name
                            && owners.iter().any(|owner| owner == hit.owner.as_ref())
                    }) {
                        shadowed_test_call = true;
                    }
                    if shadow {
                        continue;
                    }
                } else if uri.contains("/src/test/")
                    && !(matches!(
                        r["operation"].as_str(),
                        Some("definition" | "typeDefinition" | "hover")
                    ) && self
                        .modules
                        .both_modeled(r["document"]["uri"].as_str().unwrap(), uri)
                        && uri.contains("/src/test/java/"))
                    && !r["document"]["uri"]
                        .as_str()
                        .unwrap_or_default()
                        .contains("/src/test/")
                {
                    continue;
                }
                if r["operation"] == "references"
                    && matches!(hit.kind, "type" | "class" | "interface" | "enum" | "record")
                    && let Some(spans) = f.uses.get(hit.owner.as_ref())
                {
                    for span in spans {
                        if cancel() {
                            return stop("cancelled");
                        }
                        if remaining == 0 {
                            return stop("budgetExceeded");
                        }
                        remaining -= 1;
                        emit(
                            &|| json!({"uri":uri,"name":hit.name,"kind":"type","confidence":"exact","providerId":"java","range":{"start":{"line":span.line,"character":span.col},"end":{"line":span.line,"character":span.end}}}),
                        );
                    }
                }
                for (site_index, x) in f.sites.iter().enumerate() {
                    if cancel() {
                        return stop("cancelled");
                    }
                    if remaining == 0 {
                        return stop("budgetExceeded");
                    }
                    remaining -= 1;
                    // Check only module-visible declarations, in the existing scan.
                    // A later shadow must also invalidate earlier emitted targets.
                    if let Some((package, head)) = package_shadow
                        && x.name == head
                        && matches!(x.kind, "class" | "interface" | "record" | "enum")
                    {
                        let scope = x.owner.rsplit_once('.').map(|(p, _)| p);
                        if scope == package
                            || scope == Some("java.lang")
                            || scope.is_some_and(|s| source.wildcard_scopes.iter().any(|v| v == s))
                        {
                            let mut page = stop("partial");
                            page["reason"] = json!("A visible type shadows the package qualifier");
                            return page;
                        }
                    }
                    if test_caller && f.competing_imports.contains_key(&site_index) {
                        continue;
                    }
                    let matches = match r["operation"].as_str() {
                        Some("implementation") => descendants.contains(x.owner.as_ref()),
                        _ => {
                            alias_targets.as_ref().map_or_else(
                                || x.owner.as_ref() == resolved,
                                |targets| targets.contains(x.owner.as_ref()),
                            ) || competing
                                .is_some_and(|owners| owners.iter().any(|v| v == x.owner.as_ref()))
                        }
                    };
                    let conditional = if nested_select && !x.call {
                        let Ok(id) = f
                            .xml_selects
                            .binary_search_by_key(&site_index, |(idx, _)| *idx)
                        else {
                            continue;
                        };
                        f.xml_selects[id].1
                    } else {
                        false
                    };
                    let eligible = if r["operation"] == "references" {
                        x.call || !test_caller && r["includeDeclaration"] == true
                    } else {
                        !x.call
                    };
                    let generated = x.kind == "field"
                        && hit.call
                        && r["operation"] == "definition"
                        && x.owner == hit.owner
                        && f.accessors.get(&(
                            x.owner.to_string(),
                            hit.name.clone(),
                            hit.args.len(),
                        )) == Some(&x.name)
                        && {
                            let boolean = f
                                .types
                                .iter()
                                .any(|(idx, ty)| *idx == site_index && ty == "boolean");
                            let alternate = boolean
                                .then(|| hit.name.strip_prefix("is"))
                                .flatten()
                                .map(|tail| format!("get{tail}"));
                            (!boolean
                                || hit.args.is_empty()
                                || matches!(
                                    hit.args[0].as_str(),
                                    "boolean" | "Boolean" | "java.lang.Boolean" | "?"
                                ))
                                && !f.sites.iter().any(|v| {
                                    !v.call
                                        && v.kind == "method"
                                        && v.owner == hit.owner
                                        && (v.name == hit.name
                                            || Some(&v.name) == alternate.as_ref())
                                        && v.args.len() == hit.args.len()
                                })
                        };
                    if let Some((ty, qualifier)) = injection {
                        if let Some(bean) = f.beans.get(&site_index)
                            && (bean.ty == *ty
                                || f.parents.get(&bean.ty).is_some_and(|v| v.contains(ty)))
                            && qualifier.as_ref().is_none_or(|q| *q == bean.name)
                        {
                            beans.push((bean.primary, uri, x));
                        }
                        continue;
                    }
                    let builder_target = builder
                        && x.owner == hit.owner
                        && f.builders.iter().any(|s| s == hit.owner.as_ref())
                        && ((matches!(hit.name.as_str(), "builder" | "build")
                            && hit.args.is_empty()
                            && x.kind == "class")
                            || (hit.args.len() == 1 && x.kind == "field" && x.name == hit.name));
                    let declared_type =
                        |kind: &str| matches!(kind, "class" | "interface" | "enum" | "record");
                    let type_link = (hit.kind == "type" && declared_type(x.kind))
                        || (x.kind == "type" && declared_type(hit.kind));
                    if typed
                        && (declared_owner == Some(x.owner.as_ref())
                            || hit.kind == "type" && hit.owner == x.owner)
                        && matches!(x.kind, "class" | "record" | "enum" | "interface")
                        || r["operation"] == "implementation"
                            && matches
                            && matches!(hit.kind, "class" | "interface")
                            && matches!(x.kind, "class" | "enum" | "record")
                        || builder_target
                        || generated
                        || !builder
                            && !typed
                            && injection.is_none()
                            && (type_link
                                || x.kind == hit.kind
                                || (hit.kind == "method" && x.kind == "statement")
                                || (hit.kind == "statement" && x.kind == "method"))
                            && eligible
                            && matches
                            && (x.name == hit.name
                                || alias_targets.is_some()
                                    && hit.kind == "class"
                                    && x.name.eq_ignore_ascii_case(&hit.name))
                            && (from_xml
                                || to_xml
                                || if hit.call && !x.call {
                                    nominal.accepts(x, hit, f)
                                } else if x.call && !hit.call {
                                    hit.accepts(x, &source.sites)
                                } else {
                                    x.args == hit.args
                                })
                    {
                        if !nominal.0.is_empty()
                            && f.sites.iter().any(|m| {
                                !m.call
                                    && m.owner == x.owner
                                    && m.name == x.name
                                    && m.args.len() == hit.args.len()
                                    && masked_args(f, m)
                            })
                        {
                            inferred = true;
                        }
                        inferred |= conditional || x.args.iter().chain(&hit.args).any(|a| a == "?");
                        if r["operation"] == "hover" {
                            emit(&|| {
                                let text = if mapper_type_hover {
                                    mapper_type_detail(f, site_index, x)
                                } else if from_xml && x.kind != "method" {
                                    format!("{} {}.{}", x.kind, x.owner, x.name)
                                } else {
                                    format!("{}.{}({})", x.owner, x.name, x.args.join(", "))
                                };
                                let range = json!({"start":{"line":hit.line,"character":hit.col},"end":{"line":hit.line,"character":hit.end}});
                                if hosted {
                                    json!({"uri":r["document"]["uri"],"name":x.name,"kind":x.kind,"detail":text,"confidence":"exact","providerId":"java","range":range})
                                } else {
                                    json!({"text":text,"range":range})
                                }
                            });
                            continue;
                        }
                        emit(
                            &|| json!({"uri":uri,"name":x.name,"kind":x.kind,"confidence":"exact","providerId":"java","range":{"start":{"line":x.line,"character":x.col},"end":{"line":x.line,"character":x.end}}}),
                        );
                    }
                }
            }
            if injection.is_some() {
                if beans.iter().filter(|b| b.0).count() == 1 {
                    beans.retain(|b| b.0)
                }
                inferred = beans.len() != 1;
                for (_, uri, x) in beans {
                    emit(
                        &|| json!({"uri":uri,"name":x.name,"kind":x.kind,"confidence":"exact","providerId":"java","range":{"start":{"line":x.line,"character":x.col},"end":{"line":x.line,"character":x.end}}}),
                    );
                }
            }
            if (hit.kind == "property" || !nominal.0.is_empty()) && total > 1 {
                inferred = true
            }
            if total == 0
                && (hit.call || r["operation"] == "typeDefinition")
                && matches!(
                    r["operation"].as_str(),
                    Some("definition" | "hover" | "typeDefinition")
                )
            {
                inferred = true
            }
        }
        if (r["document"]["uri"]
            .as_str()
            .is_some_and(|u| u.ends_with(".xml"))
            || items
                .first()
                .is_some_and(|i| i["uri"].as_str().is_some_and(|u| u.ends_with(".xml"))))
            && total > 1
        {
            inferred = true
        }
        let mut result = json!({"contract":"H1","requestId":r["requestId"],"workspaceId":r["workspaceId"],"sessionId":r["sessionId"],"revision":r["revision"],"status":"ok","complete":true,"nextCursor":if total>offset.saturating_add(limit){json!(format!("{tag}{}",offset+limit))}else{Value::Null},"items":items});
        if test_gap
            || matches!(
                r["operation"].as_str(),
                Some("workspaceSymbol" | "references")
            ) && visible().any(|(uri, f)| {
                f.syntax_gap
                    && (r["operation"] == "workspaceSymbol"
                        || !uri.contains("/src/test/")
                        || r["document"]["uri"]
                            .as_str()
                            .is_some_and(|s| s.contains("/src/test/")))
            })
        {
            result["status"] = json!("partial");
            result["complete"] = json!(false);
            result["reason"] = json!("Java syntax errors may hide additional matches");
        }
        if shadowed_test_call {
            result["status"] = json!("partial");
            result["complete"] = json!(false);
            result["reason"] = json!("Multiple visible types may own test calls");
        }
        if inferred {
            result["status"] = json!("partial");
            result["complete"] = json!(false);
            result["reason"] = json!("ambiguous or incomplete static resolution");
            for item in result["items"].as_array_mut().unwrap() {
                item["confidence"] = json!("inferred")
            }
        }
        if cancel() {
            return stop("cancelled");
        }
        result
    }
}
mod hosted;
pub use hosted::{JavaFacts, JavaProvider};
