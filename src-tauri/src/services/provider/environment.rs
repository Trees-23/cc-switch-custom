//! The original supplier forms and projection engines with an explicit target.
//! Supplier-library changes and client writes share the original pending engine.
//! No process-global directory or legacy current-provider flag is changed.

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
#[cfg(test)]
use serde_json::Value;

use crate::app_config::AppType;
use crate::database::Database;
use crate::error::AppError;
use crate::execution_environment::{EnvironmentContext, EnvironmentTool, EnvironmentWrite};
use crate::live::engine::{read_current, LiveFile};
use crate::live::patch::{json, WholeFile};
use crate::live::project::claude::{direct_patch, project_onto, ClaudeProjection};
use crate::mode::operation::FileChange;
use crate::mode::state::PendingTarget;
use crate::provider::Provider;

use super::{
    claude_editor, codex_direct, codex_editor, EditorSave, EditorView, ProviderMutationResult,
};

mod auth;
pub(crate) use auth::pending as pending_claude_auth;
mod operations;
pub(crate) use operations::TerminalInput;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Library {
    version: u32,
    providers: IndexMap<String, Provider>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderSnapshot {
    pub providers: IndexMap<String, Provider>,
    pub current_provider_id: String,
}

pub(crate) struct EnvironmentProviders<'a> {
    pub context: &'a EnvironmentContext,
    pub tool: EnvironmentTool,
    pub db: &'a Database,
    /// Set only when the old directory belongs to this precise target.
    pub legacy_current: Option<String>,
    /// An attached legacy proxy must be explicitly migrated before direct writes.
    pub legacy_proxy_attached: bool,
}

impl EnvironmentTool {
    pub(crate) fn app_type(self) -> AppType {
        match self {
            Self::Claude => AppType::Claude,
            Self::Codex => AppType::Codex,
        }
    }
}

