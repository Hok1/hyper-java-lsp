#[cfg(all(windows, feature = "persistent"))]
mod candidates;
use super::{JavaProvider, Runtime};
use crate::java::applied;
use crate::{children, field};
use hyper_lsp_core::{
    Cancellation, Confidence, Document, Handle, Position, Range, Status, hosted::*,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Weak},
};
use tree_sitter::{Node, Parser};

#[derive(serde::Serialize, serde::Deserialize)]
pub(super) struct File {
    doc: Document,
    pkg: String,
    imports: BTreeMap<String, String>,
    #[serde(with = "rows")]
    rows: Vec<Declaration>,
    parents: Vec<(usize, String)>,
    bounds: BTreeMap<usize, Bindings>,
    vars: BTreeMap<usize, Vec<String>>,
    eligible: BTreeSet<usize>,
    pub(super) unreliable: bool,
    gap: bool,
}
fn intersects(r: Range, q: &HostedQuery) -> bool {
    q.scope()
        .visible
        .is_none_or(|v| r.start < v.end && v.start < r.end)
}
fn page<T>(
    q: &HostedQuery,
    items: Vec<T>,
    gap: bool,
    decode: impl Fn(T) -> Result<Declaration, Status>,
) -> HostedResult<Declaration> {
    let start = q
        .cursor()
        .unwrap_or("0")
        .parse::<usize>()
        .map_err(|_| Status::Stale)?;
    if start > items.len() {
        return Err(Status::Stale);
    }
    let end = start.saturating_add(q.scope().limit).min(items.len());
    Ok(Batch {
        next_cursor: (end < items.len()).then(|| end.to_string()),
        items: items
            .into_iter()
            .skip(start)
            .take(end - start)
            .map(decode)
            .collect::<Result<_, _>>()?,
        partial_reason: gap.then(|| "Incomplete Java declarations or unsupported syntax".into()),
    })
}
// Borrow the row spans from the v11 buffer. Only materialize strings and
// nested parameter vectors for this page. Visible queries filter before paging.
pub(super) fn decode_page(
    bytes: &[u8],
    q: &HostedQuery,
    c: &Cancellation,
) -> HostedResult<Declaration> {
    #[derive(serde::Deserialize)]
    struct Outline<'a> {
        #[serde(borrow)]
        rows: Vec<&'a serde_json::value::RawValue>,
        gap: bool,
    }
    let outline: Outline<'_> = serde_json::from_slice(bytes).map_err(|_| Status::Error)?;
    page(q, outline.rows, outline.gap, |raw| {
        if c.cancelled() {
            return Err(Status::Cancelled);
        }
        rows::decode(raw.get())
    })
}
impl File {
    pub(super) fn structure_page(self, q: &HostedQuery) -> HostedResult<Declaration> {
        page(
            q,
            self.rows
                .into_iter()
                .filter(|d| intersects(d.range, q))
                .collect(),
            self.gap,
            Ok,
        )
    }
}
struct Source<'a> {
    s: &'a str,
    lines: Vec<usize>,
}
impl<'a> Source<'a> {
    fn text(&self, n: Node) -> &'a str {
        &self.s[n.byte_range()]
    }
    fn span(&self, n: Node) -> Range {
        let pos = |p: tree_sitter::Point| {
            let start = self.lines[p.row];
            Position {
                line: p.row as u32,
                character: self.s[start..start + p.column].encode_utf16().count() as u32,
            }
        };
        Range {
            start: pos(n.start_position()),
            end: pos(n.end_position()),
        }
    }
}
pub(super) fn parse(doc: Document, s: &str, c: &Cancellation) -> Result<File, Status> {
    let mut parser = Parser::new();
    parser
        .set_language(&tree_sitter_java::LANGUAGE.into())
        .map_err(|_| Status::Error)?;
    let tree = super::admission::parse(&mut parser, s, c).map_err(super::status)?;
    from_tree(doc, s, c, &tree)
}
pub(super) fn from_tree(
    doc: Document,
    s: &str,
    c: &Cancellation,
    tree: &tree_sitter::Tree,
) -> Result<File, Status> {
    let root = tree.root_node();
    let src = Source {
        s,
        lines: std::iter::once(0)
            .chain(s.match_indices('\n').map(|(i, _)| i + 1))
            .collect(),
    };
    let mut f = File {
        doc,
        pkg: String::new(),
        imports: BTreeMap::new(),
        rows: vec![],
        parents: vec![],
        bounds: BTreeMap::new(),
        vars: BTreeMap::new(),
        eligible: BTreeSet::new(),
        unreliable: root.has_error(),
        gap: root.has_error(),
    };
    let mut stack: Vec<_> = children(root)
        .into_iter()
        .rev()
        .map(|n| (n, None::<usize>))
        .collect();
    let mut ids = BTreeSet::new();
    while let Some((n, parent)) = stack.pop() {
        if c.cancelled() {
            return Err(Status::Cancelled);
        }
        let kind = match n.kind() {
            "package_declaration" => {
                f.pkg = src
                    .text(n)
                    .trim_start_matches("package")
                    .trim_end_matches(';')
                    .trim()
                    .into();
                continue;
            }
            "import_declaration" => {
                let path = src
                    .text(n)
                    .trim_start_matches("import")
                    .trim_end_matches(';')
                    .trim();
                if let Some((_, name)) = path.rsplit_once('.')
                    && (name == "*" || f.imports.insert(name.into(), path.into()).is_some())
                {
                    f.unreliable = true;
                    f.gap = true
                }
                continue;
            }
            "class_declaration" => "class",
            "interface_declaration" => "interface",
            "enum_declaration" => "enum",
            "record_declaration" => "record",
            "method_declaration" => "method",
            "constructor_declaration" => "constructor",
            "line_comment" | "block_comment" | ";" => continue,
            _ => {
                f.gap = true;
                continue;
            }
        };
        let Some(id) = field(n, "name").filter(|id| !id.is_missing()) else {
            f.gap = true;
            continue;
        };
        let name = src.text(id).to_string();
        let mut known = true;
        let parameter_types = field(n, "parameters").map(|params| {
            children(params)
                .into_iter()
                .filter(|p| !p.kind().ends_with("comment"))
                .map(|p| {
                    let ty = field(p, "type")
                        .filter(|_| !p.has_error() && field(p, "dimensions").is_none())
                        .map(|t| src.text(t).split_whitespace().collect::<String>());
                    known &= ty.is_some();
                    ty
                })
                .collect::<Vec<_>>()
        });
        let signature = parameter_types
            .as_ref()
            .and_then(|ps| ps.iter().cloned().collect::<Option<Vec<_>>>())
            .map(|ps| format!("{name}({})", ps.join(",")));
        let parent_id = parent.map(|i| f.rows[i].symbol_id.clone());
        let owner = parent_id
            .clone()
            .unwrap_or_else(|| format!("{}#{}", f.doc.uri, f.pkg));
        let symbol_id = format!("{owner}/{kind}:{}", signature.as_ref().unwrap_or(&name));
        // Bound the owner copied into every descendant. Only the opaque ID
        // is compacted, never the declaration name, signature or selection.
        let symbol_id = if symbol_id.len() > 4096 {
            // Stable FNV-1a 128 over the entire qualified ID. The same
            // per-file duplicate guard below rejects collisions as gaps.
            let key = symbol_id
                .bytes()
                .fold(0x6c62272e07bb014262b821756295c58d_u128, |h, byte| {
                    (h ^ u128::from(byte)).wrapping_mul(0x1000000000000000000013b)
                });
            format!("@java:{key:032x}")
        } else {
            symbol_id
        };
        if !ids.insert(symbol_id.clone()) {
            f.gap = true;
            continue;
        }
        let idx = f.rows.len();
        let mods = children(n)
            .into_iter()
            .find(|m| m.kind() == "modifiers")
            .map(|m| src.text(m))
            .unwrap_or("");
        if let Some(params) = field(n, "type_parameters") {
            let vars = children(params)
                .into_iter()
                .filter_map(|p| p.named_child(0).map(|v| src.text(v).to_owned()))
                .collect();
            f.vars.insert(idx, vars);
            for param in children(params) {
                if let Some((var, bound)) = src.text(param).split_once("extends") {
                    f.bounds
                        .entry(idx)
                        .or_default()
                        .insert(var.trim().into(), bound.trim().into());
                }
            }
            if kind == "method" {
                known = false
            }
        }
        if !known {
            f.gap = true
        } else if (kind != "method"
            || mods.split_whitespace().any(|m| m == "public")
            || parent.is_some_and(|i| f.rows[i].kind == "interface"))
            && !mods
                .split_whitespace()
                .any(|m| matches!(m, "private" | "static"))
        {
            f.eligible.insert(idx);
        }
        f.rows.push(Declaration {
            symbol_id,
            parent_id,
            name,
            kind: kind.into(),
            range: src.span(n),
            selection: src.span(id),
            signature,
            parameter_types,
            return_type: field(n, "type")
                .filter(|t| !t.is_missing())
                .map(|t| src.text(t).into()),
        });
        if let Some(base) = field(n, "superclass").and_then(|v| v.named_child(0)) {
            f.parents.push((idx, src.text(base).into()));
        }
        for ext in children(n)
            .into_iter()
            .filter(|t| t.kind() == "extends_interfaces")
        {
            for ty in children(ext).into_iter().flat_map(children) {
                f.parents.push((idx, src.text(ty).into()))
            }
        }
        if let Some(list) = field(n, "interfaces") {
            for ty in children(list).into_iter().flat_map(children) {
                f.parents.push((idx, src.text(ty).into()))
            }
        }
        if !matches!(kind, "method" | "constructor")
            && let Some(body) = field(n, "body")
        {
            stack.extend(children(body).into_iter().rev().map(|m| (m, Some(idx))));
        }
    }
    Ok(f)
}

