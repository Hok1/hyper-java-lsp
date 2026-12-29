mod style;
use super::{JavaProvider, status};
use crate::{Site, Unit, maven};
use hyper_lsp_core::{Cancellation, Handle, Position, Range, Status, byte_offset, editor::*};
use std::sync::Arc;
// A cached Unit does not cover transient trees used to prove an editor action.
fn inspect<T>(
    h: &Handle,
    text: &str,
    c: &Cancellation,
    f: impl FnOnce(&tree_sitter::Tree) -> T,
) -> Outcome<T> {
    let charge = super::admission::estimate(text, 0, c).map_err(status)?;
    let _work = h.reserve(charge).map_err(status)?;
    let mut parser = tree_sitter::Parser::new();
    parser
        .set_language(&tree_sitter_java::LANGUAGE.into())
        .map_err(|_| Status::Error)?;
    let tree = super::admission::parse(&mut parser, text, c).map_err(status)?;
    let result = f(&tree);
    if c.cancelled() {
        return Err(Status::Cancelled);
    }
    Ok(result)
}
fn receiver_name(owner: &str) -> &str {
    owner
        .split('<')
        .next()
        .unwrap_or(owner)
        .rsplit('.')
        .next()
        .unwrap_or_default()
}
fn span(s: &Site) -> Range {
    let at = |character| Position {
        line: s.line,
        character,
    };
    Range {
        start: at(s.col),
        end: at(s.end),
    }
}
fn signature(s: &Site) -> String {
    format!("{}({})", s.name, s.args.join(","))
}
#[derive(Default)]
struct Ancestors {
    root_count: usize,
    competing_interfaces: bool,
    unresolved: std::collections::BTreeSet<String>,
    next: Option<(&'static str, String)>,
    hidden: std::collections::HashSet<String>,
}
fn same_package(caller: &Unit, owner: &str) -> bool {
    let base = owner.split('<').next().unwrap();
    caller.top_level.iter().any(|(idx, _)| {
        caller.sites[*idx].owner.rsplit_once('.').map(|x| x.0) == base.rsplit_once('.').map(|x| x.0)
    })
}
impl Ancestors {
    // Preserve the existing class chain when a superclass is declared.
    // Competing interfaces need most-specific resolution, never pick the first.
    fn parent_edge(&mut self, target: &Unit, owner: &str) -> Option<(&'static str, String)> {
        if let Some(base) = target.base.get(owner) {
            self.competing_interfaces |= target.parents.contains_key(owner);
            return Some(("class", base.clone()));
        }
        if self.competing_interfaces {
            return None;
        }
        let [only] = target.parents.get(owner)?.as_slice() else {
            return None;
        };
        Some(("interface", only.clone()))
    }

