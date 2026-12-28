//! Resolve a superset of the files consulted by links. Simple names only
//! select files. Binding, conflicts, confidence and ordering stay in links.
use super::*;
use hyper_lsp_core::shared::CandidateQuery;

impl File {
    pub(in crate::adapter::hosted) fn relation_keys(&self, keys: &mut BTreeSet<String>) {
        // Include nested names (shadowing) and duplicates (negative evidence).
        for row in &self.rows {
            if row.parent_id.is_none()
                || matches!(row.kind.as_str(), "class" | "interface" | "enum" | "record")
            {
                keys.insert(format!("T/{}", row.name));
            }
        }
        for (_, parent) in &self.parents {
            let compact = parent.split_whitespace().collect::<String>();
            if let Some((name, _)) = applied(&compact) {
                let simple = name.rsplit('.').next().unwrap_or(name);
                keys.insert(format!("H/{simple}"));
            }
        }
    }

    fn dependencies(&self, keys: &mut BTreeSet<String>) {
        let mut add = |text: &str| {
            let compact = text.split_whitespace().collect::<String>();
            for token in compact.split(['<', '>', ',', '[', ']', '&', '.']) {
                if !token.is_empty() {
                    keys.insert(format!("T/{token}"));
                }
            }
        };
        for row in &self.rows {
            if row.parent_id.is_none() {
                add(&row.name);
            }
            for ty in row
                .parameter_types
                .iter()
                .flatten()
                .flatten()
                .chain(row.return_type.iter())
            {
                add(ty);
            }
        }
        for (_, name) in &self.parents {
            add(name);
        }
        for ty in self.bounds.values().flat_map(|b| b.values()) {
            add(ty);
        }
    }
}

impl JavaProvider {
    pub(super) fn indexed_links(
        &self,
        h: &Handle,
        q: &HostedQuery,
        c: &Cancellation,
        rt: &Runtime,
    ) -> Result<Option<Batch<Relation>>, Status> {
        let (Some(scope), Some(shared)) = (&self.covered, &self.shared) else {
            return Ok(None);
        };
        let s = q.scope();
        let (epoch, mut pending) = {
            let edits = rt.edits.lock().map_err(|_| Status::Error)?;
            let extra = edits
                .uris
                .get(&s.session_id)
                .into_iter()
                .flatten()
                .filter(|u| u.ends_with(".java"))
                .cloned()
                .collect::<BTreeSet<_>>();
            (edits.epoch, extra)
        };
        let visit = |keys: Option<&[String]>, paths: &mut BTreeSet<String>| {
            h.visit_candidates(
                &scope.java,
                CandidateQuery {
                    session: &s.session_id,
                    revision: s.revision,
                    analysis: shared.spec(),
                    proven_keys: keys,
                },
                c,
                &mut |u| {
                    if u.ends_with(".java") {
                        paths.insert(u.into());
                    }
                    Ok(())
                },
            )
            .map_err(super::super::status)
        };
        visit(None, &mut pending)?;
        let load = |uri: &str| {
            shared
                .selected_declarations(h, s, uri, c)
                .map_err(super::super::status)
        };
        let origin = &s.document.uri;
        let mut first = load(origin)?;
        let names = first
            .rows
            .iter()
            .filter(|d| d.kind == "method" && intersects(d.selection, q))
            .map(|d| d.name.clone())
            .collect();
        first.retain_related(&names);
        let mut files = BTreeMap::new();
        let mut types = BTreeSet::new();
        let mut keys = BTreeSet::from(["*".to_owned()]);
        let mut seen = BTreeSet::new();
        // Only descendants of the origin can emit downward arrows. Finish
        // reverse inheritance before following signature types and ancestors.
        for down in [true, false] {
            if !down {
                keys.append(&mut types);
            }
            let mut fresh = vec![&first];
            loop {
                for f in fresh {
                    if down {
                        for d in f.rows.iter().filter(|d| d.parent_id.is_none()) {
                            keys.insert(format!("H/{}", d.name));
                        }
                        f.dependencies(&mut types);
                    } else {
                        f.dependencies(&mut keys);
                    }
                }
                let query = keys
                    .into_iter()
                    .filter(|k| seen.insert(k.clone()))
                    .collect::<Vec<_>>();
                keys = BTreeSet::new();
                if query.is_empty() {
                    break;
                }
                if !visit(Some(&query), &mut pending)? {
                    return Ok(None);
                }
                let mut new = Vec::new();
                while let Some(uri) = pending.pop_first() {
                    if &uri == origin || files.contains_key(&uri) {
                        continue;
                    }
                    let mut file = load(&uri)?;
                    file.retain_related(&names);
                    new.push(uri.clone());
                    files.insert(uri, file);
                }
                fresh = new.iter().map(|u| &files[u]).collect();
            }
        }
        let all = std::iter::once(first)
            .chain(files.into_values())
            .collect::<Vec<_>>();
        let result = links(&all, q, c)?;
        visit(None, &mut pending)?;
        if h.revision() != s.revision || rt.edits.lock().map_err(|_| Status::Error)?.epoch != epoch
        {
            return Err(Status::Stale);
        }
        Ok(Some(result))
    }
}