impl JavaProvider {
    fn file(
        &self,
        h: &Handle,
        id: &str,
        doc: Document,
        text: &str,
        c: &Cancellation,
    ) -> Result<File, Status> {
        if let Some(shared) = &self.shared {
            return shared.declarations(h, id, doc, c).map_err(super::status);
        }
        parse(doc, text, c)
    }
    fn binding(&self, h: &Handle, q: &HostedQuery) -> Result<Arc<Runtime>, Status> {
        if h.workspace != self.workspace || q.scope().workspace_id != self.workspace {
            return Err(Status::Stale);
        }
        self.handles
            .lock()
            .map_err(|_| Status::Error)?
            .iter()
            .filter_map(Weak::upgrade)
            .find(|a| {
                Arc::ptr_eq(
                    &(a.clone() as Arc<dyn hyper_lsp_core::HostServices>),
                    &h.host,
                )
            })
            .ok_or(Status::Stale)?
            .active()
            .map_err(|_| Status::Stale)
    }
}
impl HostedProvider for JavaProvider {
    fn structure(
        &self,
        h: &Handle,
        q: &HostedQuery,
        c: &Cancellation,
    ) -> HostedResult<Declaration> {
        let _rt = self.binding(h, q)?;
        let s = q.scope();
        if !s.document.uri.ends_with(".java") {
            return Err(Status::Unsupported);
        }
        if let Some(shared) = &self.shared {
            // read_with_facts checks the requested session on manifest handles.
            // Session::view alone is bound to the owner, not the caller.
            if !h.has_manifest() {
                h.read(&s.session_id, &s.document.uri)
                    .map_err(|_| Status::Error)?;
            }
            if s.visible.is_none() {
                return shared.structure_page(h, q, c);
            }
            return shared
                .declarations(h, &s.session_id, s.document.clone(), c)
                .map_err(super::status)?
                .structure_page(q);
        }
        let snap = h
            .read(&s.session_id, &s.document.uri)
            .map_err(|_| Status::Error)?;
        parse(s.document.clone(), &snap.text, c)?.structure_page(q)
    }
    fn relations(&self, h: &Handle, q: &HostedQuery, c: &Cancellation) -> HostedResult<Relation> {
        let rt = self.binding(h, q)?;
        let s = q.scope();
        if !s.document.uri.ends_with(".java") {
            return Err(Status::Unsupported);
        }
        #[cfg(all(windows, feature = "persistent"))]
        if let Some(batch) = self.indexed_links(h, q, c, &rt)? {
            return Ok(batch);
        }
        let (paths, manifest) =
            super::inventory(h, &s.session_id, s.revision, c).map_err(super::status)?;
        let mut paths: BTreeSet<_> = paths.into_iter().filter(|u| u.ends_with(".java")).collect();
        let epoch = {
            let edits = rt.edits.lock().map_err(|_| Status::Error)?;
            if let Some(extra) = edits.uris.get(&s.session_id) {
                paths.extend(extra.iter().filter(|u| u.ends_with(".java")).cloned())
            }
            edits.epoch
        };
        // Read the origin first. Only methods with a matching name can
        // participate in either direction, but keep all nominal type edges.
        paths.remove(&s.document.uri);
        let mut names = BTreeSet::new();
        let mut files = Vec::new();
        let mut snapshots = Vec::new();
        for uri in std::iter::once(s.document.uri.clone()).chain(paths) {
            if c.cancelled() {
                return Err(Status::Cancelled);
            }
            let snap = h.read(&s.session_id, &uri).map_err(|_| Status::Stale)?;
            if snap.revision != s.revision {
                return Err(Status::Stale);
            }
            let mut file = self.file(
                h,
                &s.session_id,
                Document {
                    uri,
                    version: snap.version,
                },
                &snap.text,
                c,
            )?;
            if files.is_empty() {
                names.extend(
                    file.rows
                        .iter()
                        .filter(|d| d.kind == "method" && intersects(d.selection, q))
                        .map(|d| d.name.clone()),
                );
            }
            file.retain_related(&names);
            files.push(file);
            if !manifest {
                snapshots.push(snap);
            }
        }
        let result = links(&files, q, c)?;
        for (file, snapshot) in files.iter().zip(snapshots) {
            if c.cancelled() {
                return Err(Status::Cancelled);
            }
            if !super::same(
                &snapshot,
                &h.read(&s.session_id, &file.doc.uri)
                    .map_err(|_| Status::Stale)?,
            ) {
                return Err(Status::Stale);
            }
        }
        if h.revision() != s.revision {
            return Err(Status::Stale);
        }
        if rt.edits.lock().map_err(|_| Status::Error)?.epoch != epoch {
            return Err(Status::Stale);
        }
        Ok(result)
    }
}