    fn observe(&mut self, owner: &str, target: &Unit, caller: &Unit) {
        for &(idx, public) in &target.top_level {
            let site = &target.sites[idx];
            if matches!(site.kind, "class" | "interface") && site.owner.as_ref() == owner {
                self.root_count += 1;
                if !target.syntax_gap && (public || same_package(caller, owner)) {
                    self.next = self.parent_edge(target, owner);
                }
            }
        }
    }
}
type VisitMember<'a> = dyn FnMut(&Site, Location, Option<String>) -> bool + 'a;

impl EditorProvider for JavaProvider {
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            provider: "java".into(),
            language: "java".into(),
            major: 1,
            config: self
                .shared
                .as_ref()
                .map_or_else(|| "legacy".into(), |s| s.spec().config.clone()),
            index_version: self.shared.as_ref().map_or(0, |s| s.spec().version.into()),
            operations: if self.shared.is_some() {
                vec![
                    Kind::SignatureHelp,
                    Kind::Diagnostics,
                    Kind::Hover,
                    Kind::Completion,
                    Kind::CodeActions,
                    Kind::Format,
                ]
            } else {
                vec![]
            },
            max_page: 200,
        }
    }
    fn query(&self, h: &Handle, q: &Query, c: &Cancellation) -> Outcome<Batch> {
        let shared = self.shared.as_ref().ok_or(Status::Unsupported)?;
        let _runtime = self
            .handles
            .lock()
            .map_err(|_| Status::Error)?
            .iter()
            .filter_map(std::sync::Weak::upgrade)
            .find(|a| {
                Arc::ptr_eq(
                    &(a.clone() as Arc<dyn hyper_lsp_core::HostServices>),
                    &h.host,
                )
            })
            .ok_or(Status::Stale)?
            .active()
            .map_err(status)?;
        if q.workspace_id != self.workspace || q.revision != h.revision() {
            return Err(Status::Stale);
        }
        if let Action::Format {
            selection, style, ..
        } = &q.action
        {
            let d = q.document.as_ref().ok_or(Status::Unsupported)?;
            if !d.uri.ends_with(".java") || style != "default" {
                return Err(Status::Unsupported);
            }
            let snap = h.read(&q.session_id, &d.uri).map_err(status)?;
            if snap.version != d.version {
                return Err(Status::Stale);
            }
            let pad = style::indentation(h, q, &d.uri, c)?;
            return indent(&snap.text, *selection, c, &pad, h);
        }
        let (mut paths, _) = super::inventory(h, &q.session_id, q.revision, c).map_err(status)?;
        paths.sort();
        paths.dedup();
        let mut modules = maven::Modules::default();
        for path in paths.iter().filter(|p| p.ends_with("/pom.xml")) {
            if c.cancelled() {
                return Err(Status::Cancelled);
            }
            modules.add(path, &h.read(&q.session_id, path).map_err(status)?.text);
        }
        modules.resolve();
        let mut out = Batch {
            partial_reason: Some(
                "Only explicit Java source signatures and provable argument mismatches are covered"
                    .into(),
            ),
            ..Default::default()
        };
        let mut skip = q
            .cursor
            .as_deref()
            .unwrap_or("0")
            .parse::<usize>()
            .map_err(|_| Status::Stale)?;
        let start = skip;
        let docs = match &q.action {
            Action::Diagnostics(Scope::Project) => paths
                .iter()
                .filter(|p| p.ends_with(".java"))
                .map(|p| (p.as_str(), None))
                .collect(),
            Action::Diagnostics(Scope::Affected(d)) => d
                .iter()
                .map(|d| (d.uri.as_str(), Some(d.version)))
                .collect(),
            _ => {
                let d = q.document.as_ref().ok_or(Status::Unsupported)?;
                vec![(d.uri.as_str(), Some(d.version))]
            }
        };
        for (uri, version) in docs {
            if c.cancelled() {
                return Err(Status::Cancelled);
            }
            let snap = h.read(&q.session_id, uri).map_err(status)?;
            if version.is_some_and(|v| v != snap.version) {
                return Err(Status::Stale);
            }
            let unit = shared.unit(h, &q.session_id, uri, c).map_err(status)?;
            let members = |owner: &str,
                           path: &str,
                           version: i64,
                           chain: &mut Ancestors,
                           via_chain: bool|
             -> Outcome<Unit> {
                if let Some(base) = owner
                    .split_once('<')
                    .map(|(base, _)| base)
                    .or(via_chain.then_some(owner))
                {
                    let target = shared.unit(h, &q.session_id, path, c).map_err(status)?;
                    let Some(&(index, public)) = target
                        .top_level
                        .iter()
                        .find(|(i, _)| target.sites[*i].owner.as_ref() == base)
                    else {
                        return Ok(Unit::default());
                    };
                    if !public && !same_package(&unit, base) {
                        return Ok(Unit::default());
                    }
                    let mut declaration = target.sites[index].clone();
                    declaration.owner = owner.into();
                    let edge = chain.parent_edge(&target, base);
                    drop(target);
                    let doc = hyper_lsp_core::Document {
                        uri: path.into(),
                        version,
                    };
                    let file = shared
                        .declarations(h, &q.session_id, doc, c)
                        .map_err(status)?;
                    let Some(mut specialized) =
                        file.specialized(owner, edge.as_ref(), &mut chain.unresolved)
                    else {
                        return Ok(Unit::default());
                    };
                    specialized
                        .top_level
                        .push((specialized.sites.len(), public));
                    specialized.sites.push(declaration);
                    Ok(specialized)
                } else {
                    shared.unit(h, &q.session_id, path, c).map_err(status)
                }
            };
            // Follow only unambiguous parent edges. Decode one parent at a time,
            // and stream matches into the caller's existing page or overload list.
            let inherited = |mut chain: Ancestors,
                             root: &str,
                             prefix: &str,
                             emit: &mut VisitMember<'_>|
             -> Outcome<()> {
                // The syntax extractor associates anonymous bodies with their
                // lexical owner. Never infer a parent for unproven self calls.
                if chain.root_count != 1
                    || unit
                        .top_level
                        .iter()
                        .any(|(i, _)| unit.sites[*i].owner.as_ref() == root)
                {
                    return Ok(());
                }
                let mut seen =
                    std::collections::HashSet::from([root.split('<').next().unwrap().to_owned()]);
                while let Some((kind, owner)) = chain.next.take() {
                    let base = owner.split('<').next().unwrap();
                    if !seen.insert(base.to_owned()) {
                        break;
                    }
                    let mut found = None;
                    for path in paths
                        .iter()
                        .filter(|p| p.ends_with(".java") && modules.visible(uri, p))
                    {
                        if c.cancelled() {
                            return Err(Status::Cancelled);
                        }
                        let source = h.read(&q.session_id, path).map_err(status)?;
                        if !source.text.contains(receiver_name(base)) {
                            continue;
                        }
                        let target = shared.unit(h, &q.session_id, path, c).map_err(status)?;
                        for &(i, public) in &target.top_level {
                            let ty = &target.sites[i];
                            if ty.owner.as_ref() != base {
                                continue;
                            }
                            if found.is_some()
                                || target.syntax_gap
                                || ty.kind != kind
                                || (!public && !same_package(&unit, base))
                            {
                                return Ok(());
                            }
                            found = Some(hyper_lsp_core::Document {
                                uri: path.clone(),
                                version: source.version,
                            });
                            chain.next = chain.parent_edge(&target, base);
                        }
                    }
                    let Some(doc) = found else { break };
                    let file = shared
                        .declarations(h, &q.session_id, doc.clone(), c)
                        .map_err(status)?;
                    let mut incomplete = std::collections::BTreeSet::new();
                    let Some(projected) =
                        file.specialized(&owner, chain.next.as_ref(), &mut incomplete)
                    else {
                        break;
                    };
                    chain.next = chain.parent_edge(&projected, &owner);
                    drop(file);
                    for (i, method) in projected.sites.iter().enumerate() {
                        if c.cancelled() {
                            return Err(Status::Cancelled);
                        }
                        if method.name.starts_with(prefix)
                            && !chain.unresolved.contains(&method.name)
                            && chain.hidden.insert(signature(method))
                            && !emit(
                                method,
                                Location {
                                    document: doc.clone(),
                                    range: span(method),
                                },
                                projected.type_at(i).cloned(),
                            )
                        {
                            return Ok(());
                        }
                    }
                    chain.unresolved.extend(incomplete);
                }
                Ok(())
            };
            // Chain sites retain the initial receiver. A method of that
            // receiver is not evidence about the return value of a call.
            let mut via_chain = false;
            let mut receiver = |source: &Unit, index: usize| -> Outcome<Option<Arc<str>>> {
                let mut owner = source.sites[index].owner.clone();
                let Some(steps) = source.chains.get(&index) else {
                    return Ok(Some(owner));
                };
                via_chain = true;
                let mut steps = steps.iter().rev();
                while let Some(mut step) = steps.next() {
                    // Arity alone cannot select a parameterized overload.
                    if step.arity != 0 {
                        return Ok(None);
                    }
                    let base = owner.split('<').next().unwrap();
                    let mut found = None;
                    for path in paths
                        .iter()
                        .filter(|p| p.ends_with(".java") && modules.visible(uri, p))
                    {
                        if c.cancelled() {
                            return Err(Status::Cancelled);
                        }
                        let snap = h.read(&q.session_id, path).map_err(status)?;
                        if !snap.text.contains(receiver_name(base)) {
                            continue;
                        }
                        let target = shared.unit(h, &q.session_id, path, c).map_err(status)?;
                        for &(i, public) in &target.top_level {
                            if target.sites[i].owner.as_ref() != base {
                                continue;
                            }
                            if found.is_some()
                                || target.syntax_gap
                                || (!public && !same_package(&unit, base))
                            {
                                return Ok(None);
                            }
                            found = Some((
                                hyper_lsp_core::Document {
                                    uri: path.clone(),
                                    version: snap.version,
                                },
                                snap.text.clone(),
                            ));
                        }
                    }
                    let Some((doc, text)) = found else {
                        return Ok(None);
                    };
                    let file = shared
                        .declarations(h, &q.session_id, doc, c)
                        .map_err(status)?;
                    // An immutable manifest proves this owner unique for the
                    // current revision. Only consecutive steps returning that
                    // exact instantiated type can use the same declaration.
                    loop {
                        let Some(ty) = file.chained_return(&owner, &step.name, &text) else {
                            return Ok(None);
                        };
                        if ty != owner.as_ref() || !h.has_manifest() {
                            owner = ty.into();
                            break;
                        }
                        let Some(next) = steps.next() else { break };
                        if c.cancelled() {
                            return Err(Status::Cancelled);
                        }
                        if h.revision() != q.revision {
                            return Err(Status::Stale);
                        }
                        if next.arity != 0 {
                            return Ok(None);
                        }
                        step = next;
                    }
                }
                Ok(Some(owner))
            };
            if let Action::Completion { position, .. } = q.action {
                let offset = byte_offset(&snap.text, position).map_err(status)?;
                let ident = |ch: char| ch.is_alphanumeric() || ch == '_' || ch == '$';
                let left = snap.text[..offset].trim_end_matches(ident);
                let prefix = &snap.text[left.len()..offset];
                let end = snap.text.len() - snap.text[offset..].trim_start_matches(ident).len();
                let range = Range {
                    start: hyper_lsp_core::position(&snap.text, left.len()).map_err(status)?,
                    end: hyper_lsp_core::position(&snap.text, end).map_err(status)?,
                };
                if !prefix.is_empty()
                    && unit.uses.values().flatten().any(|v| {
                        v.line == range.start.line
                            && v.col == range.start.character
                            && v.end == range.end.character
                    })
                {
                    let imports = inspect(h, &snap.text, c, |tree| {
                        ImportContext::read(tree, &snap.text, left.len()..end)
                    })??;
                    for path in paths
                        .iter()
                        .filter(|p| p.ends_with(".java") && modules.visible(uri, p))
                    {
                        if c.cancelled() {
                            return Err(Status::Cancelled);
                        }
                        let source = h.read(&q.session_id, path).map_err(status)?;
                        if !source.text.contains(prefix) {
                            continue;
                        }
                        let target = shared.unit(h, &q.session_id, path, c).map_err(status)?;
                        for &(index, public) in &target.top_level {
                            let ty = target.sites.get(index).ok_or(Status::Error)?;
                            if !ty.name.starts_with(prefix) {
                                continue;
                            }
                            let Some(item) =
                                imports.suggest(ty, public, range, &snap.text[left.len()..end])?
                            else {
                                continue;
                            };
                            if skip > 0 {
                                skip -= 1;
                                continue;
                            }
                            if out.items.len() == q.limit {
                                out.next_cursor = Some((start + q.limit).to_string());
                                return Ok(out);
                            }
                            out.items.push(item);
                        }
                    }
                    return Ok(out);
                }
                let owner = unit
                    .sites
                    .iter()
                    .position(|s| s.kind == "method" && s.call && span(s) == range);
                let owner = match owner {
                    Some(index) => receiver(&unit, index)?,
                    None => {
                        // For an unfinished member access only, let Java's syntax and
                        // scoped receiver lookup resolve a temporary invocation.
                        if !left.trim_end().ends_with('.') {
                            return Ok(out);
                        }
                        let mut probe = snap.text.to_string();
                        probe.replace_range(left.len()..end, "__hyper_member_probe()");
                        let probe =
                            inspect(h, &probe, c, |tree| crate::java::from_tree(tree, &probe))?;
                        let Some(index) = probe.sites.iter().position(|s| {
                            s.call
                                && s.kind == "method"
                                && s.name == "__hyper_member_probe"
                                && span(s).start == range.start
                        }) else {
                            return Ok(out);
                        };
                        receiver(&probe, index)?
                    }
                };
                let Some(owner) = owner else { return Ok(out) };
                let owner = owner.as_ref();
                let mut chain = Ancestors::default();
                let mut emit = |m: &Site, location: Location, type_name: Option<String>| {
                    if skip > 0 {
                        skip -= 1;
                        return true;
                    }
                    if out.items.len() == q.limit {
                        out.next_cursor = Some((start + q.limit).to_string());
                        return false;
                    }
                    let path = &location.document.uri;
                    let label = signature(m);
                    out.items.push(Entry::Completion {
                        id: format!("{path}#{owner}.{label}"),
                        qualified_name: format!("{owner}.{}", m.name),
                        kind: "method".into(),
                        type_name,
                        sort_key: label.clone(),
                        label,
                        replace: Edit {
                            range,
                            expected: snap.text[left.len()..end].to_owned(),
                            insert: m.name.clone(),
                        },
                        imports: Vec::new(),
                    });
                    true
                };
                for path in paths
                    .iter()
                    .filter(|p| p.ends_with(".java") && modules.visible(uri, p))
                {
                    if c.cancelled() {
                        return Err(Status::Cancelled);
                    }
                    let source = h.read(&q.session_id, path).map_err(status)?;
                    if !source.text.contains(receiver_name(owner)) {
                        continue;
                    }
                    let target = members(owner, path, source.version, &mut chain, via_chain)?;
                    chain.observe(owner, &target, &unit);
                    for (i, m) in target.sites.iter().enumerate().filter(|(_, m)| {
                        !m.call
                            && m.kind == "method"
                            && m.owner.as_ref() == owner
                            && m.name.starts_with(prefix)
                    }) {
                        chain.hidden.insert(signature(m));
                        if !emit(
                            m,
                            Location {
                                document: hyper_lsp_core::Document {
                                    uri: path.clone(),
                                    version: source.version,
                                },
                                range: span(m),
                            },
                            target.type_at(i).cloned(),
                        ) {
                            return Ok(out);
                        }
                    }
                }
                inherited(chain, owner, prefix, &mut emit)?;
                return Ok(out);
            }
            let diagnostics = matches!(
                q.action,
                Action::Diagnostics(_) | Action::CodeActions { .. }
            );
            // The owner stored for a chain is its initial receiver. That type
            // cannot establish what a later invocation accepts.
            let calls = unit.sites.iter().enumerate().filter_map(|(i, site)| {
                (site.kind == "method"
                    && site.call
                    && !(diagnostics && unit.chains.contains_key(&i)))
                .then_some(site)
            });
            let mut active = None;
            let mut selected = match q.action {
                Action::SignatureHelp(pos) => {
                    let offset = byte_offset(&snap.text, pos).map_err(status)?;
                    unit.arguments
                        .iter()
                        .filter(|(_, start, end, _)| *start <= offset && offset < *end)
                        .max_by_key(|(_, start, _, _)| *start)
                        .and_then(|&(i, _, _, ordinal)| {
                            active = Some(ordinal);
                            unit.sites.get(i)
                        })
                        .into_iter()
                        .collect::<Vec<_>>()
                }
                Action::Hover(pos) => calls
                    .filter(|s| span(s).start <= pos && pos < span(s).end)
                    .collect(),
                Action::Diagnostics(_) => calls.collect(),
                Action::CodeActions {
                    range,
                    ref diagnostic_id,
                } => calls
                    .filter(|s| {
                        span(s) == range
                            || (s.args.len() > 1
                                && diagnostic_id.starts_with(&format!(
                                    "java.type:{}:{uri}:{}:{}:",
                                    q.revision, s.line, s.col
                                )))
                    })
                    .collect(),
                _ => return Err(Status::Unsupported),
            };
            // Project diagnostics still visit each source. A file without
            // selected calls has no receiver or argument types to resolve.
            if selected.is_empty() {
                continue;
            }
            let mut projected;
            if !diagnostics
                && let [call] = selected.as_mut_slice()
                && let Some(&index) = unit
                    .chains
                    .keys()
                    .find(|&&i| unit.sites.get(i).is_some_and(|s| std::ptr::eq(s, *call)))
            {
                let Some(owner) = receiver(&unit, index)? else {
                    return Ok(out);
                };
                projected = (*call).clone();
                projected.owner = owner;
                *call = &projected;
            }
            // A single self call can resolve to its direct superclass. Do not
            // use this evidence to diagnose a missing overload.
            let parent = match selected.as_slice() {
                [call]
                    if matches!(q.action, Action::Hover(_) | Action::SignatureHelp(_))
                        && !unit.syntax_gap
                        && unit.self_calls.iter().any(|&i| {
                            unit.sites.get(i).is_some_and(|s| std::ptr::eq(s, *call))
                        })
                        && methods(&unit, call).next().is_none() =>
                {
                    unit.base.get(call.owner.as_ref())
                }
                _ => None,
            };
            let mut generic_owners: std::collections::HashMap<&str, usize> = selected
                .iter()
                .filter(|_| diagnostics)
                .filter_map(|call| call.owner.split_once('<').map(|(base, _)| (base, 0)))
                .collect();
            let mut owners = 0;
            let mut ancestors = Ancestors::default();
            let mut matches = vec![Vec::new(); selected.len()];
            let mut package_types = std::collections::HashSet::<String>::new();
            for path in paths
                .iter()
                .filter(|p| p.ends_with(".java") && modules.visible(uri, p))
            {
                if c.cancelled() {
                    return Err(Status::Cancelled);
                }
                let source = h.read(&q.session_id, path).map_err(status)?;
                let candidate = diagnostics && may_declare_scalar(&source.text);
                let relevant = selected.iter().any(|s| {
                    source.text.contains(receiver_name(
                        parent.map_or(s.owner.as_ref(), String::as_str),
                    ))
                });
                if !candidate && !relevant {
                    continue;
                }
                let target = if let [call] = selected.as_slice()
                    && matches!(q.action, Action::Hover(_) | Action::SignatureHelp(_))
                {
                    members(
                        parent.map_or(call.owner.as_ref(), String::as_str),
                        path,
                        source.version,
                        &mut ancestors,
                        via_chain,
                    )?
                } else {
                    shared.unit(h, &q.session_id, path, c).map_err(status)?
                };
                if candidate {
                    for &(idx, _) in &target.top_level {
                        let site = &target.sites[idx];
                        if final_scalar(&site.name) {
                            package_types.insert(site.owner.to_string());
                        }
                    }
                    if !relevant {
                        continue;
                    }
                }
                let mut declarations = None;
                if !generic_owners.is_empty() {
                    for &(idx, _) in &target.top_level {
                        if let Some(n) = generic_owners.get_mut(target.sites[idx].owner.as_ref()) {
                            *n += 1;
                        }
                    }
                }
                for (call, list) in selected.iter().zip(&mut matches) {
                    if diagnostics && let Some((base, _)) = call.owner.split_once('<') {
                        if target.syntax_gap
                            || unit.syntax_gap
                            || target.base.contains_key(base)
                            || target.parents.contains_key(base)
                            || !target.top_level.iter().any(|&(i, public)| {
                                target.sites[i].owner.as_ref() == base
                                    && (public || same_package(&unit, base))
                            })
                        {
                            continue;
                        }
                        let doc = hyper_lsp_core::Document {
                            uri: path.clone(),
                            version: source.version,
                        };
                        if declarations.is_none() {
                            declarations = Some(
                                shared
                                    .declarations(h, &q.session_id, doc.clone(), c)
                                    .map_err(status)?,
                            );
                        }
                        let Some(args) = declarations
                            .as_ref()
                            .and_then(|file| file.bound_arguments(&call.owner, &call.name))
                        else {
                            continue;
                        };
                        if let Some(method) = target.sites.iter().find(|m| {
                            !m.call
                                && m.kind == "method"
                                && m.owner.as_ref() == base
                                && m.name == call.name
                        }) {
                            let mut projected = method.clone();
                            projected.args = args;
                            list.push((
                                projected,
                                Location {
                                    document: doc,
                                    range: span(method),
                                },
                            ));
                        }
                        continue;
                    }
                    if diagnostics
                        && (target.syntax_gap
                            || unit.syntax_gap
                            || target.base.contains_key(call.owner.as_ref())
                            || target.parents.contains_key(call.owner.as_ref()))
                    {
                        continue;
                    }
                    let owner = parent.map_or(call.owner.as_ref(), String::as_str);
                    if parent.is_none()
                        && matches!(q.action, Action::Hover(_) | Action::SignatureHelp(_))
                    {
                        ancestors.observe(owner, &target, &unit);
                    }
                    if parent.is_some() {
                        let Some(&(_, public)) = target.top_level.iter().find(|(i, _)| {
                            target.sites[*i].owner.as_ref() == owner
                                && target.sites[*i].kind == "class"
                        }) else {
                            continue;
                        };
                        owners += 1;
                        if target.syntax_gap
                            || (!public
                                && owner
                                    .split_once('<')
                                    .map_or(owner, |p| p.0)
                                    .rsplit_once('.')
                                    .map(|x| x.0)
                                    != call.owner.rsplit_once('.').map(|x| x.0))
                        {
                            continue;
                        }
                    }
                    for (_, method) in target.sites.iter().enumerate().filter(|(i, m)| {
                        !m.call
                            && m.kind == "method"
                            && m.owner.as_ref() == owner
                            && m.name == call.name
                            && (parent.is_none() || target.inheritable.binary_search(i).is_ok())
                    }) {
                        list.push((
                            method.clone(),
                            Location {
                                document: hyper_lsp_core::Document {
                                    uri: path.clone(),
                                    version: source.version,
                                },
                                range: span(method),
                            },
                        ));
                    }
                }
            }
            if parent.is_some() && owners != 1 {
                return Ok(out);
            }
            if parent.is_none()
                && let [call] = selected.as_slice()
                && matches!(q.action, Action::Hover(_) | Action::SignatureHelp(_))
            {
                let list = &mut matches[0];
                ancestors
                    .hidden
                    .extend(list.iter().map(|(m, _)| signature(m)));
                inherited(
                    ancestors,
                    &call.owner,
                    &call.name,
                    &mut |method, location, _| {
                        if method.name == call.name {
                            list.push((method.clone(), location));
                        }
                        true
                    },
                )?;
            }
            let explicit = std::cell::OnceCell::new();
            let shadows = std::cell::OnceCell::new();
            let mut checked_parents = std::collections::HashMap::new();
            for (call, list, ordinal) in
                selected.into_iter().zip(&matches).flat_map(|(call, list)| {
                    let n = if diagnostics { call.args.len() } else { 1 };
                    (0..n).map(move |i| (call, list, i))
                })
            {
                if list.is_empty() {
                    continue;
                }
                let entry = match &q.action {
                    Action::Hover(_) => {
                        let mut exact = list.iter().filter(|(m, _)| {
                            m.args == call.args && !m.args.iter().any(|a| a == "?")
                        });
                        let Some((method, source)) = exact.next() else {
                            continue;
                        };
                        if exact.next().is_some() {
                            continue;
                        }
                        Entry::Hover {
                            declaration: span(call),
                            signature: signature(method),
                            summary: method.owner.to_string(),
                            source: source.clone(),
                        }
                    }
                    Action::SignatureHelp(_) => {
                        let signatures = list.iter().map(|(m, _)| signature(m)).collect::<Vec<_>>();
                        // Rank display candidates only. Unknown nested expressions
                        // must not promote an overload with the wrong arity.
                        let active_signature = list
                            .iter()
                            .enumerate()
                            .min_by_key(|(_, (method, _))| {
                                let mismatches = method
                                    .args
                                    .iter()
                                    .zip(call.args.iter())
                                    .filter(|(expected, actual)| {
                                        actual.as_str() != "?" && expected != actual
                                    })
                                    .count();
                                (method.args.len().abs_diff(call.args.len()), mismatches)
                            })
                            .map(|(i, _)| i)
                            .ok_or(Status::Error)?;
                        Entry::SignatureHelp {
                            signatures,
                            active_signature,
                            active_parameter: active
                                .filter(|&i| i < list[active_signature].0.args.len()),
                        }
                    }
                    Action::Diagnostics(_) | Action::CodeActions { .. } => {
                        let [(method, location)] = list.as_slice() else {
                            continue;
                        };
                        if let Some((base, _)) = call.owner.split_once('<')
                            && generic_owners.get(base) != Some(&1)
                        {
                            continue;
                        }
                        if method.args.len() != call.args.len() {
                            continue;
                        }
                        let (expected, actual) = (&method.args[ordinal], &call.args[ordinal]);
                        if expected == actual || !final_scalar(expected) || !final_scalar(actual) {
                            continue;
                        }
                        // Generic arguments are named in the caller. Check both
                        // scopes before recommending a java.lang conversion.
                        let caller = shared
                            .declarations(
                                h,
                                &q.session_id,
                                hyper_lsp_core::Document {
                                    uri: uri.into(),
                                    version: snap.version,
                                },
                                c,
                            )
                            .map_err(status)?;
                        // Applied variables are spelled in the caller. Ordinary
                        // parameter names are resolved in the declaring package.
                        let declaration = shared
                            .declarations(h, &q.session_id, location.document.clone(), c)
                            .map_err(status)?;
                        let expected_scope = if call.owner.contains('<') {
                            &caller
                        } else {
                            &declaration
                        };
                        if caller.shadows_scalar(actual, span(call).start)
                            || (call.owner.contains('<')
                                && caller.shadows_scalar(expected, span(call).start))
                            || declaration.shadows_scalar(expected, location.range.start)
                        {
                            continue;
                        }
                        if !package_types.is_empty() {
                            let shadow_actual = package_types
                                .contains(caller.qualify(actual).trim_start_matches('.'));
                            let shadow_expected = package_types
                                .contains(expected_scope.qualify(expected).trim_start_matches('.'));
                            if shadow_expected
                                && !call.owner.contains('<')
                                && !declaration.explicit_parameter(
                                    location.range.start,
                                    ordinal,
                                    expected,
                                )
                            {
                                continue;
                            }
                            if shadow_actual || (shadow_expected && call.owner.contains('<')) {
                                if c.cancelled() {
                                    return Err(Status::Cancelled);
                                }
                                let Some(typed) = explicit
                                    .get_or_init(|| {
                                        (snap.text.contains("java.lang.")
                                            || snap.text.contains('"'))
                                        .then(|| {
                                            inspect(h, &snap.text, c, |tree| {
                                                crate::java::explicit_types(tree, &snap.text)
                                            })
                                        })
                                        .transpose()
                                    })
                                    .as_ref()
                                    .map_err(|e| *e)?
                                    .as_ref()
                                    .and_then(|u| {
                                        u.sites.iter().find(|s| s.call && span(s) == span(call))
                                    })
                                else {
                                    continue;
                                };
                                if shadow_actual
                                    && typed
                                        .args
                                        .get(ordinal)
                                        .and_then(|arg| arg.strip_prefix("java.lang."))
                                        != Some(actual.as_str())
                                {
                                    continue;
                                }
                                if shadow_expected
                                    && call.owner.contains('<')
                                    && !declaration
                                        .bound_arguments(&typed.owner, &call.name)
                                        .is_some_and(|args| {
                                            args.get(ordinal)
                                                .and_then(|arg| arg.strip_prefix("java.lang."))
                                                == Some(expected.as_str())
                                        })
                                {
                                    continue;
                                }
                            }
                        }
                        let Some((arg, arg_span, offset)) =
                            argument(&snap.text, &unit, call, ordinal)
                        else {
                            continue;
                        };
                        let range = if call.args.len() == 1 {
                            span(call)
                        } else {
                            arg_span
                        };
                        let id = format!(
                            "java.type:{}:{uri}:{}:{}:{ordinal}",
                            q.revision, call.line, call.col
                        );
                        let fix = format!("java.valueOf:{id}");
                        let mut edit = (expected == "String")
                            .then(|| string_conversion(arg, arg_span))
                            .flatten();
                        if edit.is_some() {
                            let scopes = shadows
                                .get_or_init(|| java_bindings(h, &snap.text, caller.unreliable, c))
                                .as_ref()
                                .map_err(|e| *e)?;
                            if !scopes.as_ref().is_some_and(|scopes| {
                                let i = scopes.partition_point(|scope| scope.start <= offset);
                                i == 0 || scopes[i - 1].end <= offset
                            }) {
                                edit = None;
                            }
                        }
                        if edit.is_some()
                            && !conversion_safe(
                                caller.conversion_parents(span(call).start),
                                &mut checked_parents,
                                |owner| {
                                    let mut found = None;
                                    for path in paths
                                        .iter()
                                        .filter(|p| p.ends_with(".java") && modules.visible(uri, p))
                                    {
                                        if c.cancelled() {
                                            return Err(Status::Cancelled);
                                        }
                                        let source = h.read(&q.session_id, path).map_err(status)?;
                                        if !source.text.contains(receiver_name(owner)) {
                                            continue;
                                        }
                                        let file = shared
                                            .declarations(
                                                h,
                                                &q.session_id,
                                                hyper_lsp_core::Document {
                                                    uri: path.clone(),
                                                    version: source.version,
                                                },
                                                c,
                                            )
                                            .map_err(status)?;
                                        for end in file.conversion_owners(owner) {
                                            if found.is_some() {
                                                return Ok(None);
                                            }
                                            // The closing brace is in scope for every member,
                                            // but outside local variables and method parameters.
                                            let Some(at) = end
                                                .character
                                                .checked_sub(1)
                                                .map(|character| Position { character, ..end })
                                            else {
                                                return Ok(None);
                                            };
                                            let offset =
                                                byte_offset(&source.text, at).map_err(status)?;
                                            if !java_bindings(h, &source.text, file.unreliable, c)?
                                                .is_some_and(|ranges| {
                                                    !ranges.iter().any(|r| r.contains(&offset))
                                                })
                                            {
                                                return Ok(None);
                                            }
                                            let Some(next) = file.conversion_parents(at) else {
                                                return Ok(None);
                                            };
                                            found = Some(next);
                                        }
                                    }
                                    Ok(found)
                                },
                            )?
                        {
                            edit = None;
                        }
                        if let Action::CodeActions {
                            diagnostic_id,
                            range: requested,
                        } = &q.action
                        {
                            if *requested != range {
                                continue;
                            }
                            if *diagnostic_id != id {
                                return Err(Status::Stale);
                            }
                            if let Some(edit) = edit {
                                out.items.push(Entry::CodeAction{id:fix,title:"Convert argument with String.valueOf (null becomes \"null\")".into(),edits:vec![edit]});
                            }
                            return Ok(out);
                        }
                        Entry::Diagnostic {
                            id,
                            location: Location {
                                document: hyper_lsp_core::Document {
                                    uri: uri.into(),
                                    version: snap.version,
                                },
                                range,
                            },
                            severity: Severity::Error,
                            rule: "java.argument.type".into(),
                            message: format!("Expected {}, received {}", expected, actual),
                            related: vec![location.clone()],
                            fix_ids: edit.map(|_| fix).into_iter().collect(),
                        }
                    }
                    _ => return Err(Status::Unsupported),
                };
                if skip > 0 {
                    skip -= 1;
                    continue;
                }
                if out.items.len() == q.limit {
                    out.next_cursor = Some((start + q.limit).to_string());
                    return Ok(out);
                }
                out.items.push(entry);
            }
        }
        Ok(out)
    }
}
fn methods<'a>(unit: &'a Unit, call: &'a Site) -> impl Iterator<Item = &'a Site> {
    unit.sites.iter().filter(move |m| {
        !m.call && m.kind == "method" && m.owner == call.owner && m.name == call.name
    })
}

