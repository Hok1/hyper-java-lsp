//! Conservative selection for direct methods. The Java and
//! mapper analyzers have independent write generations in a shared database.
use super::{
    BTreeMap, Cancellation, Error, Handle, JavaProvider, Lease, Operation, Request, Result,
    method_filter,
};
use hyper_lsp_core::shared::{Analysis, CandidateQuery, CandidateScope};
pub(super) struct Prepared {
    pub(super) symbols: Option<super::symbols::Prepared>,
    pub(super) java: CandidateScope,
    mapper: Option<MapperFilter>,
}
struct MapperFilter {
    proof: CandidateScope,
    keep: BTreeMap<String, Lease>,
}
pub(super) fn mapper_uri(uri: &str) -> bool {
    uri.ends_with(".xml") && !uri.ends_with("/pom.xml")
}

impl JavaProvider {
    /// Call once after indexing an authorized, epoch-bound inventory and
    /// before sharing this provider. False retains full traversal. Rebind on
    /// source or permission changes. Never prepare lazily in a query.
    pub fn prepare_navigation(&mut self, id: &str, c: &Cancellation) -> Result<bool> {
        self.covered = None;
        let Some(shared) = &self.shared else {
            return Ok(false);
        };
        let Some(java) = self.host.prepare_candidates(id, shared.spec(), c)? else {
            return Ok(false);
        };
        let analysis = shared.mapper_spec();
        let mut mapper = None;
        if let Some(proof) = self.host.prepare_candidates(id, analysis, c)? {
            let mut keep = BTreeMap::new();
            let proven = self.host.visit_candidates(
                &proof,
                CandidateQuery {
                    session: id,
                    revision: self.host.revision(),
                    analysis,
                    proven_keys: Some(&["*".to_owned()]),
                },
                c,
                &mut |uri| {
                    if mapper_uri(uri) {
                        let bytes = uri
                            .len()
                            .saturating_add(std::mem::size_of::<(String, Lease)>() * 4);
                        keep.insert(uri.to_owned(), self.host.reserve(bytes)?);
                    }
                    Ok(())
                },
            )?;
            if proven {
                mapper = Some(MapperFilter { proof, keep });
            }
        }
        self.covered = Some(Prepared {
            java,
            mapper,
            symbols: None,
        });
        Ok(true)
    }
    /// Optional second step after prepare_navigation, outside the query path.
    /// Requires authorized_digest for all inputs, including context.
    pub fn prepare_symbols(&mut self, id: &str, c: &Cancellation) -> Result<bool> {
        let (Some(state), Some(shared)) = (&mut self.covered, &self.shared) else {
            return Ok(false);
        };
        state.symbols = None;
        state.symbols = super::symbols::Prepared::prepare(self.host.as_ref(), shared, id, c)?;
        Ok(state.symbols.is_some())
    }
    // With no language proof Core validates the binding, revision, analyzer
    // generation and external writer fence, then emits nothing.
    pub(super) fn check_navigation(&self, h: &Handle, r: &Request, c: &Cancellation) -> Result<()> {
        let (Some(scope), Some(shared)) = (&self.covered, &self.shared) else {
            return Err(Error::Stale);
        };
        let check = |proof: &CandidateScope, analysis: &Analysis| {
            h.visit_candidates(
                proof,
                CandidateQuery {
                    session: &r.session_id,
                    revision: r.revision,
                    analysis,
                    proven_keys: None,
                },
                c,
                &mut |_| Err(Error::Invalid),
            )?;
            Ok::<(), Error>(())
        };
        check(&scope.java, shared.spec())?;
        if let Some(filter) = &scope.mapper {
            check(&filter.proof, shared.mapper_spec())?;
        }
        Ok(())
    }
    pub(super) fn query_keys(
        &self,
        h: &Handle,
        r: &Request,
        c: &Cancellation,
    ) -> Result<Option<Vec<String>>> {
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
        let unit = shared.selected_unit(h, r, &doc.uri, c, None)?;
        let Some(m) = method_filter(r, &unit) else {
            return Ok(None);
        };
        let mut keys = vec!["*".to_owned()];
        if r.operation == Operation::References {
            let pos = r.position.as_ref().ok_or(Error::Invalid)?;
            let (i, site) = super::super::site_at(&unit, pos.line, pos.character as usize)
                .ok_or(Error::Invalid)?;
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
            h.visit_candidates(
                &index.java,
                CandidateQuery {
                    session: &r.session_id,
                    revision: r.revision,
                    analysis: shared.spec(),
                    proven_keys: Some(keys),
                },
                c,
                &mut |u| {
                    if mapper_uri(u)
                        && index
                            .mapper
                            .as_ref()
                            .is_some_and(|m| !m.keep.contains_key(u))
                    {
                        return Ok(());
                    }
                    paths.insert(u.to_owned());
                    Ok(())
                },
            )
        };
        self.check_navigation(h, r, c)?;
        let mut paths = std::collections::BTreeSet::new();
        if !select(&keys, &mut paths)? {
            return Ok(None);
        }
        // The declaring file alone cannot prove applicability. Include the
        // actual argument owners and their transitive supertypes, including
        // unproven overlays returned by Core on each lookup.
        if r.operation == Operation::Definition && m.widen {
            let pos = r.position.as_ref().ok_or(Error::Invalid)?;
            let (_, call) = super::super::site_at(&unit, pos.line, pos.character as usize)
                .ok_or(Error::Invalid)?;
            let mut todo = call.args.to_vec();
            let mut seen = std::collections::BTreeSet::new();
            let mut scanned = std::collections::BTreeSet::new();
            while let Some(name) = todo.pop() {
                if !seen.insert(name.clone()) {
                    continue;
                }
                let mut selected = std::collections::BTreeSet::new();
                if !select(&[format!("O/{name}"), "*".into()], &mut selected)? {
                    return Ok(None);
                }
                for uri in selected.into_iter().filter(|u| u.ends_with(".java")) {
                    if !scanned.insert(uri.clone()) {
                        continue;
                    }
                    let row = shared.selected_unit(h, r, &uri, c, None)?;
                    paths.insert(uri);
                    todo.extend(row.base.into_values());
                    todo.extend(row.parents.into_values().flatten());
                }
            }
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

            while !frontier.is_empty() {
                let todo = frontier
                    .iter()
                    .map(|n| format!("P/{n}"))
                    .collect::<Vec<_>>();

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
                    let row = shared.selected_unit(h, r, &uri, c, None)?;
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
        }

        Ok(Some(paths.into_iter().collect()))
    }
}