impl File {
    pub(super) fn explicit_parameter(&self, at: Position, ordinal: usize, expected: &str) -> bool {
        self.rows.iter().any(|r| {
            r.selection.start == at
                && r.parameter_types
                    .as_ref()
                    .and_then(|args| args.get(ordinal))
                    .and_then(|arg| arg.as_deref())
                    .and_then(|ty| ty.strip_prefix("java.lang."))
                    == Some(expected)
        })
    }

    // A conversion is an expression: inherited fields and member types can
    // both obscure its leading package name. Include enclosing owners too.
    pub(super) fn conversion_parents(&self, at: Position) -> Option<Vec<String>> {
        self.parents
            .iter()
            .filter(|(idx, _)| {
                let range = self.rows[*idx].range;
                range.start <= at && at < range.end
            })
            .map(|(_, ty)| {
                // Wildcard imports may change the identity of the parent.
                if self.unreliable {
                    return None;
                }
                let (base, _) = applied(ty)?;
                Some(self.qualify(base.trim()).trim_start_matches('.').into())
            })
            .collect()
    }

    pub(super) fn conversion_owners(&self, owner: &str) -> impl Iterator<Item = Position> {
        self.rows
            .iter()
            .filter(move |row| {
                row.parent_id.is_none()
                    && matches!(row.kind.as_str(), "class" | "interface")
                    && if self.pkg.is_empty() {
                        row.name == owner
                    } else {
                        owner
                            .strip_prefix(&self.pkg)
                            .and_then(|tail| tail.strip_prefix('.'))
                            == Some(&row.name)
                    }
            })
            .map(|row| row.range.end)
    }

