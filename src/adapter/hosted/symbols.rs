//! Ordered workspace symbols. A projection is usable only as a complete set:
//! Java, mapper XML, and explicitly handled context from the same binding.
use super::*;
use hyper_lsp_core::shared::{
    Analysis, CandidateQuery, CandidateScope, FactWriter, Projected, ProjectionPlan, ProjectionRole,
};
use std::collections::BTreeSet;
mod codec;
use codec::pack;
#[cfg(test)]
use codec::scan;
#[cfg(test)]
#[path = "../../../tests/support/symbol_codec.rs"]
mod tests;
const MARK: &str = "names/v1/java";
const GAP: &str = "symbols/gap";

pub(super) fn write(
    out: &mut FactWriter<'_>,
    uri: &str,
    sites: &[crate::Site],
    gap: bool,
    mut keys: Vec<String>,
    c: &Cancellation,
) -> Result<()> {
    let mut names = BTreeSet::new();
    for site in sites {
        if c.cancelled() {
            return Err(Error::Cancelled);
        }
        if site.call {
            continue;
        }
        names.insert(format!("{MARK}:{}", site.name.to_lowercase()));
    }
    keys.extend(names);
    if gap {
        keys.push(GAP.into());
    }
    keys.push(MARK.into());
    let block = pack(uri, sites, gap, c)?;
    out.candidate_keys(&keys)?;
    out.candidate_section(MARK, &block)
}

struct Partition {
    proof: CandidateScope,
    id: Analysis,
}
impl Partition {
    fn query<'a>(
        &'a self,
        session: &'a str,
        revision: u64,
        keys: Option<&'a [String]>,
    ) -> CandidateQuery<'a> {
        CandidateQuery {
            session,
            revision,
            analysis: &self.id,
            proven_keys: keys,
        }
    }
}
pub(super) struct Prepared {
    identity: u64,
    pub(super) modules: Option<(Arc<maven::Modules>, Lease)>,
    parts: Vec<Partition>,
    configs: Vec<(String, Lease)>,
    gap: bool,
}

impl Prepared {
    pub(super) fn prepare(
        h: &dyn HostServices,
        shared: &shared::Shared,
        session: &str,
        c: &Cancellation,
    ) -> Result<Option<Self>> {
        let revision = h.revision();
        let mut configs = Vec::new();
        let mut xml = false;
        let mut poms = Vec::new();
        // An XML deferral is only valid if the companion scope below seals
        // *all* XML members. Neither proof is exposed to navigation.
        let Some(java) = h.prepare_section(session, shared.spec(), MARK, c, &mut |uri, _| {
            if uri.ends_with(".java") {
                return Ok(ProjectionRole::Member);
            }
            if selection::mapper_uri(uri) {
                xml = true;
            } else if config::supported(uri) {
                configs.push((
                    uri.to_owned(),
                    h.reserve(uri.len() + std::mem::size_of::<(String, Lease)>())?,
                ));
            } else if uri.ends_with("/pom.xml") {
                // Only use these after the complete inventory has been sealed.
                poms.push(uri.to_owned());
            } else {
                return Ok(ProjectionRole::Unknown);
            }
            Ok(ProjectionRole::VerifiedContext)
        })?
        else {
            return Ok(None);
        };
        let mut parts = vec![Partition {
            proof: java,
            id: shared.spec().clone(),
        }];
        if xml {
            let Some(proof) =
                h.prepare_section(session, shared.mapper_spec(), MARK, c, &mut |uri, _| {
                    Ok(if selection::mapper_uri(uri) {
                        ProjectionRole::Member
                    } else if supported(uri) {
                        ProjectionRole::VerifiedContext
                    } else {
                        ProjectionRole::Unknown
                    })
                })?
            else {
                return Ok(None);
            };
            parts.push(Partition {
                proof,
                id: shared.mapper_spec().clone(),
            });
        }
        // Use the same order as the full engine, including duplicate GAVs.
        // No text or partial model survives preparation. Navigation checks
        // the same binding and revision both before and after resolution.
        let modules = if poms.is_empty() {
            None
        } else {
            match prepare_modules(h, session, revision, poms, c) {
                Ok(model) => Some(model),
                Err(Error::BudgetExceeded) => None,
                Err(e) => return Err(e),
            }
        };
        // Syntax errors anywhere affect every H1 page, even a full first page.
        let java = &parts[0];
        let gap_keys = [GAP.into()];
        let q = java.query(session, revision, Some(&gap_keys));
        let Some(mut plan) = h.plan_projection(&java.proof, MARK, q, c)? else {
            return Ok(None);
        };
        let gap = h.next_section(&java.proof, &mut plan, c, &mut |_, _| Ok(()))?;
        if revision != h.revision() {
            return Err(Error::Stale);
        }
        Ok(Some(Self {
            identity: generation(),
            modules,
            parts,
            configs,
            gap,
        }))
    }
}