fn argument<'a>(
    text: &'a str,
    unit: &Unit,
    call: &Site,
    ordinal: usize,
) -> Option<(&'a str, Range, usize)> {
    let site = unit.sites.iter().position(|s| std::ptr::eq(s, call))?;
    let index = unit
        .arguments
        .binary_search_by_key(&(site, ordinal), |(i, _, _, n)| (*i, *n))
        .ok()?;
    let (_, lo, hi, _) = unit.arguments[index];
    let raw = text.get(lo..hi.checked_sub(1)?)?;
    let arg = raw.trim();
    let offset = lo + raw.len() - raw.trim_start().len();
    Some((
        arg,
        Range {
            start: hyper_lsp_core::position(text, offset).ok()?,
            end: hyper_lsp_core::position(text, offset + arg.len()).ok()?,
        },
        offset,
    ))
}
// Per caller document only. Unknown or ambiguous parents cannot prove
// that a package-qualified expression is safe to insert.
fn conversion_safe(
    roots: Option<Vec<String>>,
    checked: &mut std::collections::HashMap<String, Option<Vec<String>>>,
    mut lookup: impl FnMut(&str) -> Result<Option<Vec<String>>, Status>,
) -> Result<bool, Status> {
    let Some(mut pending) = roots else {
        return Ok(false);
    };
    let mut seen = std::collections::HashSet::new();
    while let Some(name) = pending.pop() {
        if !seen.insert(name.clone()) {
            continue;
        }
        let next = match checked.entry(name) {
            std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::hash_map::Entry::Vacant(e) => {
                let next = lookup(e.key())?;
                e.insert(next)
            }
        };
        let Some(next) = next else { return Ok(false) };
        pending.extend(next.iter().cloned());
    }
    Ok(true)
}

