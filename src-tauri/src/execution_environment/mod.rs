//! Explicit execution targets for the personal Windows/WSL integration.
//!
//! Constructing or inspecting a target never rewrites global settings. The
//! existing single-environment switch remains unchanged until its callers can
//! pass a context through the complete operation, including auth and recovery.

pub(crate) mod acceptance;
pub mod registry;
pub(crate) mod runtime_policy;
mod transaction;

use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::AppError;
use crate::live::engine::{sha256_hex, DeviceStore};

pub use transaction::EnvironmentWrite;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum EnvironmentId {
    Windows,
    Wsl { distribution: String, user: String },
}

impl EnvironmentId {
    pub fn wsl(distribution: &str, user: &str) -> Result<Self, AppError> {
        // Distribution names are Windows share names. Linux user names are
        // case sensitive; display labels never serve as environment identity.
        for value in [distribution, user] {
            if value.is_empty()
                || value.trim() != value
                || matches!(value, "." | "..")
                || value
                    .chars()
                    .any(|c| c.is_control() || r#"\/:*?"<>|"#.contains(c))
            {
                return Err(AppError::Message("无效的 WSL 发行版或用户标识".into()));
            }
        }
        Ok(Self::Wsl {
            distribution: distribution.to_owned(),
            user: user.to_owned(),
        })
    }

    pub fn storage_key(&self) -> String {
        match self {
            Self::Windows => "windows".into(),
            Self::Wsl { distribution, user } => {
                let identity = format!("{}\0{user}", distribution.to_lowercase());
                format!("wsl-{}", sha256_hex(identity.as_bytes()))
            }
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Windows => "Windows",
            Self::Wsl { .. } => "WSL",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EnvironmentTool {
    Claude,
    Codex,
}

impl EnvironmentTool {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
        }
    }
}

/// Only explicit, validated directories. No fallback to another environment on
/// an unreachable WSL share or a missing file.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EnvironmentContext {
    id: EnvironmentId,
    home: PathBuf,
    claude_dir: PathBuf,
    codex_dir: PathBuf,
    #[serde(skip)]
    state_root: PathBuf,
}

impl EnvironmentContext {
    pub fn new(
        id: EnvironmentId,
        home: PathBuf,
        claude_dir: PathBuf,
        codex_dir: PathBuf,
        state_root: PathBuf,
    ) -> Result<Self, AppError> {
        if let EnvironmentId::Wsl { distribution, user } = &id {
            EnvironmentId::wsl(distribution, user)?;
        }
        for path in [&home, &claude_dir, &codex_dir, &state_root] {
            if !path.is_absolute() || path.components().any(|c| matches!(c, Component::ParentDir)) {
                return Err(AppError::Message(
                    "环境目录必须为不含上级跳转的绝对路径".into(),
                ));
            }
        }
        // Compare both lexical names and existing symlink/junction targets.
        // Missing directories are valid; inaccessible ones are not silently
        // interpreted as a different environment.
        let canonical_claude = canonical_existing_ancestor(&claude_dir)?;
        let canonical_codex = canonical_existing_ancestor(&codex_dir)?;
        if overlaps(&canonical_claude, &canonical_codex) {
            return Err(AppError::Message("Claude 与 Codex 配置目录不能重叠".into()));
        }
        let state_root = canonical_existing_ancestor(&state_root)?;
        if overlaps(&state_root, &canonical_claude) || overlaps(&state_root, &canonical_codex) {
            return Err(AppError::Message("环境恢复目录与客户端目录不能重叠".into()));
        }
        let context = Self {
            id,
            home,
            claude_dir,
            codex_dir,
            state_root,
        };
        context.check_ownership()?;
        Ok(context)
    }

    pub fn id(&self) -> &EnvironmentId {
        &self.id
    }

    pub fn home(&self) -> &Path {
        &self.home
    }

    pub fn directory(&self, tool: EnvironmentTool) -> &Path {
        match tool {
            EnvironmentTool::Claude => &self.claude_dir,
            EnvironmentTool::Codex => &self.codex_dir,
        }
    }

    pub fn device_store(&self) -> DeviceStore {
        DeviceStore::at(
            self.state_root
                .join("environments")
                .join(self.id.storage_key()),
        )
    }

    /// Check an entire registry before enabling writes. Both tools and all
    /// environments must have disjoint physical targets.
    pub fn validate_registry(contexts: &[Self]) -> Result<(), AppError> {
        let mut seen: Vec<(&Self, PathBuf)> = Vec::new();
        for (index, context) in contexts.iter().enumerate() {
            if contexts[..index]
                .iter()
                .any(|other| other.id.storage_key() == context.id.storage_key())
            {
                return Err(AppError::Message("环境标识重复".into()));
            }
            context.check_ownership()?;
            for tool in [EnvironmentTool::Claude, EnvironmentTool::Codex] {
                let directory = canonical_existing_ancestor(context.directory(tool))?;
                if seen
                    .iter()
                    .any(|(_, previous)| overlaps(previous, &directory))
                {
                    return Err(AppError::Message(
                        "不同环境或工具指向了重叠的配置目录".into(),
                    ));
                }
                seen.push((context, directory));
            }
        }
        for context in contexts {
            let state_root = canonical_existing_ancestor(&context.state_root)?;
            if seen
                .iter()
                .any(|(_, directory)| overlaps(&state_root, directory))
            {
                return Err(AppError::Message(
                    "环境恢复目录不能位于其他工具的配置目录内".into(),
                ));
            }
        }
        Ok(())
    }