    pub(super) fn shadows_scalar(&self, name: &str, at: Position) -> bool {
        self.vars.iter().any(|(i, vars)| {
            let range = self.rows[*i].range;
            // v7 stores a leading annotation instead of the parameter name.
            range.start <= at
                && at < range.end
                && vars.iter().any(|v| v == name || v.starts_with('@'))
        }) || self.rows.iter().any(|r| {
            r.name == name && matches!(r.kind.as_str(), "class" | "interface" | "enum" | "record")
        })
    }

    fn retain_related(&mut self, names: &BTreeSet<String>) {
        let mut indices = Vec::with_capacity(self.rows.len());
        let mut next = 0;
        self.rows.retain(|d| {
            let keep = match d.kind.as_str() {
                "constructor" => false,
                "method" => names.contains(&d.name),
                _ => true,
            };
            indices.push(keep.then_some(next));
            next += usize::from(keep);
            keep
        });
        self.rows.shrink_to_fit();
        for (i, _) in &mut self.parents {
            *i = indices[*i].expect("type retained");
        }
        self.eligible = self.eligible.iter().filter_map(|i| indices[*i]).collect();
        self.vars = std::mem::take(&mut self.vars)
            .into_iter()
            .filter_map(|(i, v)| Some((indices[i]?, v)))
            .collect();
        self.bounds = std::mem::take(&mut self.bounds)
            .into_iter()
            .filter_map(|(i, v)| Some((indices[i]?, v)))
            .collect();
    }