// A variable named java changes the meaning of java.lang.String in an
// expression. Only inspect syntax for a possible binding, once per source
// with an actionable diagnostic. Ordinary java.* imports need no extra tree.
fn java_bindings(
    h: &Handle,
    text: &str,
    check_imports: bool,
    c: &Cancellation,
) -> Outcome<Option<Vec<std::ops::Range<usize>>>> {
    let mut names = text
        .match_indices("java")
        .filter(|(i, _)| !text[*i + 4..].starts_with('.'))
        .peekable();
    if !check_imports && names.peek().is_none() {
        return Ok(Some(Vec::new()));
    }
    inspect(h, text, c, |tree| {
        binding_ranges(tree, text, check_imports, c, names.map(|(at, _)| at))
    })
}
fn binding_ranges(
    tree: &tree_sitter::Tree,
    text: &str,
    check_imports: bool,
    c: &Cancellation,
    names: impl Iterator<Item = usize>,
) -> Option<Vec<std::ops::Range<usize>>> {
    if tree.root_node().has_error() {
        return None;
    }
    // A static wildcard can introduce a field, and an arbitrary external
    // package can introduce a type named java. Ordinary platform package
    // imports do not contribute a field or a lowercase java type.
    if check_imports {
        for node in crate::children(tree.root_node())
            .into_iter()
            .filter(|n| n.kind() == "import_declaration")
        {
            let path = text[node.byte_range()].strip_prefix("import")?.trim();
            if path.contains('*') && !path.starts_with("java.") {
                return None;
            }
        }
    }
    let mut scopes = Vec::new();
    for at in names {
        if c.cancelled() {
            return None;
        }
        let id = tree
            .root_node()
            .named_descendant_for_byte_range(at, at + 4)?;
        if !matches!(id.kind(), "identifier" | "type_identifier") || id.byte_range() != (at..at + 4)
        {
            continue;
        }
        let decl = id.parent()?;
        if decl.kind() == "type_parameter" {
            // type_parameter -> type_parameters -> declaring method or type
            scopes.push(decl.parent()?.parent()?.byte_range());
            continue;
        }
        if matches!(
            decl.kind(),
            "class_declaration"
                | "interface_declaration"
                | "enum_declaration"
                | "record_declaration"
                | "annotation_type_declaration"
        ) && crate::field(decl, "name") == Some(id)
        {
            let enclosing = decl.parent()?;
            let mut range = enclosing.byte_range();
            if enclosing.kind() == "block" {
                range.start = at;
            }
            scopes.push(range);
            continue;
        }
        let lambda = match decl.kind() {
            "inferred_parameters" => decl.parent(),
            "lambda_expression" if crate::field(decl, "parameters") == Some(id) => Some(decl),
            _ => None,
        };
        if let Some(lambda) = lambda {
            scopes.push(crate::field(lambda, "body")?.byte_range());
            continue;
        }
        // An explicit import named java may also displace the package.
        if decl.kind() == "scoped_identifier"
            && decl
                .parent()
                .is_some_and(|node| node.kind() == "import_declaration")
            && crate::field(decl, "name") == Some(id)
        {
            scopes.push(tree.root_node().byte_range());
            break;
        }
        // Pattern flow can extend after an early return. Conservatively
        // withhold fixes through the enclosing block from the binding.
        let pattern = matches!(
            decl.kind(),
            "instanceof_expression" | "type_pattern" | "record_pattern_component"
        );
        if !pattern
            && (crate::field(decl, "name") != Some(id)
                || !matches!(
                    decl.kind(),
                    "formal_parameter"
                        | "catch_formal_parameter"
                        | "variable_declarator"
                        | "enhanced_for_statement"
                        | "resource"
                        | "enum_constant"
                ))
        {
            continue;
        }
        if decl.kind() == "enhanced_for_statement" {
            scopes.push(crate::field(decl, "body")?.byte_range());
            continue;
        }
        let mut scope = decl.parent()?;
        let local = scope.kind() == "local_variable_declaration";
        while !matches!(
            scope.kind(),
            "block"
                | "constructor_body"
                | "method_declaration"
                | "constructor_declaration"
                | "class_body"
                | "enum_body"
                | "interface_body"
                | "record_declaration"
                | "lambda_expression"
                | "catch_clause"
                | "for_statement"
                | "try_with_resources_statement"
                | "program"
        ) {
            scope = scope.parent()?;
        }
        let mut range = scope.byte_range();
        if local || pattern || decl.kind() == "resource" {
            range.start = at;
        }
        if decl.kind() == "resource" {
            range.end = crate::field(scope, "body")?.end_byte();
        }
        scopes.push(range);
    }
    scopes.sort_unstable_by_key(|scope| scope.start);
    // Prefix maxima make a single binary search sufficient even for nested scopes.
    let mut end = 0;
    for scope in &mut scopes {
        end = end.max(scope.end);
        scope.end = end;
    }
    Some(scopes)
}

