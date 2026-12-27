//! Read/import operations use the same target lock and pending transaction as switching.
use super::*;
use crate::live::engine::digest;
use crate::live::patch::{Guarded, LivePatch};
use serde_json::Value;

pub(crate) struct CapturedLive {
    pub settings: Value,
    files: Vec<(LiveFile, Option<Vec<u8>>)>,
}

pub(crate) struct TerminalInput {
    pub context: EnvironmentContext,
    pub tool: EnvironmentTool,
    pub provider: Provider,
    pub current: bool,
    pub live: Value,
    pub claude_drops: super::super::SwitchDrops,
}

impl EnvironmentProviders<'_> {
    pub(crate) fn recover_pending(&self) -> Result<(), AppError> {
        self.require_direct()?;
        let write = match EnvironmentWrite::begin(self.context, self.tool) {
            Err(AppError::Localized {
                key: "live.recovered_before_write",
                ..
            }) => EnvironmentWrite::begin(self.context, self.tool)?,
            result => result?,
        };
        let (library, saved) = self.library()?;
        let current = self.current(&write, &library, saved)?;
        self.recover_claude_auth(&write, &library, current.as_deref())
    }

    pub(crate) fn codex_auth_input(
        &self,
        id: Option<&str>,
        draft: Option<&Provider>,
        adding: bool,
    ) -> Result<Option<(EnvironmentContext, Option<Provider>, Option<Provider>)>, AppError> {
        if self.tool != EnvironmentTool::Codex {
            return Ok(None);
        }
        self.require_direct()?;
        let write = EnvironmentWrite::begin(self.context, self.tool)?;
        let (library, saved) = self.library()?;
        let current = self.current(&write, &library, saved)?;
        let previous = current
            .as_ref()
            .and_then(|id| library.providers.get(id))
            .cloned();
        let target = match (id, draft) {
            (Some(id), _) => library
                .providers
                .get(id)
                .cloned()
                .ok_or_else(|| AppError::Message("该环境中不存在此供应商".into()))?,
            (_, Some(draft))
                if current.as_deref() == Some(draft.id.as_str())
                    || (adding && current.is_none()) =>
            {
                draft.clone()
            }
            _ => return Ok(None),
        };
        self.require_compatible(&target)?;
        super::super::ProviderService::validate_provider_settings(&self.tool.app_type(), &target)?;
        Ok(Some((self.context.clone(), previous, Some(target))))
    }

    pub(crate) fn terminal_input(&self, id: &str) -> Result<TerminalInput, AppError> {
        self.require_direct()?;
        let read = EnvironmentWrite::inspect(self.context, self.tool)?;
        let (library, saved) = self.library()?;
        let current = self.current(&read, &library, saved)?;
        let provider = library
            .providers
            .get(id)
            .ok_or_else(|| AppError::Message("该环境中不存在此供应商".into()))?
            .clone();
        self.require_compatible(&provider)?;
        if super::super::claude_official::bound_account(&provider).is_some()
            && current.as_deref() != Some(id)
        {
            return Err(AppError::Message(
                "请先在此环境使用该官方配置，再打开终端".into(),
            ));
        }
        let live = self.capture_live(&read)?.settings;
        let claude_drops = if self.tool == EnvironmentTool::Claude {
            let previous = current
                .as_ref()
                .and_then(|id| library.providers.get(id))
                .map(|row| ClaudeProjection::of(&row.settings_config));
            let projected = project_onto(
                &self.claude_file().path,
                &live,
                previous.as_ref(),
                &ClaudeProjection::of(&provider.settings_config),
            )?;
            super::super::claude_drops_between(&live, &projected)
        } else {
            Default::default()
        };
        Ok(TerminalInput {
            context: self.context.clone(),
            tool: self.tool,
            provider,
            current: current.as_deref() == Some(id),
            live,
            claude_drops,
        })
    }

    fn capture_live(&self, read: &EnvironmentWrite<'_>) -> Result<CapturedLive, AppError> {
        self.require_direct()?;
        let paths = match self.tool {
            EnvironmentTool::Claude => vec![self.claude_file()],
            EnvironmentTool::Codex => ["auth.json", "config.toml"]
                .iter()
                .map(|name| LiveFile::private(self.context.directory(self.tool).join(name)))
                .collect(),
        };
        let mut files = Vec::new();
        for file in paths {
            read.validate_file(&file.path)?;
            let bytes = read_current(&file.path)?;
            files.push((file, bytes));
        }
        if files.iter().all(|(_, bytes)| bytes.is_none()) {
            return Err(AppError::Message("所选环境尚无客户端配置".into()));
        }
        let settings = match self.tool {
            EnvironmentTool::Claude => {
                let (file, bytes) = &files[0];
                json::parse(&file.path, bytes.as_deref())?.0
            }
            EnvironmentTool::Codex => {
                let (file, bytes) = &files[0];
                let auth = json::parse(&file.path, bytes.as_deref())?.0;
                let config = files[1].1.as_deref().unwrap_or_default();
                let config = std::str::from_utf8(config)
                    .map_err(|_| AppError::Message("Codex 配置不是 UTF-8".into()))?;
                config
                    .parse::<toml_edit::DocumentMut>()
                    .map_err(|_| AppError::Message("所选环境 Codex 配置无法解析".into()))?;
                serde_json::json!({"auth":auth,"config":config})
            }
        };
        Ok(CapturedLive { settings, files })
    }

    pub(crate) fn live_settings(&self) -> Result<Value, AppError> {
        let read = EnvironmentWrite::inspect(self.context, self.tool)?;
        Ok(self.capture_live(&read)?.settings)
    }

    /// The captured bytes are guarded again in the transaction. Importing
    /// records a matching pointer without rewriting the external client's files.
    pub(crate) fn import_live(&self) -> Result<bool, AppError> {
        self.require_direct()?;
        let write = EnvironmentWrite::begin(self.context, self.tool)?;
        let (mut library, _) = self.library()?;
        if library
            .providers
            .values()
            .any(|p| !p.has_official_category())
        {
            return Ok(false);
        }
        let live = self.capture_live(&write)?;
        let mut settings = live.settings;
        let mut official = false;
        if self.tool == EnvironmentTool::Codex {
            let text = settings["config"].as_str().unwrap_or_default();
            if crate::codex_config::codex_config_has_official_proxy_route(text)
                || text.contains("CC_SWITCH_PROXY")
            {
                return Err(AppError::Message("不能导入旧路由接管的配置".into()));
            }
            official = settings["auth"].get("tokens").is_some();
            if official {
                settings["auth"] = serde_json::json!({});
            }
        } else {
            let _ = super::super::normalize_claude_models_in_value(&mut settings);
            if settings["env"].as_object().is_some_and(|env| {
                env.values()
                    .any(|v| v.as_str().is_some_and(|s| s.contains("CC_SWITCH_PROXY")))
            }) {
                return Err(AppError::Message("不能导入旧路由接管的配置".into()));
            }
        }
        let id = if library.providers.contains_key("default") {
            format!("default-{}", uuid::Uuid::new_v4())
        } else {
            "default".into()
        };
        let mut provider = Provider::with_id(id.clone(), "默认配置".into(), settings, None);
        if official {
            provider.category = Some("official".into());
        }
        super::super::ProviderService::validate_provider_settings(
            &self.tool.app_type(),
            &provider,
        )?;
        library.providers.insert(id.clone(), provider);
        let patch = WholeFile::Write(
            serde_json::to_vec(&library).map_err(|e| AppError::Message(e.to_string()))?,
        );
        let guards: Vec<_> = live
            .files
            .into_iter()
            .map(|(file, bytes)| {
                let guard = Guarded {
                    expected_pre: digest(bytes.as_deref()),
                    then: bytes.map_or(WholeFile::Delete, WholeFile::Write),
                };
                (file, guard)
            })
            .collect();
        let mut changes: Vec<_> = guards
            .iter()
            .map(|(file, patch)| FileChange {
                file: file.clone(),
                patch: patch as &dyn LivePatch,
            })
            .collect();
        changes.push(FileChange {
            file: LiveFile::private(self.library_path()),
            patch: &patch,
        });
        write.run(&changes, PendingTarget::pointer(Some(id)))?;
        Ok(true)
    }
}