    pub(super) fn bind(mut self, doc: Document) -> Self {
        self.doc = doc;
        self
    }

    // A diagnostic needs stronger evidence than a completion. Inspect every
    // declaration before filtering out inaccessible or generic overloads.
    pub(super) fn bound_arguments(&self, receiver: &str, name: &str) -> Option<Box<[String]>> {
        let (base, args) = applied(receiver)?;
        if self.unreliable || args.is_empty() || args.iter().any(|ty| ty.contains('?')) {
            return None;
        }
        let (i, owner) = self.rows.iter().enumerate().find(|(_, row)| {
            row.parent_id.is_none()
                && matches!(row.kind.as_str(), "class" | "interface")
                && self.qualify(&row.name).trim_start_matches('.') == base
        })?;
        let vars = self.vars.get(&i)?;
        if vars.len() != args.len()
            || self.bounds.contains_key(&i)
            || vars.iter().any(|v| v.starts_with('@'))
        {
            return None;
        }
        let mut declarations = self.rows.iter().enumerate().filter(|(_, row)| {
            row.parent_id.as_ref() == Some(&owner.symbol_id)
                && row.kind == "method"
                && row.name == name
        });
        let (idx, method) = declarations.next()?;
        if declarations.next().is_some()
            || !self.eligible.contains(&idx)
            || self.vars.contains_key(&idx)
        {
            return None;
        }
        Some(
            method
                .parameter_types
                .as_ref()?
                .iter()
                .map(|ty| {
                    // Other parameter types are deliberately left to broader resolution.
                    vars.iter()
                        .position(|v| Some(v) == ty.as_ref())
                        .map_or_else(|| "?".to_owned(), |n| args[n].to_owned())
                })
                .collect(),
        )
    }

    pub(super) fn chained_return(&self, owner: &str, name: &str, text: &str) -> Option<String> {
        let mut unresolved = BTreeSet::new();
        let projected = self.specialized(owner, None, &mut unresolved)?;
        if unresolved.contains(name) {
            return None;
        }
        let mut matching = projected
            .sites
            .iter()
            .enumerate()
            .filter(|(_, m)| m.name == name && m.args.is_empty());
        let (i, method) = matching.next()?;
        if matching.next().is_some() {
            return None;
        }
        // Java permits array dimensions *after* the parameter list. The
        // cached return type is the leading type only. Require a proven
        // end of parameters before using it as the next receiver.
        let offset = hyper_lsp_core::byte_offset(
            text,
            Position {
                line: method.line,
                character: method.end,
            },
        )
        .ok()?;
        let tail = text
            .get(offset..)?
            .trim_start()
            .strip_prefix('(')?
            .trim_start()
            .strip_prefix(')')?
            .trim_start();
        if !tail.starts_with(['{', ';']) && !tail.starts_with("throws") {
            return None;
        }
        projected
            .type_at(i)
            .filter(|t| t.as_str() != "void")
            .cloned()
    }

