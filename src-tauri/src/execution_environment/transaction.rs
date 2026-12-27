//! Scoped adapter around the original pending / backup / conflict engine.
//! This is infrastructure, not a replacement provider/auth implementation.

use crate::error::AppError;
use crate::live::engine::{lock_app_for_store, AppWriteGuard, DeviceStore};
use crate::mode::operation::{self, FileChange, OperationReport, RecoveryOutcome};
use crate::mode::state::{self, PendingTarget};

use super::{EnvironmentContext, EnvironmentTool};

const POINTER: &str = "environmentProviderId";

pub struct EnvironmentWrite<'a> {
    context: &'a EnvironmentContext,
    tool: EnvironmentTool,
    store: DeviceStore,
    guard: AppWriteGuard,
}

impl<'a> EnvironmentWrite<'a> {
    pub(crate) fn inspect(
        context: &'a EnvironmentContext,
        tool: EnvironmentTool,
    ) -> Result<Self, AppError> {
        context.check_ownership()?;
        let write = Self {
            context,
            tool,
            store: context.device_store(),
            guard: lock_app_for_store(&context.device_store(), tool.as_str()),
        };
        write.validate_state()?;
        write.validate_pending()?;
        if state::pending(&write.store, tool.as_str())?.is_some() {
            return Err(AppError::Message(
                "该环境有未完成的配置操作，请重试原操作以完成恢复".into(),
            ));
        }
        if tool == EnvironmentTool::Claude
            && crate::services::provider::environment::pending_claude_auth(context)?
        {
            return Err(AppError::Message(
                "该环境有未完成的官方登录操作，请重试原操作以恢复".into(),
            ));
        }
        Ok(write)
    }

    pub(crate) fn store(&self) -> &DeviceStore {
        &self.store
    }

    pub fn begin(context: &'a EnvironmentContext, tool: EnvironmentTool) -> Result<Self, AppError> {
        context.check_ownership()?;
        let write = Self {
            context,
            tool,
            store: context.device_store(),
            guard: lock_app_for_store(&context.device_store(), tool.as_str()),
        };
        write.validate_state()?;
        write.validate_pending()?;
        operation::recover_before_write(&write.store, &write.guard, &|target| {
            write.commit(target)
        })?;
        Ok(write)
    }

    /// Read under the same lock used for writes. There is deliberately no
    /// fallback to the other environment or the legacy DB is_current flag.
    pub fn current_provider(&self) -> Result<Option<String>, AppError> {
        self.validate_state()?;
        let live = state::load(&self.store)?;
        let Some(value) = live
            .apps
            .get(self.guard.app())
            .and_then(|app| app.extra.get(POINTER))
        else {
            return Ok(None);
        };
        let value = value
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| AppError::Message("环境供应商指针无效".into()))?;
        Ok(Some(value.to_owned()))
    }

    /// Callers build patches after begin() and pointer reads. Only this tool's
    /// direct children can participate; auth/catalog policy stays with the
    /// existing provider service. No public Tauri write endpoint exposes this.
    pub fn run(
        &self,
        changes: &[FileChange<'_>],
        target: PendingTarget,
    ) -> Result<OperationReport, AppError> {
        self.context.check_ownership()?;
        self.validate_pending()?;
        if changes.is_empty() && target.pointer.is_some() {
            return Err(AppError::Message(
                "不能只改环境指针而不验证客户端文件".into(),
            ));
        }
        for change in changes {
            self.validate_file(&change.file.path)?;
        }
        self.validate_target(&target)?;
        operation::run(
            &self.store,
            &self.guard,
            state::op::SWITCH,
            changes,
            target,
            &|target| self.commit(target),
        )
    }

    pub fn recover(&self) -> Result<Option<RecoveryOutcome>, AppError> {
        self.validate_pending()?;
        operation::recover(&self.store, &self.guard, &|target| self.commit(target))
    }

    pub(crate) fn validate_file(&self, path: &std::path::Path) -> Result<(), AppError> {
        let parent = path
            .parent()
            .ok_or_else(|| AppError::Message("环境文件路径无效".into()))?;
        let directory = super::canonical_existing_ancestor(self.context.directory(self.tool))?;
        let resolved_parent = super::canonical_existing_ancestor(parent)?;
        // An existing file may itself be a symlink/junction even when its
        // parent belongs to this environment.
        let resolved_file = super::canonical_existing_ancestor(path)?;
        let local_directory = super::canonical_existing_ancestor(
            self.store.state_path().parent().expect("state directory"),
        )?;
        let name = path.file_name().and_then(|name| name.to_str());
        let library = format!("{}-providers.json", self.tool.as_str());
        let permitted_local = name == Some(library.as_str())
            || self.tool == EnvironmentTool::Codex
                && matches!(
                    name,
                    Some("codex-login-stash.json" | "codex-managed-oauth-live-auth.json")
                );
        let permitted_temp = name.is_some_and(|name| name.contains(".tmp."))
            && name.is_some_and(|name| {
                name.contains(&library)
                    || self.tool == EnvironmentTool::Codex
                        && (name.contains("codex-login-stash.json")
                            || name.contains("codex-managed-oauth-live-auth.json"))
            });
        if (permitted_local || permitted_temp)
            && super::path_key(&resolved_parent) == super::path_key(&local_directory)
            && resolved_file.parent().map(super::path_key)
                == Some(super::path_key(&local_directory))
            && !path
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            return Ok(());
        }
        if super::path_key(&directory) != super::path_key(&resolved_parent)
            || resolved_file.parent().map(super::path_key) != Some(super::path_key(&directory))
            || path
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            return Err(AppError::Message("写入文件不属于当前环境与工具".into()));
        }
        Ok(())
    }

    fn validate_target(&self, target: &PendingTarget) -> Result<(), AppError> {
        // Routing / stack support must be wired through its original service,
        // not accidentally mirrored into global flags by this new adapter.
        if target.state.is_some()
            || target.stack.is_some()
            || target.written.is_some()
            || !target.extra.is_empty()
            || target
                .pointer
                .as_ref()
                .is_some_and(|id| id.trim().is_empty())
        {
            return Err(AppError::Message("环境事务暂只接受明确的直连指针".into()));
        }
        Ok(())
    }

    fn validate_pending(&self) -> Result<(), AppError> {
        self.validate_state()?;
        if let Some(pending) = state::pending(&self.store, self.guard.app())? {
            self.validate_target(&pending.target)?;
            for file in &pending.files {
                self.validate_file(&file.path)?;
                if let Some(staged) = &file.staged {
                    self.validate_file(staged)?;
                }
            }
        }
        Ok(())
    }

    fn validate_state(&self) -> Result<(), AppError> {
        let path = self.store.state_path();
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(AppError::io(&path, error)),
        };
        let state: state::LiveState = serde_json::from_slice(&bytes)
            .map_err(|_| AppError::Message("环境状态文件损坏，已停止操作，请恢复备份".into()))?;
        if state.version != state::STATE_VERSION {
            return Err(AppError::Message("环境状态版本不兼容，已停止操作".into()));
        }
        Ok(())
    }

    fn commit(&self, target: &PendingTarget) -> Result<(), AppError> {
        self.validate_target(target)?;
        if let Some(id) = &target.pointer {
            state::update(&self.store, |live| {
                live.apps
                    .entry(self.guard.app().to_owned())
                    .or_default()
                    .extra
                    .insert(POINTER.into(), serde_json::Value::String(id.clone()));
            })?;
        }
        Ok(())
    }
}
