//! A planned view borrows the immutable stock body and shares replacement
//! buffers or spools. Only the index and the pickle header are rebuilt.
use super::{align4, indexed_archive, ArchiveSource, AsarError, ParsedAsar, Result};
use crate::AsarPatchSpec;
use std::sync::Arc;

pub struct AsarOverlay {
    view: ParsedAsar,
}

impl AsarOverlay {
    pub fn new(stock: ParsedAsar) -> Self {
        Self { view: stock }
    }

    pub fn view(&self) -> &ParsedAsar {
        &self.view
    }

    /// The producer of each layer must have reviewed the preceding view.
    /// Conflicts within a plan are invalid. A subsequent plan may intentionally
    /// replace an earlier insertion without turning it into a stock entry.
    pub fn apply(self, layer: AsarPatchSpec) -> Result<Self> {
        layer.verify_source(&self.view)?;
        if layer.is_empty() {
            return Ok(self);
        }
        for name in layer.replacements.keys() {
            if layer.insertions.contains_key(name) {
                return Err(AsarError::ValidationFailed(format!(
                    "conflicting writes for {name}"
                )));
            }
            if self.view.entry(name).is_none() {
                return Err(AsarError::EntryNotFound(name.clone()));
            }
        }
        let (stock, mut spec) = match self.view.source {
            ArchiveSource::Overlay { stock, spec } => (stock, Arc::unwrap_or_clone(spec)),
            _ => {
                let mut spec = AsarPatchSpec::for_archive(&self.view);
                spec.source_archive_sha256 = layer.source_archive_sha256;
                (Arc::new(self.view), spec)
            }
        };
        for (name, data) in layer.replacements.into_iter().chain(layer.insertions) {
            if stock.entry(&name).is_some() {
                spec.replacements.insert(name, data);
            } else {
                spec.insertions.insert(name, data);
            }
        }
        let (body_len, json, tree) = crate::patcher::planned_header(&stock, &spec)?;
        let header_size = 8 + align4(json.len());
        let size = body_len
            .checked_add(8 + header_size)
            .ok_or_else(|| AsarError::InvalidArchive("planned archive too large".into()))?;
        let source = ArchiveSource::Overlay {
            stock,
            spec: Arc::new(spec),
        };
        let view = indexed_archive(source, size, (header_size, json, tree))?;
        Ok(Self { view })
    }

    /// Return a flat recipe against the original stock archive. A materialized
    /// intermediate can never become the input of a transaction.
    pub fn into_spec(self) -> AsarPatchSpec {
        match self.view.source {
            ArchiveSource::Overlay { spec, .. } => Arc::unwrap_or_clone(spec),
            _ => AsarPatchSpec::for_archive(&self.view),
        }
    }
}