// Offer an explicit conversion only for a single plain identifier, never
// rewrite an expression, a comment, or text from another document.
fn string_conversion(arg: &str, range: Range) -> Option<Edit> {
    if arg.is_empty()
        || !arg
            .chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '$')
    {
        return None;
    }
    Some(Edit {
        range,
        expected: arg.into(),
        insert: format!("java.lang.String.valueOf({arg})"),
    })
}

// A lexical prefilter only. Comments between the keyword and name
// require checking the parsed unit, as do ordinary declaration candidates.
fn may_declare_scalar(text: &str) -> bool {
    ["class", "interface", "enum", "record"]
        .iter()
        .any(|keyword| {
            text.match_indices(keyword).any(|(offset, _)| {
                let tail = text[offset + keyword.len()..].trim_start();
                tail.starts_with('/')
                    || final_scalar(
                        tail.split(|c: char| !c.is_alphanumeric() && c != '_' && c != '$')
                            .next()
                            .unwrap_or_default(),
                    )
            })
        })
}

// Distinct final reference types cannot be converted by Java method invocation.
// Do not extrapolate to interfaces, primitive widening, raw or unresolved types.
fn final_scalar(name: &str) -> bool {
    matches!(
        name,
        "String"
            | "Long"
            | "Short"
            | "Integer"
            | "Byte"
            | "Float"
            | "Double"
            | "Character"
            | "Boolean"
    )
}