struct Pending {
    uri: String,
    data: Vec<u8>,
    _lease: Lease,
    position: Option<codec::Position>,
}
struct Stream {
    plan: ProjectionPlan,
    head: Option<Pending>,
    done: bool,
}
pub(super) struct Resume {
    identity: u64,
    cursor: String,
    streams: Vec<Stream>,
    config: usize,
    config_head: Option<Pending>,
}
impl Stream {
    fn fill(&mut self, h: &Handle, part: &Partition, c: &Cancellation) -> Result<()> {
        if self.done || self.head.is_some() {
            return Ok(());
        }
        self.done = !h.next_section(&part.proof, &mut self.plan, c, &mut |uri, value| {
            let Projected::Saved(data) = value else {
                return Err(Error::Unavailable);
            };
            let lease = h.reserve(uri.len() + data.len())?;
            self.head = Some(Pending {
                uri: uri.into(),
                data: data.to_vec(),
                _lease: lease,
                position: None,
            });
            Ok(())
        })?;
        Ok(())
    }
}
impl Prepared {
    fn page(&self, h: &Handle, r: &Request, c: &Cancellation, runtime: &Runtime) -> Result<Page> {
        let mut page = SymbolPage::new(r, runtime.generation)?;
        if self.gap {
            page.mark_gap();
        }
        let mut slot = runtime.resume.lock().map_err(|_| Error::Unavailable)?;
        // One replaceable continuation, never a result list. Replaying an older
        // valid cursor starts a fresh ordered scan at its original offset.
        let mut resume = if let Some(saved) = slot
            .take()
            .filter(|x| self.identity == x.identity && r.cursor.as_ref() == Some(&x.cursor))
        {
            page.matched = page.skip;
            page.skip = 0;
            saved
        } else {
            let keys = [if page.needle.is_empty() {
                MARK.into()
            } else {
                page.needle.clone()
            }];
            let mut streams = Vec::new();
            for part in &self.parts {
                let q = part.query(&r.session_id, r.revision, Some(&keys));
                let plan = if page.needle.is_empty() {
                    h.plan_projection(&part.proof, MARK, q, c)?
                } else {
                    h.plan_names(&part.proof, MARK, q, c)?
                }
                .ok_or(Error::Unavailable)?;
                streams.push(Stream {
                    plan,
                    head: None,
                    done: false,
                });
            }
            Resume {
                identity: self.identity,
                streams,
                config: 0,
                cursor: String::new(),
                config_head: None,
            }
        };
        loop {
            if c.cancelled() {
                return Err(Error::Cancelled);
            }
            for (stream, part) in resume.streams.iter_mut().zip(&self.parts) {
                stream.fill(h, part, c)?;
            }
            let next = resume
                .streams
                .iter()
                .filter_map(|s| s.head.as_ref().map(|p| p.uri.as_str()))
                .min();
            let config = self
                .configs
                .get(resume.config)
                .filter(|(u, _)| next.is_none_or(|n| u.as_str() < n));
            let head = if let Some((uri, _)) = config {
                if resume.config_head.is_none() {
                    let snap = h.read(&r.session_id, uri)?;
                    if snap.revision != r.revision {
                        return Err(Error::Stale);
                    }
                    let unit = config::parse(uri, &snap.text);
                    let data = pack(uri, &unit.sites, false, c)?;
                    resume.config_head = Some(Pending {
                        uri: uri.clone(),
                        _lease: h.reserve(uri.len() + data.len())?,
                        data,
                        position: None,
                    });
                }
                &mut resume.config_head
            } else {
                let Some(stream) = resume
                    .streams
                    .iter_mut()
                    .filter(|s| s.head.is_some())
                    .min_by(|a, b| {
                        a.head
                            .as_ref()
                            .map(|x| &x.uri)
                            .cmp(&b.head.as_ref().map(|x| &x.uri))
                    })
                else {
                    break;
                };
                &mut stream.head
            };
            let file = head.as_mut().ok_or(Error::Invalid)?;
            codec::advance(&file.uri, &file.data, c, &mut file.position, |row| {
                if row.name.to_lowercase().contains(&page.needle) {
                    page.accept(&file.uri, &row.site())?;
                }
                Ok(page.page.next_cursor.is_none())
            })?;
            if let Some(cursor) = &page.page.next_cursor {
                resume.cursor = cursor.clone();
                break;
            }
            *head = None;
            if config.is_some() {
                resume.config += 1;
            }
        }
        // Validate even a page satisfied entirely by a buffered file, and every
        // other producer whose next item lies beyond this page.
        for part in &self.parts {
            let q = part.query(&r.session_id, r.revision, None);
            let _ = h.plan_projection(&part.proof, MARK, q, c)?;
        }
        if page.page.next_cursor.is_some() {
            *slot = Some(resume);
        }
        Ok(page.finish(r))
    }
}

impl JavaProvider {
    pub(super) fn projected_symbols(
        &self,
        h: &Handle,
        r: &Request,
        c: &Cancellation,
        runtime: &Runtime,
    ) -> Result<Option<Page>> {
        let Some(index) = self
            .covered
            .as_ref()
            .and_then(|state| state.symbols.as_ref())
        else {
            return Ok(None);
        };
        match index.page(h, r, c, runtime) {
            Ok(page) => Ok(Some(page)),
            Err(Error::BudgetExceeded | Error::Invalid | Error::Unavailable | Error::Missing) => {
                Ok(None)
            }
            Err(e) => Err(e),
        }
    }
}

// Apply the ordinary engine input allowance during background construction,
// then replace its temporary leases with the resolved model's capacities.
fn prepare_modules(
    h: &dyn HostServices,
    session: &str,
    revision: u64,
    poms: Vec<String>,
    c: &Cancellation,
) -> Result<(Arc<maven::Modules>, Lease)> {
    let mut model = maven::Modules::default();
    let mut work = Vec::new();
    for uri in poms {
        if c.cancelled() {
            return Err(Error::Cancelled);
        }
        let snap = h.read(session, &uri)?;
        if snap.revision != revision {
            return Err(Error::Stale);
        }
        let bytes = snap
            .text
            .len()
            .saturating_mul(6)
            .saturating_add(1024)
            .saturating_add(uri.len());
        work.push(h.reserve(bytes)?);
        model.add(&uri, &snap.text);
    }
    model.resolve();
    drop(work);
    let lease = h.reserve(model.retained_bytes())?;
    Ok((Arc::new(model), lease))
}