impl EnvironmentProviders<'_> {
    fn library_path(&self) -> std::path::PathBuf {
        self.context
            .device_store()
            .file(&format!("{}-providers.json", self.tool.as_str()))
    }

    fn library(&self) -> Result<(Library, bool), AppError> {
        match read_current(&self.library_path())? {
            Some(bytes) => {
                let library: Library = serde_json::from_slice(&bytes).map_err(|_| {
                    AppError::Message("该环境供应商库损坏，已停止操作，请恢复备份".into())
                })?;
                if library.version != 1
                    || library.providers.iter().any(|(id, p)| {
                        id != &p.id || id.trim().is_empty() || p.name.trim().is_empty()
                    })
                {
                    return Err(AppError::Message("该环境供应商库版本或记录无效".into()));
                }
                Ok((library, true))
            }
            None => Ok((
                Library {
                    version: 1,
                    providers: self.db.get_all_providers(&self.tool.app_type())?,
                },
                false,
            )),
        }
    }

    fn current(
        &self,
        write: &EnvironmentWrite<'_>,
        library: &Library,
        saved: bool,
    ) -> Result<Option<String>, AppError> {
        let current = write
            .current_provider()?
            .or_else(|| (!saved).then(|| self.legacy_current.clone()).flatten());
        if current
            .as_ref()
            .is_some_and(|id| !library.providers.contains_key(id))
        {
            return Err(AppError::Message(
                "当前环境引用的供应商不存在，请恢复供应商库".into(),
            ));
        }
        Ok(current)
    }

    pub(crate) fn require_direct(&self) -> Result<(), AppError> {
        if self.legacy_proxy_attached {
            return Err(AppError::Message(
                "该环境仍由原路由或聚合接管，请先在原模式中退出接管，再操作双环境配置".into(),
            ));
        }
        Ok(())
    }

    fn require_compatible(&self, provider: &Provider) -> Result<(), AppError> {
        if provider.id.trim().is_empty() || provider.name.trim().is_empty() {
            return Err(AppError::Message("供应商标识和名称不能为空".into()));
        }
        // OAuth which requires a local request router is a separate mode.
        if provider.uses_proxy_injected_oauth() {
            return Err(AppError::Message(
                "此供应商依赖本地路由，当前双环境直连模式未执行切换".into(),
            ));
        }
        Ok(())
    }

    pub fn snapshot(&self) -> Result<ProviderSnapshot, AppError> {
        let write = EnvironmentWrite::inspect(self.context, self.tool)?;
        let (library, saved) = self.library()?;
        let current = self.current(&write, &library, saved)?.unwrap_or_default();
        Ok(ProviderSnapshot {
            providers: library.providers,
            current_provider_id: current,
        })
    }

    fn claude_file(&self) -> LiveFile {
        let directory = self.context.directory(EnvironmentTool::Claude);
        let standard = directory.join("settings.json");
        let legacy = directory.join("claude.json");
        LiveFile::private(if !standard.exists() && legacy.exists() {
            legacy
        } else {
            standard
        })
    }

    #[cfg(test)]
    pub fn switch(&self, id: &str) -> Result<super::SwitchResult, AppError> {
        self.switch_with_auth(id, &codex_direct::Prepared::default())
    }

    pub(crate) fn switch_with_auth(
        &self,
        id: &str,
        auth: &codex_direct::Prepared,
    ) -> Result<super::SwitchResult, AppError> {
        self.switch_with_expectation(id, auth, None)
    }

    pub(crate) fn switch_with_expectation(
        &self,
        id: &str,
        auth: &codex_direct::Prepared,
        expected: Option<&ProviderSnapshot>,
    ) -> Result<super::SwitchResult, AppError> {
        self.require_direct()?;
        let write = EnvironmentWrite::begin(self.context, self.tool)?;
        let (library, saved) = self.library()?;
        let current = self.current(&write, &library, saved)?;
        if let Some(expected) = expected {
            if current.as_deref().unwrap_or_default() != expected.current_provider_id
                || serde_json::to_value(library.providers.get(id)).ok()
                    != serde_json::to_value(expected.providers.get(id)).ok()
            {
                return Err(AppError::Message("配置已变化，请刷新后重试".into()));
            }
        }
        self.recover_claude_auth(&write, &library, current.as_deref())?;
        let previous = current.as_ref().and_then(|id| library.providers.get(id));
        let provider = library
            .providers
            .get(id)
            .ok_or_else(|| AppError::Message("该环境中不存在此供应商".into()))?;
        self.require_compatible(provider)?;
        if let Some(previous) = previous {
            self.require_compatible(previous)?;
        }
        if self.tool == EnvironmentTool::Codex {
            auth.validate_environment(self.context, previous, Some(provider))?;
        }
        self.with_claude_auth(&write, Some(provider), || {
            self.publish(&write, &library, previous, Some(provider), None, true, auth)
        })?;
        Ok(super::SwitchResult {
            warnings: vec!["environment_restart_required".into()],
            ..Default::default()
        })
    }

    /// Save the original editor's changes through its original three-way diff.
    /// The library is an environment-owned snapshot of the shared legacy seed;
    /// saving here never mutates the seed or the other environment's records.
    #[cfg(test)]
    pub fn save(
        &self,
        provider: Provider,
        editor: Option<EditorSave>,
        adding: bool,
    ) -> Result<ProviderMutationResult, AppError> {
        self.save_with_auth(provider, editor, adding, &codex_direct::Prepared::default())
    }

    pub(crate) fn save_with_auth(
        &self,
        mut provider: Provider,
        editor: Option<EditorSave>,
        adding: bool,
        auth: &codex_direct::Prepared,
    ) -> Result<ProviderMutationResult, AppError> {
        self.require_direct()?;
        let write = EnvironmentWrite::begin(self.context, self.tool)?;
        let (mut library, saved) = self.library()?;
        let current = self.current(&write, &library, saved)?;
        self.recover_claude_auth(&write, &library, current.as_deref())?;
        let existing = library.providers.get(&provider.id).cloned();
        if adding == existing.is_some() {
            return Err(AppError::Message(
                if adding {
                    "该环境中供应商标识已存在"
                } else {
                    "该环境中不存在此供应商"
                }
                .into(),
            ));
        }
        if let Some(existing) = &existing {
            super::official_account_cards::ensure_official_binding_unchanged(
                &self.tool.app_type(),
                Some(existing),
                &provider,
            )?;
        }
        self.require_compatible(&provider)?;
        let active = current.as_deref() == Some(provider.id.as_str());
        let first = adding && current.is_none();
        let previous = current
            .as_ref()
            .and_then(|id| library.providers.get(id))
            .cloned();
        if (active || first) && previous.is_some() {
            self.require_compatible(previous.as_ref().unwrap())?;
        }
        // An environment editor must carry its base; callers without it save
        // only row-owned fields, never project the full form into client files.
        let mut claude_plan = None;
        let mut codex_plan = None;
        if let Some(editor) = &editor {
            match self.tool {
                EnvironmentTool::Claude => {
                    let plan = claude_editor::plan_save(
                        existing.as_ref().map(|p| &p.settings_config),
                        &provider.settings_config,
                        &editor.base,
                    )?;
                    provider.settings_config = plan.row_settings.clone();
                    claude_plan = Some(plan);
                }
                EnvironmentTool::Codex => {
                    let origin = codex_editor::Origin::row(
                        existing
                            .as_ref()
                            .map(|p| &p.settings_config)
                            .or(editor.draft.as_ref())
                            .unwrap_or(&editor.base),
                    )?;
                    let plan = codex_editor::plan_save(
                        existing.as_ref().map(|p| &p.settings_config),
                        &provider.settings_config,
                        &editor.base,
                        &origin,
                        codex_direct::is_official(&provider),
                        provider.uses_proxy_injected_oauth(),
                        editor.on_conflict,
                    )?;
                    provider.settings_config = plan.row_settings.clone();
                    codex_plan = Some(plan);
                }
            }
        }
        super::ProviderService::normalize_provider_if_claude(&self.tool.app_type(), &mut provider);
        super::ProviderService::validate_provider_settings(&self.tool.app_type(), &provider)?;
        library
            .providers
            .insert(provider.id.clone(), provider.clone());
        let library_patch = WholeFile::Write(crate::config::sorted_json_bytes(
            &serde_json::to_value(&library).map_err(|e| AppError::Message(e.to_string()))?,
        )?);
        let extra = FileChange {
            file: LiveFile::private(self.library_path()),
            patch: &library_patch,
        };
        let target = (active || first).then_some(&provider);
        if self.tool == EnvironmentTool::Codex && target.is_some() {
            auth.validate_environment(self.context, previous.as_ref(), target)?;
        }
        let pointer = PendingTarget::pointer(if first {
            Some(provider.id.clone())
        } else {
            current.clone()
        });
        let changed = self.with_claude_auth(&write, target, || {
            Ok(match self.tool {
                EnvironmentTool::Claude => {
                    let key_patch = if let Some(plan) = &claude_plan {
                        let patch = claude_editor::environment_patch(
                            plan,
                            editor.as_ref().unwrap().on_conflict,
                            previous.as_ref(),
                            target,
                        );
                        write
                            .run(
                                &[
                                    FileChange {
                                        file: self.claude_file(),
                                        patch: &patch,
                                    },
                                    extra,
                                ],
                                pointer,
                            )?
                            .changed
                    } else if let Some(target) = target {
                        let prev = previous
                            .as_ref()
                            .map(|p| ClaudeProjection::of(&p.settings_config));
                        let mut patch = direct_patch(
                            prev.as_ref(),
                            &ClaudeProjection::of(&target.settings_config),
                        );
                        super::claude_official::strip_from_patch(&mut patch);
                        write
                            .run(
                                &[
                                    FileChange {
                                        file: self.claude_file(),
                                        patch: &patch,
                                    },
                                    extra,
                                ],
                                pointer,
                            )?
                            .changed
                    } else {
                        write.run(&[extra], pointer)?.changed
                    };
                    key_patch
                }
                EnvironmentTool::Codex => {
                    if let Some(target) = target {
                        let owner = previous
                            .as_ref()
                            .map_or(codex_direct::Owner::None, codex_direct::Owner::Provider);
                        let planned = codex_direct::plan_in_environment_with_auth(
                            self.db,
                            &owner,
                            &codex_direct::Target::Direct(Some(target)),
                            &library.providers,
                            auth,
                        )?;
                        codex_direct::run_in_environment_with_auth(
                            self.db,
                            planned,
                            auth,
                            pointer,
                            codex_plan.as_ref().map(|p| &p.edits),
                            self.context,
                            &write,
                            &[extra],
                        )?
                        .changed
                    } else if let Some(plan) = &codex_plan {
                        if plan.edits.is_empty() {
                            write.run(&[extra], pointer)?.changed
                        } else {
                            write
                                .run(
                                    &[
                                        FileChange {
                                            file: LiveFile::private(
                                                self.context
                                                    .directory(self.tool)
                                                    .join("config.toml"),
                                            ),
                                            patch: &plan.edits,
                                        },
                                        extra,
                                    ],
                                    pointer,
                                )?
                                .changed
                        }
                    } else {
                        write.run(&[extra], pointer)?.changed
                    }
                }
            })
        })?;
        Ok(ProviderMutationResult {
            client_config_changed: changed
                .iter()
                .any(|path| path.parent() == Some(self.context.directory(self.tool))),
        })
    }

    fn publish(
        &self,
        write: &EnvironmentWrite<'_>,
        library: &Library,
        previous: Option<&Provider>,
        target: Option<&Provider>,
        edits: Option<&super::editor_toml::TomlEdits>,
        set_pointer: bool,
        auth: &codex_direct::Prepared,
    ) -> Result<(), AppError> {
        let bytes = serde_json::to_vec(library).map_err(|e| AppError::Message(e.to_string()))?;
        let library_patch = WholeFile::Write(bytes);
        let extra = FileChange {
            file: LiveFile::private(self.library_path()),
            patch: &library_patch,
        };
        let pointer =
            PendingTarget::pointer(set_pointer.then(|| target.expect("switch target").id.clone()));
        match self.tool {
            EnvironmentTool::Claude => {
                let prev = previous.map(|p| ClaudeProjection::of(&p.settings_config));
                let mut patch = direct_patch(
                    prev.as_ref(),
                    &ClaudeProjection::of(&target.expect("target").settings_config),
                );
                super::claude_official::strip_from_patch(&mut patch);
                write.run(
                    &[
                        FileChange {
                            file: self.claude_file(),
                            patch: &patch,
                        },
                        extra,
                    ],
                    pointer,
                )?;
            }
            EnvironmentTool::Codex => {
                let owner =
                    previous.map_or(codex_direct::Owner::None, codex_direct::Owner::Provider);
                let planned = codex_direct::plan_in_environment_with_auth(
                    self.db,
                    &owner,
                    &codex_direct::Target::Direct(target),
                    &library.providers,
                    auth,
                )?;
                codex_direct::run_in_environment_with_auth(
                    self.db,
                    planned,
                    auth,
                    pointer,
                    edits,
                    self.context,
                    write,
                    &[extra],
                )?;
            }
        }
        Ok(())
    }

    pub fn update_sort_order(
        &self,
        updates: Vec<super::ProviderSortUpdate>,
    ) -> Result<bool, AppError> {
        self.require_direct()?;
        let write = EnvironmentWrite::begin(self.context, self.tool)?;
        let (mut library, saved) = self.library()?;
        let current = self.current(&write, &library, saved)?;
        let mut seen = std::collections::HashSet::new();
        for update in &updates {
            if !seen.insert(&update.id) || !library.providers.contains_key(&update.id) {
                return Err(AppError::Message("排序包含重复或不存在的环境供应商".into()));
            }
        }
        let mut changed = false;
        for update in updates {
            let provider = library
                .providers
                .get_mut(&update.id)
                .expect("validated provider");
            changed |= provider.sort_index != Some(update.sort_index);
            provider.sort_index = Some(update.sort_index);
        }
        if !changed {
            return Ok(false);
        }
        let patch = WholeFile::Write(
            serde_json::to_vec(&library).map_err(|e| AppError::Message(e.to_string()))?,
        );
        write.run(
            &[FileChange {
                file: LiveFile::private(self.library_path()),
                patch: &patch,
            }],
            PendingTarget::pointer(current),
        )?;
        Ok(true)
    }

    pub fn delete(&self, id: &str) -> Result<(), AppError> {
        self.require_direct()?;
        let write = EnvironmentWrite::begin(self.context, self.tool)?;
        let (mut library, saved) = self.library()?;
        let current = self.current(&write, &library, saved)?;
        if current.as_deref() == Some(id) {
            return Err(AppError::Message(
                "请先切换到其他供应商，再删除当前配置".into(),
            ));
        }
        if library.providers.shift_remove(id).is_none() {
            return Err(AppError::Message("该环境中不存在此供应商".into()));
        }
        let patch = WholeFile::Write(
            serde_json::to_vec(&library).map_err(|e| AppError::Message(e.to_string()))?,
        );
        write.run(
            &[FileChange {
                file: LiveFile::private(self.library_path()),
                patch: &patch,
            }],
            PendingTarget::pointer(current),
        )?;
        Ok(())
    }

    pub fn editor_view(&self, provider: &Provider) -> Result<EditorView, AppError> {
        self.require_direct()?;
        let write = EnvironmentWrite::inspect(self.context, self.tool)?;
        let (library, saved) = self.library()?;
        let current = self.current(&write, &library, saved)?;
        let previous = current.as_ref().and_then(|id| library.providers.get(id));
        match self.tool {
            EnvironmentTool::Claude => {
                let file = self.claude_file();
                let pre = read_current(&file.path)?;
                let (live, _) = json::parse(&file.path, pre.as_deref())?;
                let prev = previous.map(|p| ClaudeProjection::of(&p.settings_config));
                let settings = project_onto(
                    &file.path,
                    &live,
                    prev.as_ref(),
                    &ClaudeProjection::of(&provider.settings_config),
                )?;
                Ok(EditorView {
                    inactive: claude_editor::inactive_fields(&provider.settings_config, &settings),
                    settings,
                })
            }
            EnvironmentTool::Codex => codex_editor::view_in_environment(
                self.db,
                self.context,
                &write,
                previous,
                provider,
                &library.providers,
            ),
        }
    }
}

#[cfg(test)]
mod tests;