    fn check_ownership(&self) -> Result<(), AppError> {
        for path in [&self.home, &self.claude_dir, &self.codex_dir] {
            let resolved = canonical_existing_ancestor(path)?;
            match (&self.id, wsl_location(&resolved)?) {
                (EnvironmentId::Windows, None) => {}
                (EnvironmentId::Wsl { distribution, user }, Some(location))
                    if distribution.eq_ignore_ascii_case(&location.distribution)
                        && *user == location.user => {}
                _ => return Err(AppError::Message("环境标识与目录归属不一致".into())),
            }
        }
        if wsl_location(&canonical_existing_ancestor(&self.state_root)?)?.is_some() {
            return Err(AppError::Message(
                "环境恢复记录必须保存在 Windows 本机目录".into(),
            ));
        }
        Ok(())
    }
}

pub(crate) fn canonical_existing_ancestor(path: &Path) -> Result<PathBuf, AppError> {
    let mut ancestor = path;
    let mut tail = Vec::new();
    loop {
        match std::fs::canonicalize(ancestor) {
            Ok(mut resolved) => {
                for part in tail.into_iter().rev() {
                    resolved.push(part);
                }
                return Ok(resolved);
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let Some(name) = ancestor.file_name() else {
                    return Ok(path.to_owned());
                };
                tail.push(name.to_owned());
                let Some(parent) = ancestor.parent() else {
                    return Ok(path.to_owned());
                };
                ancestor = parent;
            }
            Err(error) => return Err(AppError::io(ancestor, error)),
        }
    }
}

pub(crate) fn path_key(path: &Path) -> String {
    let raw = path.to_string_lossy().replace('\\', "/");
    let raw = if raw
        .get(..8)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("//?/UNC/"))
    {
        format!("//{}", &raw[8..])
    } else {
        raw.strip_prefix("//?/").map(str::to_owned).unwrap_or(raw)
    };
    // Windows host / distribution names ignore case. Linux file paths don't.
    let parts: Vec<_> = raw.split('/').collect();
    if parts.len() > 3
        && (parts[2].eq_ignore_ascii_case("wsl$") || parts[2].eq_ignore_ascii_case("wsl.localhost"))
    {
        format!(
            "//wsl.localhost/{}/{}",
            parts[3].to_lowercase(),
            parts[4..].join("/")
        )
        .trim_end_matches('/')
        .to_owned()
    } else {
        #[cfg(windows)]
        let raw = raw.to_lowercase();
        raw.trim_end_matches('/').to_owned()
    }
}

fn overlaps(a: &Path, b: &Path) -> bool {
    let a = path_key(a);
    let b = path_key(b);
    a == b || a.starts_with(&(b.clone() + "/")) || b.starts_with(&(a + "/"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WslLocation {
    pub distribution: String,
    pub user: String,
    pub home: PathBuf,
}

/// Recognize current WSL overrides without starting a distribution, executing
/// shell code or reading any credentials. An unfamiliar WSL layout is an error
/// requiring an explicit binding, never a Windows fallback.
pub fn wsl_location(path: &Path) -> Result<Option<WslLocation>, AppError> {
    let key = path_key(path);
    let Some(rest) = key.strip_prefix("//wsl.localhost/") else {
        return Ok(None);
    };
    let parts: Vec<_> = rest.split('/').collect();
    if parts.iter().any(|p| matches!(*p, "." | ".." | "")) {
        return Err(AppError::Message("WSL 目录包含无效路径段".into()));
    }
    let (user, count) = match parts.as_slice() {
        [_, "home", user, ..] => (*user, 3),
        [_, "root", ..] => ("root", 2),
        _ => {
            return Err(AppError::Message(
                "无法确定 WSL 目录所属用户，请明确配置环境".into(),
            ))
        }
    };
    EnvironmentId::wsl(parts[0], user)?;
    Ok(Some(WslLocation {
        distribution: parts[0].to_owned(),
        user: user.to_owned(),
        home: PathBuf::from(format!(r"\\wsl.localhost\{}", parts[..count].join(r"\"))),
    }))
}

/// Migration ownership is planned per tool, not copied to both environments.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LegacyBinding {
    pub tool: EnvironmentTool,
    pub environment: EnvironmentId,
    pub directory: PathBuf,
    pub provider_id: Option<String>,
}

pub fn plan_legacy_binding(
    tool: EnvironmentTool,
    directory: PathBuf,
    provider_id: Option<String>,
) -> Result<LegacyBinding, AppError> {
    let environment = match wsl_location(&directory)? {
        Some(location) => EnvironmentId::wsl(&location.distribution, &location.user)?,
        None => EnvironmentId::Windows,
    };
    Ok(LegacyBinding {
        tool,
        environment,
        directory,
        provider_id,
    })
}

/// A reference into the existing supplier library, not a credential export.
/// Names remain owned by CC Switch; consumers must bind by environment/tool/id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderCatalogEntry {
    pub tool: EnvironmentTool,
    pub id: String,
    pub name: String,
    pub official: bool,
}

impl ProviderCatalogEntry {
    pub fn of(
        tool: EnvironmentTool,
        provider: &crate::provider::Provider,
    ) -> Result<Self, AppError> {
        if provider.id.trim().is_empty() || provider.name.trim().is_empty() {
            return Err(AppError::Message(
                "供应商缺少标识或名称，请先在 CC Switch 中修复".into(),
            ));
        }
        Ok(Self {
            tool,
            id: provider.id.clone(),
            name: provider.name.clone(),
            official: provider.has_official_category(),
        })
    }
}

#[cfg(test)]
mod tests;