    // Build a query-local method projection, never write instantiated types
    // back into the shared declaration or source facts.
    pub(super) fn specialized(
        &self,
        receiver: &str,
        parent: Option<&(&str, String)>,
        unresolved: &mut BTreeSet<String>,
    ) -> Option<crate::Unit> {
        let (base, args) = applied(receiver)?;
        if self.unreliable || args.iter().any(|a| a.contains('?') || a.is_empty()) {
            return None;
        }
        let (i, owner) = self.rows.iter().enumerate().find(|(_, row)| {
            row.parent_id.is_none()
                && matches!(row.kind.as_str(), "class" | "interface")
                && self.qualify(&row.name).trim_start_matches('.') == base
        })?;
        let vars = self.vars.get(&i).map_or(&[][..], Vec::as_slice);
        if vars.len() != args.len() || self.bounds.contains_key(&i) {
            return None;
        }
        let bindings: Bindings = vars
            .iter()
            .cloned()
            .zip(args.iter().map(|v| v.to_string()))
            .collect();
        let resolve = |ty: &str| {
            let ty = canonical(
                self,
                &ty.split_whitespace().collect::<String>(),
                &bindings,
                &Types::new(),
            )?;
            Some(
                ty.strip_prefix("java.lang.")
                    .filter(|n| !n.contains('.'))
                    .unwrap_or(&ty)
                    .to_owned(),
            )
        };
        let mut result = crate::Unit::default();
        // Unit records unbound variables as '?'. Use the original parent
        // expression for substitution, preserving its resolved nominal owner.
        if let Some((kind, parent)) = parent {
            let next = if parent.contains('?') {
                self.parents
                    .iter()
                    .find(|(idx, _)| *idx == i)
                    .and_then(|(_, raw)| {
                        let (_, inner) = applied(raw)?;
                        let args = inner
                            .iter()
                            .map(|ty| resolve(ty))
                            .collect::<Option<Vec<_>>>()?;
                        let name = parent.split('<').next()?;
                        let applied = format!("{name}<{}>", args.join(","));
                        (!args.is_empty() && applied.len() <= 4096).then_some(applied)
                    })
            } else {
                Some(parent.to_owned())
            };
            if let Some(next) = next {
                if *kind == "interface" {
                    result.parents.insert(receiver.into(), vec![next]);
                } else {
                    result.base.insert(receiver.into(), next);
                }
            }
        }
        for method in self.methods(owner) {
            let Some(params) = method.parameter_types.as_ref().and_then(|ps| {
                ps.iter()
                    .map(|p| resolve(p.as_deref()?))
                    .collect::<Option<Vec<_>>>()
            }) else {
                unresolved.insert(method.name.clone());
                continue;
            };
            if let Some(ty) = method.return_type.as_deref().and_then(resolve) {
                result.types.push((result.sites.len(), ty));
            }
            result.inheritable.push(result.sites.len());
            result.sites.push(crate::Site {
                kind: "method",
                name: method.name.clone(),
                owner: receiver.into(),
                call: false,
                args: params.into_boxed_slice(),
                line: method.selection.start.line,
                col: method.selection.start.character,
                end: method.selection.end.character,
            });
        }
        Some(result)
    }

