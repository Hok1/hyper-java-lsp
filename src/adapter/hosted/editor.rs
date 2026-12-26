use super::{JavaProvider, status};
use crate::{Site, Unit, maven};
use hyper_lsp_core::{Cancellation, Handle, Position, Range, Status, byte_offset, editor::*};
use std::sync::Arc;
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
                ]
            } else {
                vec![]
            },
            max_page: 200,
        }
    }
    fn query(&self, h: &Handle, q: &Query, c: &Cancellation) -> Outcome<Batch> {
        let shared = self.shared.as_ref().ok_or(Status::Unsupported)?;
        let _rt = self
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
        let mut paths = h.list();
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
            let unit = shared.unit(uri, c).map_err(status)?;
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
                let owner = unit
                    .sites
                    .iter()
                    .find(|s| s.kind == "method" && s.call && span(s) == range)
                    .map(|s| s.owner.clone());
                let owner = match owner {
                    Some(owner) => owner,
                    None => {
                        // For an unfinished member access only, let Java's syntax and
                        // scoped receiver lookup resolve a temporary invocation.
                        if !left.trim_end().ends_with('.') {
                            return Ok(out);
                        }
                        let mut probe = snap.text.to_string();
                        probe.replace_range(left.len()..end, "__hyper_member_probe()");
                        let mut parser = tree_sitter::Parser::new();
                        parser
                            .set_language(&tree_sitter_java::LANGUAGE.into())
                            .map_err(|_| Status::Error)?;
                        let probe = crate::java::parse(&mut parser, &probe);
                        let Some(site) = probe.sites.iter().find(|s| {
                            s.call
                                && s.kind == "method"
                                && s.name == "__hyper_member_probe"
                                && span(s).start == range.start
                        }) else {
                            return Ok(out);
                        };
                        site.owner.clone()
                    }
                };
                let owner = owner.as_ref();
                for path in paths
                    .iter()
                    .filter(|p| p.ends_with(".java") && modules.visible(uri, p))
                {
                    if c.cancelled() {
                        return Err(Status::Cancelled);
                    }
                    if !h
                        .read(&q.session_id, path)
                        .map_err(status)?
                        .text
                        .contains(owner.rsplit('.').next().unwrap_or_default())
                    {
                        continue;
                    }
                    let target = shared.unit(path, c).map_err(status)?;
                    for (i, m) in target.sites.iter().enumerate().filter(|(_, m)| {
                        !m.call
                            && m.kind == "method"
                            && m.owner.as_ref() == owner
                            && m.name.starts_with(prefix)
                    }) {
                        if skip > 0 {
                            skip -= 1;
                            continue;
                        }
                        if out.items.len() == q.limit {
                            out.next_cursor = Some((start + q.limit).to_string());
                            return Ok(out);
                        }
                        let label = signature(m);
                        out.items.push(Entry::Completion {
                            id: format!("{path}#{owner}.{label}"),
                            qualified_name: format!("{owner}.{}", m.name),
                            kind: "method".into(),
                            type_name: target.type_at(i).cloned(),
                            sort_key: label.clone(),
                            label,
                            replace: Edit {
                                range,
                                expected: snap.text[left.len()..end].to_owned(),
                                insert: m.name.clone(),
                            },
                            imports: Vec::new(),
                        });
                    }
                }
                return Ok(out);
            }
            let calls = unit.sites.iter().filter(|s| s.kind == "method" && s.call);
            let selected = match q.action {
                Action::SignatureHelp(pos) => {
                    let offset = byte_offset(&snap.text, pos).map_err(status)?;
                    calls
                        .filter(|s| {
                            let Ok(end) = byte_offset(&snap.text, span(s).end) else {
                                return false;
                            };
                            snap.text.get(end..offset).is_some_and(|t| {
                                t.trim_start().starts_with('(') && !t.contains([';', ')'])
                            })
                        })
                        .max_by_key(|s| span(s).start)
                        .into_iter()
                        .collect::<Vec<_>>()
                }
                Action::Hover(pos) => calls
                    .filter(|s| span(s).start <= pos && pos < span(s).end)
                    .collect(),
                Action::Diagnostics(_) => calls.collect(),
                Action::CodeActions { range, .. } => calls.filter(|s| span(s) == range).collect(),
                _ => return Err(Status::Unsupported),
            };
            let mut matches = vec![Vec::new(); selected.len()];
            for path in paths
                .iter()
                .filter(|p| p.ends_with(".java") && modules.visible(uri, p))
            {
                if c.cancelled() {
                    return Err(Status::Cancelled);
                }
                let source = h.read(&q.session_id, path).map_err(status)?;
                if !selected.iter().any(|s| {
                    source
                        .text
                        .contains(s.owner.rsplit('.').next().unwrap_or_default())
                }) {
                    continue;
                }
                let target = shared.unit(path, c).map_err(status)?;
                for (call, list) in selected.iter().zip(&mut matches) {
                    if matches!(
                        q.action,
                        Action::Diagnostics(_) | Action::CodeActions { .. }
                    ) && (target.syntax_gap
                        || unit.syntax_gap
                        || target.base.contains_key(call.owner.as_ref())
                        || target.parents.contains_key(call.owner.as_ref()))
                    {
                        continue;
                    }
                    for method in methods(&target, call) {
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
            for (call, list) in selected.into_iter().zip(matches) {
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
                        let active_signature = signatures
                            .iter()
                            .position(|s| *s == signature(call))
                            .unwrap_or_default();
                        Entry::SignatureHelp {
                            signatures,
                            active_signature,
                            active_parameter: (call.args.len() == 1).then_some(0),
                        }
                    }
                    Action::Diagnostics(_) | Action::CodeActions { .. } => {
                        let [(method, location)] = list.as_slice() else {
                            continue;
                        };
                        let ([expected], [actual]) = (&*method.args, &*call.args) else {
                            continue;
                        };
                        if expected == actual || !final_scalar(expected) || !final_scalar(actual) {
                            continue;
                        }
                        let id =
                            format!("java.type:{}:{uri}:{}:{}", q.revision, call.line, call.col);
                        let fix = format!("java.valueOf:{id}");
                        let edit = (method.args[0] == "String")
                            .then(|| string_conversion(&snap.text, call))
                            .flatten();
                        if let Action::CodeActions { diagnostic_id, .. } = &q.action {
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
                                range: span(call),
                            },
                            severity: Severity::Error,
                            rule: "java.argument.type".into(),
                            message: format!(
                                "Expected {}, received {}",
                                method.args[0], call.args[0]
                            ),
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

// Offer an explicit conversion only for a single plain identifier, never
// rewrite an expression, a comment, or text from another document.
fn string_conversion(text: &str, call: &Site) -> Option<Edit> {
    let end = byte_offset(text, span(call).end).ok()?;
    let tail = text[end..].trim_start().strip_prefix('(')?.trim_start();
    let arg = tail.split_once(')')?.0.trim_end();
    if arg.is_empty()
        || !arg
            .chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '$')
    {
        return None;
    }
    let start = text.len() - tail.len();
    Some(Edit {
        range: Range {
            start: hyper_lsp_core::position(text, start).ok()?,
            end: hyper_lsp_core::position(text, start + arg.len()).ok()?,
        },
        expected: arg.into(),
        insert: format!("java.lang.String.valueOf({arg})"),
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
