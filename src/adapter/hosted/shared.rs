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
        let analysis = Analysis {
            provider: "java".into(),
            version: 1,
            config: "java:tree-sitter-java-0.23.5:null".into(),
        };
        let parses = Arc::new(AtomicUsize::new(0));
        let calls = parses.clone();
        rt.install(analysis.clone(), working_bytes, move |uri, text, c| {
            if !uri.ends_with(".java") {
                return Err(Error::Invalid);
            }
            if text.len() > 512 * 1024 || 65536 + text.len() * 32 > working_bytes {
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
            let tree = parser.parse(text, None).ok_or(Error::Unavailable)?;
            let unit = crate::java::from_tree(&tree, text);
            if c.cancelled() {
                return Err(Error::Cancelled);
            }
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
            drop(tree);
            // Separate sections so a structure query never needs to materialize a Unit.
            let mut bytes = vec![0; 4];
            let mut sink = Sink {
                bytes: &mut bytes,
                limit: working_bytes / 2,
                cancel: c,
            };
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
    pub fn provider(&self, session: Arc<Session>) -> JavaProvider {
        let mut p = JavaProvider::new(&session.handle().workspace, session.clone());
        p.shared = Some(Shared {
            generation: super::generation(),
            session,
            analysis: self.analysis.clone(),
        });
        p
    }
}
pub(super) struct Shared {
    pub(super) generation: u64,
    session: Arc<Session>,
    analysis: Analysis,
}
impl Shared {
    fn read<T: serde::de::DeserializeOwned>(
        &self,
        uri: &str,
        c: &Cancellation,
        unit: bool,
    ) -> Result<T> {
        let view = self.session.view(&self.analysis, uri)?;
        let facts = self.session.facts(&view, c)?;
        let bytes = facts.as_slice();
        let header = bytes.first_chunk::<4>().ok_or(Error::Invalid)?;
        let split = u32::from_le_bytes(*header) as usize;
        if split <= 4 || split >= bytes.len() {
            return Err(Error::Invalid);
        }
        let section = if unit {
            bytes.get(4..split)
        } else {
            bytes.get(split..)
        }
        .ok_or(Error::Invalid)?;
        serde_json::from_slice(section).map_err(|_| Error::Invalid)
    }
    pub(super) fn unit(&self, uri: &str, c: &Cancellation) -> Result<Unit> {
        self.read(uri, c, true)
    }
    pub(super) fn declarations(&self, doc: Document, c: &Cancellation) -> Result<views::File> {
        let file: views::File = self.read(&doc.uri, c, false)?;
        Ok(file.bind(doc))
    }
}