    pub(super) fn qualify(&self, name: &str) -> String {
        if name.contains('.') {
            name.into()
        } else {
            self.imports
                .get(name)
                .cloned()
                .unwrap_or_else(|| format!("{}.{}", self.pkg, name))
        }
    }
    fn endpoint(&self, d: &Declaration) -> Endpoint {
        Endpoint {
            document: self.doc.clone(),
            selection: d.selection,
            symbol_id: d.symbol_id.clone(),
        }
    }
    fn methods<'a>(&'a self, owner: &'a Declaration) -> impl Iterator<Item = &'a Declaration> {
        self.rows
            .iter()
            .enumerate()
            .filter(move |(i, d)| {
                self.eligible.contains(i)
                    && d.kind == "method"
                    && d.parent_id.as_ref() == Some(&owner.symbol_id)
                    && d.signature.is_some()
            })
            .map(|(_, d)| d)
    }
}
type Bindings = BTreeMap<String, String>;
type Types<'a> = BTreeMap<String, Option<(&'a File, usize)>>;
fn canonical(file: &File, ty: &str, env: &Bindings, types: &Types) -> Option<String> {
    let mut out = String::new();
    for token in ty.split_inclusive(['<', '>', ',', '[', ']']) {
        let name = token.trim_end_matches(['<', '>', ',', '[', ']']);
        if !name.is_empty() {
            let resolved = if let Some(v) = env.get(name) {
                v.clone()
            } else if name.contains('.')
                || matches!(
                    name,
                    "void"
                        | "int"
                        | "boolean"
                        | "byte"
                        | "short"
                        | "long"
                        | "char"
                        | "float"
                        | "double"
                )
            {
                name.to_owned()
            } else {
                if file.rows.iter().any(|d| {
                    d.parent_id.is_some()
                        && d.name == name
                        && matches!(d.kind.as_str(), "class" | "interface" | "enum" | "record")
                }) {
                    return None;
                }
                let local = file.qualify(name);
                if file.imports.contains_key(name) || matches!(types.get(&local), Some(Some(_))) {
                    local
                } else if !types.contains_key(&local)
                    && matches!(
                        name,
                        "Long"
                            | "String"
                            | "Integer"
                            | "Boolean"
                            | "Object"
                            | "Double"
                            | "Float"
                            | "Short"
                            | "Byte"
                            | "Character"
                            | "Number"
                    )
                {
                    format!("java.lang.{name}")
                } else {
                    return None;
                }
            };
            out.push_str(&resolved);
        }
        out.push_str(&token[name.len()..]);
        if out.len() > 4096 {
            return None;
        }
    }
    Some(out)
}
// Traverse instantiated nominal edges. Never erase arguments to prove covariance.
fn subtype(actual: &str, expected: &str, types: &Types, c: &Cancellation) -> bool {
    if actual == expected {
        return true;
    }
    let mut todo = vec![actual.to_owned()];
    // Java forbids inheriting two instantiations of one generic supertype.
    // Visit each nominal owner once, including malformed expanding cycles.
    let mut seen = BTreeSet::from([actual.split('<').next().unwrap_or(actual).to_owned()]);
    while let Some(name) = todo.pop() {
        if c.cancelled() {
            return false;
        }
        if expected == "java.lang.Number"
            && matches!(
                name.as_str(),
                "java.lang.Long"
                    | "java.lang.Integer"
                    | "java.lang.Double"
                    | "java.lang.Float"
                    | "java.lang.Short"
                    | "java.lang.Byte"
            )
        {
            return true;
        }
        let Some((base, args)) = applied(&name) else {
            continue;
        };
        let Some(Some((f, i))) = types.get(base).copied() else {
            continue;
        };
        let vars = f.vars.get(&i).map_or(&[][..], Vec::as_slice);
        if f.unreliable || vars.len() != args.len() || f.bounds.contains_key(&i) {
            continue;
        }
        let env: Bindings = vars
            .iter()
            .cloned()
            .zip(args.into_iter().map(str::to_owned))
            .collect();
        for (_, parent) in f.parents.iter().filter(|(idx, _)| *idx == i) {
            let compact = parent.split_whitespace().collect::<String>();
            let Some(resolved) = canonical(f, &compact, &env, types) else {
                continue;
            };
            let Some((target, actual)) = applied(&resolved) else {
                continue;
            };
            let Some(Some((dest, j))) = types.get(target).copied() else {
                continue;
            };
            if dest.unreliable
                || dest.vars.get(&j).map_or(0, Vec::len) != actual.len()
                || dest.bounds.contains_key(&j)
            {
                continue;
            }
            if seen.insert(target.to_owned()) {
                if resolved == expected {
                    return true;
                }
                todo.push(resolved);
            }
        }
    }
    false
}
fn method_key(
    file: &File,
    d: &Declaration,
    env: &Bindings,
    types: &Types,
) -> Option<(Vec<String>, String)> {
    let args = d
        .parameter_types
        .as_ref()?
        .iter()
        .map(|p| canonical(file, p.as_ref()?, env, types))
        .collect::<Option<_>>()?;
    let ret = d
        .return_type
        .as_ref()?
        .split_whitespace()
        .collect::<String>();
    Some((args, canonical(file, &ret, env, types)?))
}
fn links(files: &[File], q: &HostedQuery, c: &Cancellation) -> HostedResult<Relation> {
    #[cfg(test)]
    let _binding = crate::route_probe::start("relation_binding");
    use RelationKind::*;
    let mut types = BTreeMap::new();
    for f in files {
        for (i, d) in f
            .rows
            .iter()
            .enumerate()
            .filter(|(_, d)| d.parent_id.is_none())
        {
            let key = format!("{}.{}", f.pkg, d.name);
            types
                .entry(key)
                .and_modify(|v| *v = None)
                .or_insert(Some((f, i)));
        }
    }
    // Member types require lexical/inherited lookup before a simple name is safe.
    let nested: BTreeSet<_> = files
        .iter()
        .flat_map(|f| &f.rows)
        .filter(|d| {
            d.parent_id.is_some()
                && matches!(d.kind.as_str(), "class" | "interface" | "record" | "enum")
        })
        .map(|d| d.name.as_str())
        .collect();
    let mut items = Vec::new();
    let offset = q
        .cursor()
        .unwrap_or("0")
        .parse::<usize>()
        .map_err(|_| Status::Stale)?;
    let mut matched = 0usize;
    let mut emit = |src: &File, a: &Declaration, dst: &File, b: &Declaration, kind| {
        if src.doc.uri == q.scope().document.uri && intersects(a.selection, q) {
            matched += 1;
            if matched <= offset || items.len() == q.scope().limit {
                return;
            }
            items.push(Relation {
                source: src.endpoint(a),
                target: dst.endpoint(b),
                kind,
                confidence: Confidence::Exact,
            })
        }
    };
    for (f, idx) in types.values().flatten().copied() {
        let class = &f.rows[idx];
        if f.unreliable
            || !f.eligible.contains(&idx)
            || !matches!(class.kind.as_str(), "class" | "interface")
        {
            continue;
        }
        let initial: Bindings = f
            .vars
            .get(&idx)
            .into_iter()
            .flatten()
            .map(|v| (v.clone(), format!("@{v}")))
            .collect();
        let mut stack = vec![(f, idx, initial.clone())];
        let mut seen = BTreeSet::from([&class.symbol_id]);
        while let Some((owner, k, bindings)) = stack.pop() {
            for (_, name) in owner.parents.iter().filter(|(i, _)| *i == k) {
                if c.cancelled() {
                    return Err(Status::Cancelled);
                }
                let compact = name.split_whitespace().collect::<String>();
                let Some((base, args)) = applied(&compact) else {
                    continue;
                };
                if nested.contains(base) {
                    continue;
                }
                let Some(Some((api, j))) = types.get(&owner.qualify(base)).copied() else {
                    continue;
                };
                let interface = &api.rows[j];
                if api.unreliable
                    || !api.eligible.contains(&j)
                    || seen.contains(&interface.symbol_id)
                {
                    continue;
                }
                let vars = api.vars.get(&j).map_or(&[][..], Vec::as_slice);
                let Some(actual) = args
                    .into_iter()
                    .map(|a| canonical(owner, a, &bindings, &types))
                    .collect::<Option<Vec<_>>>()
                else {
                    continue;
                };
                if actual.len() != vars.len() {
                    continue;
                }
                let env: Bindings = vars.iter().cloned().zip(actual).collect();
                if let Some(bounds) = api.bounds.get(&j)
                    && !bounds.iter().all(|(var, bound)| {
                        env.get(var).is_some_and(|actual| {
                            bound.split('&').all(|b| {
                                canonical(api, b.trim(), &env, &types)
                                    .is_some_and(|expected| subtype(actual, &expected, &types, c))
                            })
                        })
                    })
                {
                    continue;
                }
                seen.insert(&interface.symbol_id);
                stack.push((api, j, env.clone()));
                if f.doc.uri != q.scope().document.uri && api.doc.uri != q.scope().document.uri {
                    continue;
                }
                if class.kind == "class" && interface.kind == "interface" {
                    emit(f, class, api, interface, Implements);
                    emit(api, interface, f, class, ImplementedBy);
                }
                for m in f.methods(class) {
                    for n in api.methods(interface) {
                        if c.cancelled() {
                            return Err(Status::Cancelled);
                        }
                        if m.name != n.name {
                            continue;
                        }
                        let Some(key) = method_key(f, m, &initial, &types) else {
                            continue;
                        };
                        let Some(required) = method_key(api, n, &env, &types) else {
                            continue;
                        };
                        if key.0 != required.0 || !subtype(&key.1, &required.1, &types, c) {
                            continue;
                        }
                        emit(f, m, api, n, Override);
                        emit(api, n, f, m, OverriddenBy);
                    }
                }
            }
        }
    }
    if offset > matched {
        return Err(Status::Stale);
    }
    let end = offset + items.len();
    Ok(Batch {
        items,
        next_cursor: (end < matched).then(|| end.to_string()),
        partial_reason: Some(
            "Explicit overrides only; inherited bodies, external and unresolved mappings omitted"
                .into(),
        ),
    })
}

