use super::{JavaProvider, Unit, views};
use hyper_lsp_core::{
    Cancellation, Document, Error, Result,
    shared::{Analysis, Runtime, Session},
};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

// Stop encoding before exceeding the output allowance, including hostile long names.
struct Sink<'a> {
    bytes: &'a mut Vec<u8>,
    limit: usize,
    cancel: &'a Cancellation,
}
impl std::io::Write for Sink<'_> {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        if self.cancel.cancelled() || b.len() > self.limit.saturating_sub(self.bytes.len()) {
            return Err(std::io::ErrorKind::Other.into());
        }
        self.bytes.extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
impl Sink<'_> {
    fn encode(&mut self, data: &impl serde::Serialize) -> Result<()> {
        serde_json::to_writer(&mut *self, data).map_err(|_| {
            if self.cancel.cancelled() {
                Error::Cancelled
            } else {
                Error::BudgetExceeded
            }
        })
    }
}

/// Install once per authorized runtime. Registration is separate from session attachment.
pub struct JavaFacts {
    analysis: Analysis,
    parses: Arc<AtomicUsize>,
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
            version: 4,
            config: format!("java:tree-sitter-java-0.23.5:{config}"),
        };
        let parses = Arc::new(AtomicUsize::new(0));
        let calls = parses.clone();
        rt.install(analysis.clone(), working_bytes, move |uri, text, c| {
            if !uri.ends_with(".java") {
                return Err(Error::Invalid);
            }
            if working_bytes < 65536 {
                return Err(Error::BudgetExceeded);
            }
            if c.cancelled() {
                return Err(Error::Cancelled);
            }
            let mut parser = tree_sitter::Parser::new();
            parser
                .set_language(&tree_sitter_java::LANGUAGE.into())
                .map_err(|_| Error::Invalid)?;
            calls.fetch_add(1, Ordering::Relaxed);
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
            drop(tree);
            // Separate sections so a structure query never needs to materialize a Unit.
            #[cfg(test)]
            let _timer = crate::route_probe::start("encode");
            let mut bytes = vec![0; 8];
            let mut sink = Sink {
                bytes: &mut bytes,
                limit: working_bytes / 2,
                cancel: c,
            };
            // Keep the route projection in the same fact, exactly once.
            sink.encode(&std::mem::take(&mut unit.routes))?;
            let routes_end = u32::try_from(sink.bytes.len()).map_err(|_| Error::BudgetExceeded)?;
            sink.bytes[4..8].copy_from_slice(&routes_end.to_le_bytes());
            sink.encode(&unit)?;
            drop(unit);
            let boundary = u32::try_from(sink.bytes.len()).map_err(|_| Error::BudgetExceeded)?;
            sink.bytes[..4].copy_from_slice(&boundary.to_le_bytes());
            sink.encode(&file)?;
            bytes.shrink_to_fit();
            Ok(bytes)
        })?;
        Ok(Self { analysis, parses })
    }
    pub fn analysis(&self) -> &Analysis {
        &self.analysis
    }
    pub fn parses(&self) -> usize {
        self.parses.load(Ordering::Relaxed)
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
        p.manifest_required = true;
        p
    }
    pub fn provider(&self, session: Arc<Session>) -> JavaProvider {
        let mut p = JavaProvider::new(&session.handle().workspace, session.clone());
        p.shared = Some(Shared {
            parses: self.parses.clone(),
            generation: super::generation(),
            session,
            analysis: self.analysis.clone(),
        });
        p
    }
}
pub(super) struct Shared {
    parses: Arc<AtomicUsize>,
    pub(super) generation: u64,
    session: Arc<Session>,
    analysis: Analysis,
}
enum Section {
    Routes,
    Unit,
    Declarations,
}
impl Shared {
    pub(super) fn spec(&self) -> &Analysis {
        &self.analysis
    }
    fn read<T: serde::de::DeserializeOwned>(
        &self,
        uri: &str,
        c: &Cancellation,
        part: Section,
    ) -> Result<T> {
        #[cfg(test)]
        let fetch = crate::route_probe::start("core_view_and_facts");
        let view = self.session.view(&self.analysis, uri)?;
        let facts = self.session.facts(&view, c)?;
        #[cfg(test)]
        drop(fetch);
        let bytes = facts.as_slice();
        let header = bytes.first_chunk::<8>().ok_or(Error::Invalid)?;
        let end = u32::from_le_bytes(header[..4].try_into().unwrap()) as usize;
        let routes_end = u32::from_le_bytes(header[4..].try_into().unwrap()) as usize;
        if routes_end <= 8 || end <= routes_end || end >= bytes.len() {
            return Err(Error::Invalid);
        }
        let section = match part {
            Section::Routes => &bytes[8..routes_end],
            Section::Unit => &bytes[routes_end..end],
            Section::Declarations => &bytes[end..],
        };
        #[cfg(test)]
        let _timer = crate::route_probe::start("decode");
        serde_json::from_slice(section).map_err(|_| Error::Invalid)
    }
    pub(super) fn route_unit(&self, uri: &str, c: &Cancellation) -> Result<Unit> {
        Ok(Unit {
            routes: self.read(uri, c, Section::Routes)?,
            ..Unit::default()
        })
    }
    // Session::view requires residency. For a nonresident authorized snapshot
    // decode just this unit without applying Saved or creating a second index.
    pub(super) fn authorized_unit(&self, uri: &str, text: &str, c: &Cancellation) -> Result<Unit> {
        match self.unit(uri, c) {
            Err(Error::Missing) => {
                if c.cancelled() {
                    return Err(Error::Cancelled);
                }
                let mut parser = tree_sitter::Parser::new();
                parser
                    .set_language(&tree_sitter_java::LANGUAGE.into())
                    .map_err(|_| Error::Invalid)?;
                self.parses.fetch_add(1, Ordering::Relaxed);
                let tree = parser.parse(text, None).ok_or(Error::Unavailable)?;
                Ok(crate::java::from_tree(&tree, text))
            }
            result => result,
        }
    }
    pub(super) fn unit(&self, uri: &str, c: &Cancellation) -> Result<Unit> {
        self.read(uri, c, Section::Unit)
    }
    pub(super) fn declarations(&self, doc: Document, c: &Cancellation) -> Result<views::File> {
        let file: views::File = self.read(&doc.uri, c, Section::Declarations)?;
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
        let p = self.provider(session);
        let shared = p.shared.as_ref().ok_or("session")?;
        let c = Cancellation::default();
        crate::adapter::load_units(workspace, revision, root, sources, |uri, text| {
            rt.apply(&[hyper_lsp_core::Change::Saved {
                uri: uri.into(),
                text: text.into(),
            }])
            .map_err(|e| format!("{e:?}"))?;
            let mut unit = shared.unit(uri, &c).map_err(|e| format!("{e:?}"))?;
            unit.routes = shared
                .read(uri, &c, Section::Routes)
                .map_err(|e| format!("{e:?}"))?;
            Ok(unit)
        })
    }
}
