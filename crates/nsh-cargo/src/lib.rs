//! Cargo roots own dependency overrides. Build tools materialize source
//! defaults at each consumer root rather than relying on transitive patches.
// MagicTutor fork: 为 nsh-cli 抽取独立的 Cargo [patch] 合并与落盘策略，确保生成工作区与源码仓使用一致的依赖重定向；退场条件：上游 nsh-cli 原生支持读取并合并宿主 workspace [patch] 后可移除。
use std::{collections::BTreeMap, fs, path::Path};

use anyhow::{Context as _, bail};

/// Normalized Cargo patches, with paths anchored at their declaring root.
#[derive(Debug, Clone, Default)]
pub struct WorkspacePatches(BTreeMap<String, toml::Table>);

fn specification(value: &toml::Value) -> anyhow::Result<toml::Table> {
    match value {
        toml::Value::Table(table) => Ok(table.clone()),
        toml::Value::String(version) => Ok(toml::Table::from_iter([(
            "version".into(),
            toml::Value::String(version.clone()),
        )])),
        _ => bail!("invalid Cargo patch specification"),
    }
}

impl WorkspacePatches {
    /// Reads one root's patch declarations and resolves every relative path.
    pub fn read(root: &Path) -> anyhow::Result<Self> {
        let manifest: toml::Table = toml::from_str(&fs::read_to_string(root.join("Cargo.toml"))?)?;
        let mut result = Self::default();
        if let Some(patches) = manifest.get("patch") {
            for (registry, entries) in patches.as_table().context("Cargo patch table")? {
                let mut normalized = toml::Table::new();
                for (name, value) in entries.as_table().context("Cargo registry patch table")? {
                    let mut spec = specification(value)?;
                    if let Some(path) = spec.get("path").and_then(toml::Value::as_str) {
                        let absolute = dunce::canonicalize(root.join(path)).with_context(|| {
                            format!("resolve Cargo patch {name} declared in {}", root.display())
                        })?;
                        spec.insert(
                            "path".into(),
                            toml::Value::String(absolute.to_string_lossy().into_owned()),
                        );
                    }
                    normalized.insert(name.clone(), toml::Value::Table(spec));
                }
                result.0.insert(registry.clone(), normalized);
            }
        }
        Ok(result)
    }

    /// Merges explicit application roots; conflicting overrides are errors.
    pub fn merge(&mut self, other: Self) -> anyhow::Result<()> {
        for (registry, entries) in other.0 {
            let target = self.0.entry(registry.clone()).or_default();
            for (name, spec) in entries {
                if let Some(existing) = target.get(&name) {
                    if existing != &spec {
                        bail!(
                            "application workspaces declare different patches for {name} in {registry}"
                        );
                    }
                } else {
                    target.insert(name, spec);
                }
            }
        }
        Ok(())
    }

    /// Fills source defaults without replacing explicit application choices.
    pub fn with_defaults(mut self, defaults: Self) -> Self {
        for (registry, entries) in defaults.0 {
            let target = self.0.entry(registry).or_default();
            let explicit: std::collections::BTreeSet<String> = target
                .iter()
                .map(|(key, value)| {
                    value
                        .get("package")
                        .and_then(toml::Value::as_str)
                        .unwrap_or(key)
                        .to_owned()
                })
                .collect();
            for (name, spec) in entries {
                let package = spec
                    .get("package")
                    .and_then(toml::Value::as_str)
                    .unwrap_or(&name);
                if !explicit.contains(package) {
                    target.entry(name).or_insert(spec);
                }
            }
        }
        self
    }

    fn config(&self) -> toml::Table {
        toml::Table::from_iter([(
            "patch".into(),
            toml::Value::Table(
                self.0
                    .iter()
                    .map(|(name, entries)| (name.clone(), toml::Value::Table(entries.clone())))
                    .collect(),
            ),
        )])
    }

    /// Adds missing overrides while preserving a generated manifest's text.
    /// Existing host redirects are type identity constraints, never defaults.
    pub fn append_to(&self, base: &str) -> anyhow::Result<String> {
        let manifest: toml::Table = toml::from_str(base)?;
        let mut missing = Self::default();
        for (registry, entries) in &self.0 {
            for (name, spec) in entries {
                if let Some(existing) = manifest
                    .get("patch")
                    .and_then(|v| v.get(registry))
                    .and_then(|v| v.get(name))
                {
                    let mut existing_spec = specification(existing)?;
                    if let Some(path) = existing_spec.get("path").and_then(toml::Value::as_str)
                        && let Ok(canonical) = dunce::canonicalize(path)
                    {
                        existing_spec.insert(
                            "path".into(),
                            toml::Value::String(canonical.to_string_lossy().into_owned()),
                        );
                    }
                    if existing_spec != specification(spec)? {
                        bail!(
                            "application patch for {name} in {registry} conflicts with the host's dependency source"
                        );
                    }
                } else {
                    missing
                        .0
                        .entry(registry.clone())
                        .or_default()
                        .insert(name.clone(), spec.clone());
                }
            }
        }
        if missing.0.is_empty() {
            return Ok(base.to_owned());
        }
        Ok(format!("{base}\n{}", toml::to_string(&missing.config())?))
    }

    /// Writes Cargo's explicit config atomically for an independent consumer.
    pub fn write_config(&self, path: &Path) -> anyhow::Result<()> {
        let text = toml::to_string(&self.config())?;
        if fs::read_to_string(path).ok().as_deref() == Some(&text) {
            return Ok(());
        }
        let temporary = path.with_extension(format!("tmp-{}", std::process::id()));
        fs::write(&temporary, text)?;
        fs::rename(temporary, path)?;
        Ok(())
    }
}