// Versioned, Java-private representation. No change to H1 Declaration.
mod rows {
    use super::*;
    use serde::{Deserialize, Serialize};
    #[derive(Serialize, Deserialize)]
    #[serde(remote = "Declaration")]
    struct Row {
        symbol_id: String,
        parent_id: Option<String>,
        name: String,
        kind: String,
        range: Range,
        selection: Range,
        signature: Option<String>,
        parameter_types: Option<Vec<Option<String>>>,
        return_type: Option<String>,
    }
    #[derive(Serialize)]
    struct Ref<'a>(#[serde(with = "Row")] &'a Declaration);
    #[derive(Deserialize)]
    struct Owned(#[serde(with = "Row")] Declaration);
    pub(super) fn decode(raw: &str) -> Result<Declaration, Status> {
        serde_json::from_str::<Owned>(raw)
            .map(|o| o.0)
            .map_err(|_| Status::Error)
    }
    pub fn serialize<S: serde::Serializer>(v: &[Declaration], s: S) -> Result<S::Ok, S::Error> {
        s.collect_seq(v.iter().map(Ref))
    }
    pub fn deserialize<'de, D: serde::Deserializer<'de>>(
        d: D,
    ) -> Result<Vec<Declaration>, D::Error> {
        Ok(Vec::<Owned>::deserialize(d)?
            .into_iter()
            .map(|r| r.0)
            .collect())
    }
}