struct ImportContext<'a> {
    package: String,
    existing: Vec<String>,
    reserved: std::collections::BTreeSet<String>,
    used_names: std::collections::BTreeSet<&'a str>,
    insertion: Position,
    newline: &'static str,
    leading: bool,
}
impl<'a> ImportContext<'a> {
    fn read(
        tree: &tree_sitter::Tree,
        text: &'a str,
        replaced: std::ops::Range<usize>,
    ) -> Outcome<Self> {
        let mut package = String::new();
        let mut existing = Vec::new();
        let mut insert = 0;
        for node in crate::children(tree.root_node()) {
            let raw = &text[node.byte_range()];
            match node.kind() {
                "package_declaration" => {
                    package = raw
                        .trim_start_matches("package")
                        .trim_end_matches(';')
                        .trim()
                        .to_owned();
                    insert = node.end_byte();
                }
                "import_declaration" => {
                    existing.push(
                        raw.trim_start_matches("import")
                            .trim_end_matches(';')
                            .trim()
                            .to_owned(),
                    );
                    insert = node.end_byte();
                }
                "line_comment" | "block_comment" => {}
                _ => break,
            }
        }
        let mut reserved = std::collections::BTreeSet::new();
        let mut used_names = std::collections::BTreeSet::new();
        let mut cursor = tree.walk();
        loop {
            let n = cursor.node();
            // A new single-type import changes resolution throughout this unit.
            // Java also permits simple type names in annotations and expressions
            // (String.valueOf). Keep ambiguous identifiers conservative.
            if matches!(n.kind(), "type_identifier" | "identifier")
                && n.byte_range() != replaced
                && !n.parent().is_some_and(|p| {
                    matches!(p.kind(), "scoped_type_identifier" | "scoped_identifier")
                        && p.start_byte() != n.start_byte()
                })
            {
                used_names.insert(&text[n.byte_range()]);
            }
            let id = match n.kind() {
                "class_declaration"
                | "interface_declaration"
                | "enum_declaration"
                | "record_declaration"
                | "annotation_type_declaration" => crate::field(n, "name"),
                "type_parameter" => crate::children(n)
                    .into_iter()
                    .find(|n| n.kind() == "type_identifier"),
                _ => None,
            };
            if let Some(id) = id {
                reserved.insert(text[id.byte_range()].to_owned());
            }
            if cursor.goto_first_child() {
                continue;
            }
            while !cursor.goto_next_sibling() {
                if !cursor.goto_parent() {
                    break;
                }
            }
            if cursor.node() == tree.root_node() {
                break;
            }
        }
        let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
        let tail = &text[insert..];
        let rest = tail.trim_start_matches([' ', '\t']);
        if insert > 0
            && (rest.starts_with("//") || rest.starts_with('\n') || rest.starts_with("\r\n"))
        {
            insert += tail.find('\n').map_or(tail.len(), |i| i + 1);
        }
        Ok(Self {
            package,
            existing,
            reserved,
            used_names,
            insertion: hyper_lsp_core::position(text, insert).map_err(status)?,
            newline,
            leading: insert > 0 && !text[..insert].ends_with('\n'),
        })
    }
    fn suggest(
        &self,
        ty: &Site,
        public: bool,
        range: Range,
        expected: &str,
    ) -> Outcome<Option<Entry>> {
        let full = ty.owner.as_ref();
        let package = full.rsplit_once('.').map_or("", |(p, _)| p);
        let local = package == self.package;
        let mut imports = vec![];
        let mut insert = ty.name.clone();
        if !local && (package.is_empty() || !public) {
            return Ok(None);
        }
        let would_import =
            !local && package != "java.lang" && !self.existing.iter().any(|s| s == full);
        let conflict = (would_import && self.used_names.contains(ty.name.as_str()))
            || self.reserved.contains(&ty.name)
            || self
                .existing
                .iter()
                .any(|s| s != full && s.rsplit('.').next() == Some(ty.name.as_str()));
        if conflict || (!local && range.start <= self.insertion) {
            if package.is_empty() {
                return Ok(None);
            }
            insert = full.into();
        } else if would_import {
            let prefix = if self.leading { self.newline } else { "" };
            imports.push(Edit {
                range: Range {
                    start: self.insertion,
                    end: self.insertion,
                },
                expected: String::new(),
                insert: format!("{prefix}import {full};{}", self.newline),
            });
        }
        Ok(Some(Entry::Completion {
            id: format!("type:{full}"),
            label: ty.name.clone(),
            qualified_name: full.into(),
            kind: ty.kind.into(),
            type_name: Some(full.into()),
            sort_key: full.into(),
            replace: Edit {
                range,
                expected: expected.into(),
                insert,
            },
            imports,
        }))
    }
}

