//! Manifest of import sources. Paths are resolved relative to the manifest file.

use serde::Deserialize;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SourceKind {
    Obsidian,
    Cosense,
}

impl SourceKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Obsidian => "obsidian",
            Self::Cosense => "cosense",
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct SourceSpec {
    pub kind: SourceKind,
    pub name: String,
    pub path: PathBuf,
}

#[derive(Debug, Deserialize)]
pub struct Manifest {
    pub sources: Vec<SourceSpec>,
}

impl Manifest {
    pub fn load(path: &Path) -> Result<(Self, PathBuf), String> {
        let bytes = std::fs::read(path)
            .map_err(|error| format!("cannot read manifest {}: {error}", path.display()))?;
        let mut manifest: Self = serde_json::from_slice(&bytes)
            .map_err(|error| format!("invalid manifest {}: {error}", path.display()))?;
        let base = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        for source in &mut manifest.sources {
            if source.path.is_relative() {
                source.path = base.join(&source.path);
            }
        }
        manifest.validate()?;
        Ok((manifest, base))
    }

    fn validate(&self) -> Result<(), String> {
        if self.sources.is_empty() {
            return Err("manifest has no sources".into());
        }
        let mut names = BTreeSet::new();
        for source in &self.sources {
            if source.name.trim().is_empty() {
                return Err(format!(
                    "source at {} has an empty name",
                    source.path.display()
                ));
            }
            if !names.insert(source.name.clone()) {
                return Err(format!("duplicate source name {:?}", source.name));
            }
            if source.name.contains('\0') {
                return Err(format!("source name {:?} contains NUL", source.name));
            }
        }
        Ok(())
    }

    /// Resolve `--source` selections. An empty selection means every source.
    ///
    /// Cosense sources are one logical import: cross-project links need every
    /// project's page map, so selecting any Cosense source selects all of them.
    pub fn select(&self, requested: &[String]) -> Result<Vec<usize>, String> {
        let mut selected = Vec::new();
        if requested.is_empty() {
            selected.extend(0..self.sources.len());
        } else {
            for name in requested {
                let index = self
                    .sources
                    .iter()
                    .position(|source| &source.name == name)
                    .ok_or_else(|| {
                        format!("unknown source {:?}; manifest has {:?}", name, self.names())
                    })?;
                if !selected.contains(&index) {
                    selected.push(index);
                }
            }
        }
        let cosense: Vec<usize> = self
            .sources
            .iter()
            .enumerate()
            .filter_map(|(index, source)| (source.kind == SourceKind::Cosense).then_some(index))
            .collect();
        if cosense.iter().any(|index| selected.contains(index)) {
            for index in cosense {
                if !selected.contains(&index) {
                    selected.push(index);
                }
            }
        }
        selected.sort_unstable();
        Ok(selected)
    }

    pub fn names(&self) -> Vec<&str> {
        self.sources
            .iter()
            .map(|source| source.name.as_str())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(sources: &[(&str, SourceKind)]) -> Manifest {
        Manifest {
            sources: sources
                .iter()
                .map(|(name, kind)| SourceSpec {
                    kind: *kind,
                    name: (*name).to_owned(),
                    path: PathBuf::from(name),
                })
                .collect(),
        }
    }

    #[test]
    fn selects_all_by_default_and_requires_cosense_together() {
        let manifest = manifest(&[
            ("zk", SourceKind::Obsidian),
            ("satler", SourceKind::Cosense),
            ("satler-p", SourceKind::Cosense),
        ]);
        assert_eq!(manifest.select(&[]).unwrap(), [0, 1, 2]);
        assert_eq!(manifest.select(&["zk".into()]).unwrap(), [0]);
        assert_eq!(manifest.select(&["satler".into()]).unwrap(), [1, 2]);
        assert!(manifest.select(&["satler".into(), "zk".into()]).is_ok());
        assert!(manifest.select(&["nope".into()]).is_err());
    }
}
