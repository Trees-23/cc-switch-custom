//! Read-only target resolution. Preview is opt-in until auth/mode migration is
//! complete; the legacy runtime remains the default in normal desktop launches.

use serde::{Deserialize, Serialize};

use super::{
    plan_legacy_binding, wsl_location, EnvironmentContext, EnvironmentId, EnvironmentTool,
    LegacyBinding,
};
use crate::error::AppError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EnvironmentSelection {
    Windows,
    Wsl,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EnvironmentAvailability {
    pub enabled: bool,
    pub initial: EnvironmentSelection,
    pub wsl_available: bool,
}

pub fn preview_enabled() -> bool {
    cfg!(windows)
        && (crate::relay_delivery::active() || std::env::var_os("CC_SWITCH_ENVIRONMENTS_PREVIEW").as_deref()
            == Some(std::ffi::OsStr::new("1")))
}

/// Global entry points must not infer an execution target from legacy settings.
pub(crate) fn require_legacy_runtime(operation: &str) -> Result<(), AppError> {
    if preview_enabled() {
        return Err(AppError::Message(format!(
            "双环境预览中暂不支持{operation}，请使用明确指定环境的入口"
        )));
    }
    Ok(())
}

pub(crate) fn legacy_bindings(
    db: &crate::database::Database,
) -> Result<Vec<LegacyBinding>, AppError> {
    let settings = crate::settings::get_settings();
    [
        (
            EnvironmentTool::Claude,
            crate::config::get_claude_config_dir(),
            settings.current_provider_claude,
        ),
        (
            EnvironmentTool::Codex,
            crate::codex_config::get_codex_config_dir(),
            settings.current_provider_codex,
        ),
    ]
    .into_iter()
    .map(|(tool, path, pointer)| {
        // Read only; unlike the legacy effective-current helper this does not
        // repair settings or change is_current during a view operation.
        let pointer = match pointer {
            Some(id) if db.provider_exists(&id, &tool.app_type())? => Some(id),
            _ => db.get_current_provider(&tool.app_type())?,
        };
        plan_legacy_binding(tool, path, pointer)
    })
    .collect()
}

pub fn availability(db: &crate::database::Database) -> Result<EnvironmentAvailability, AppError> {
    if !preview_enabled() {
        return Ok(EnvironmentAvailability {
            enabled: false,
            initial: EnvironmentSelection::Windows,
            wsl_available: false,
        });
    }
    let bindings = legacy_bindings(db)?;
    let has_wsl = bindings
        .iter()
        .any(|b| matches!(b.environment, EnvironmentId::Wsl { .. }));
    Ok(EnvironmentAvailability {
        enabled: true,
        initial: if has_wsl {
            EnvironmentSelection::Wsl
        } else {
            EnvironmentSelection::Windows
        },
        wsl_available: has_wsl,
    })
}

pub(crate) fn resolve(
    selection: EnvironmentSelection,
    bindings: &[LegacyBinding],
) -> Result<EnvironmentContext, AppError> {
    if !preview_enabled() {
        return Err(AppError::Message("双环境集成预览尚未启用".into()));
    }
    let host = crate::config::get_home_dir();
    let state = crate::config::get_default_app_config_dir();
    let context = match selection {
        EnvironmentSelection::Windows => {
            let directory = |tool, default: &str| {
                bindings
                    .iter()
                    .find(|b| b.tool == tool && b.environment == EnvironmentId::Windows)
                    .map(|b| b.directory.clone())
                    .unwrap_or_else(|| host.join(default))
            };
            EnvironmentContext::new(
                EnvironmentId::Windows,
                host.clone(),
                directory(EnvironmentTool::Claude, ".claude"),
                directory(EnvironmentTool::Codex, ".codex"),
                state,
            )?
        }
        EnvironmentSelection::Wsl => {
            let first = bindings
                .iter()
                .find(|b| matches!(b.environment, EnvironmentId::Wsl { .. }))
                .ok_or_else(|| AppError::Message("尚未绑定 WSL 配置目录".into()))?;
            if bindings.iter().any(|b| {
                matches!(b.environment, EnvironmentId::Wsl { .. })
                    && b.environment.storage_key() != first.environment.storage_key()
            }) {
                return Err(AppError::Message(
                    "原配置指向多个 WSL 目标，请先明确绑定同一发行版与用户".into(),
                ));
            }
            let location = wsl_location(&first.directory)?
                .ok_or_else(|| AppError::Message("WSL 绑定无效".into()))?;
            let directory = |tool, default: &str| {
                bindings
                    .iter()
                    .find(|b| {
                        b.tool == tool
                            && b.environment.storage_key() == first.environment.storage_key()
                    })
                    .map(|b| b.directory.clone())
                    .unwrap_or_else(|| location.home.join(default))
            };
            EnvironmentContext::new(
                first.environment.clone(),
                location.home.clone(),
                directory(EnvironmentTool::Claude, ".claude"),
                directory(EnvironmentTool::Codex, ".codex"),
                state,
            )?
        }
    };
    Ok(context)
}