// Only touch indentation before direct block children. Continuations,
// multiline token interiors and unbraced control flow retain their layout.
fn indent(
    text: &str,
    selection: Option<Range>,
    c: &Cancellation,
    pad: &str,
    h: &Handle,
) -> Outcome<Batch> {
    let mut allowances = Vec::new();
    let charge = super::admission::estimate(text, 0, c).map_err(status)?;
    // Other queries can use the attachment concurrently. Its lease is not ours.
    let _tree_work = h.reserve(charge).map_err(status)?;
    let mut parser = tree_sitter::Parser::new();
    parser
        .set_language(&tree_sitter_java::LANGUAGE.into())
        .map_err(|_| Status::Error)?;
    let tree = super::admission::parse(&mut parser, text, c).map_err(status)?;
    if tree.root_node().has_error() {
        return Err(Status::Unsupported);
    }
    let mut stack = vec![(tree.root_node(), 0usize)];
    let mut edits = Vec::new();
    while let Some((node, depth)) = stack.pop() {
        if c.cancelled() {
            return Err(Status::Cancelled);
        }
        let body = matches!(
            node.kind(),
            "class_body" | "interface_body" | "block" | "constructor_body" | "enum_body"
        );
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            let inner = depth + usize::from(body && !matches!(child.kind(), "{" | "}"));
            if child.child_count() > 0 {
                stack.push((child, inner));
            }
            // The enum declaration list begins at the semicolon and already
            // inherits the enum body's depth. Visit its children at that
            // depth, without also editing the wrapper's first token.
            if (!body && node.kind() != "enum_body_declarations")
                || matches!(child.kind(), "{" | "enum_body_declarations")
            {
                continue;
            }
            let at = child.start_position();
            let prefix = &text[child.start_byte() - at.column..child.start_byte()];
            if !prefix.bytes().all(|b| matches!(b, b' ' | b'\t')) {
                continue;
            }
            let line = at.row as u32;
            let range = Range {
                start: Position { line, character: 0 },
                end: Position {
                    line,
                    character: at.column as u32,
                },
            };
            if selection
                .is_some_and(|s| range.start < s.start || range.start >= s.end || range.end > s.end)
            {
                continue;
            }
            let len = pad.len().checked_mul(inner).ok_or(Status::BudgetExceeded)?;
            if prefix.len() != len || !prefix.bytes().all(|b| b == pad.as_bytes()[0]) {
                let bytes = len
                    .saturating_add(prefix.len())
                    .saturating_add(std::mem::size_of::<Edit>());
                allowances.push(h.reserve(bytes).map_err(status)?);
                let insert = pad.repeat(inner);
                edits.push(Edit {
                    range,
                    expected: prefix.into(),
                    insert,
                });
            }
        }
    }
    edits.sort_unstable_by_key(|e| e.range.start);
    let mut batch = Batch {
        partial_reason: Some("Java block indentation only".into()),
        ..Default::default()
    };
    if !edits.is_empty() {
        batch.items.push(Entry::Format {
            id: "java.indent".into(),
            edits,
        });
    }
    Ok(batch)
}
