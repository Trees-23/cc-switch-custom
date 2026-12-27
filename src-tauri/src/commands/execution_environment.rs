use crate::execution_environment::registry::{self, EnvironmentSelection};
use crate::execution_environment::{plan_legacy_binding, EnvironmentTool, LegacyBinding};

#[tauri::command]
pub async fn get_environment_claude_default_plan(
    state: tauri::State<'_, crate::store::AppState>,
    environment: EnvironmentSelection,
) -> Result<Option<crate::services::claude_account::AccountPlan>, String> {
    super::run_db_task(&state, move |state| {
        let bindings = registry::legacy_bindings(&state.db)?;
        let context = registry::resolve(environment, &bindings)?;
        crate::services::subscription::read_environment_claude_plan(&context)
            .map_err(crate::error::AppError::Message)
    })
    .await
}

#[tauri::command]
pub async fn get_environment_subscription_quota(
    state: tauri::State<'_, crate::store::AppState>,
    environment: EnvironmentSelection,
    tool: EnvironmentTool,
) -> Result<crate::services::subscription::SubscriptionQuota, String> {
    let context = super::run_db_task(&state, move |state| {
        let bindings = registry::legacy_bindings(&state.db)?;
        registry::resolve(environment, &bindings)
    })
    .await?;
    crate::services::subscription::get_environment_quota(&context, tool).await
}

#[tauri::command]
pub async fn get_environment_provider_mode(
    state: tauri::State<'_, crate::store::AppState>,
    environment: EnvironmentSelection,
    tool: EnvironmentTool,
) -> Result<serde_json::Value, String> {
    super::run_db_task(&state, move |state| with_environment(state, environment, tool, |source| {
        source.require_direct()?;
        let snapshot = source.snapshot()?;
        Ok(serde_json::json!({"mode":"direct", "attached":false, "routeProviderId":null, "directProviderId":if snapshot.current_provider_id.is_empty(){None}else{Some(snapshot.current_provider_id)}}))
    })).await
}

#[tauri::command]
pub async fn get_execution_environments(
    state: tauri::State<'_, crate::store::AppState>,
) -> Result<registry::EnvironmentAvailability, String> {
    super::run_db_task(&state, |state| registry::availability(&state.db)).await
}

pub(crate) fn with_environment<T>(
    state: &crate::store::AppState,
    environment: EnvironmentSelection,
    tool: EnvironmentTool,
    action: impl FnOnce(
        &crate::services::provider::environment::EnvironmentProviders<'_>,
    ) -> Result<T, crate::error::AppError>,
) -> Result<T, crate::error::AppError> {
    let bindings = registry::legacy_bindings(&state.db)?;
    let context = registry::resolve(environment, &bindings)?;
    let binding = bindings
        .iter()
        .find(|b| b.tool == tool && b.environment.storage_key() == context.id().storage_key());
    let mode = crate::mode::current::mode_state(&tool.app_type());
    let source = crate::services::provider::environment::EnvironmentProviders {
        context: &context,
        tool,
        db: &state.db,
        legacy_current: binding.and_then(|b| b.provider_id.clone()),
        legacy_proxy_attached: binding.is_some() && (mode.attached || mode.is_proxy()),
    };
    action(&source)
}

#[tauri::command]
pub async fn get_environment_providers(
    state: tauri::State<'_, crate::store::AppState>,
    environment: EnvironmentSelection,
    tool: EnvironmentTool,
) -> Result<crate::services::provider::environment::ProviderSnapshot, String> {
    super::run_db_task(&state, move |state| {
        with_environment(state, environment, tool, |source| source.snapshot())
    })
    .await
}

#[tauri::command]
pub async fn switch_environment_provider(
    state: tauri::State<'_, crate::store::AppState>,
    environment: EnvironmentSelection,
    tool: EnvironmentTool,
    id: String,
) -> Result<crate::services::SwitchResult, String> {
    super::run_db_task(&state, move |state| {
        with_environment(state, environment, tool, |source| source.switch(&id))
    })
    .await
}

#[tauri::command]
pub async fn save_environment_provider(
    state: tauri::State<'_, crate::store::AppState>,
    environment: EnvironmentSelection,
    tool: EnvironmentTool,
    provider: crate::provider::Provider,
    editor: Option<crate::services::provider::EditorSave>,
    adding: bool,
) -> Result<crate::services::provider::ProviderMutationResult, String> {
    super::run_db_task(&state, move |state| {
        with_environment(state, environment, tool, |source| {
            source.save(provider, editor, adding)
        })
    })
    .await
}

#[tauri::command]
pub async fn update_environment_providers_sort_order(
    state: tauri::State<'_, crate::store::AppState>,
    environment: EnvironmentSelection,
    tool: EnvironmentTool,
    updates: Vec<crate::services::provider::ProviderSortUpdate>,
) -> Result<bool, String> {
    super::run_db_task(&state, move |state| {
        with_environment(state, environment, tool, |source| {
            source.update_sort_order(updates)
        })
    })
    .await
}

#[tauri::command]
pub async fn delete_environment_provider(
    state: tauri::State<'_, crate::store::AppState>,
    environment: EnvironmentSelection,
    tool: EnvironmentTool,
    id: String,
) -> Result<bool, String> {
    super::run_db_task(&state, move |state| {
        with_environment(state, environment, tool, |source| {
            source.delete(&id).map(|()| true)
        })
    })
    .await
}

#[tauri::command]
pub async fn get_environment_provider_editor_view(
    state: tauri::State<'_, crate::store::AppState>,
    environment: EnvironmentSelection,
    tool: EnvironmentTool,
    settings: serde_json::Value,
    category: Option<String>,
    meta: Option<crate::provider::ProviderMeta>,
    provider_id: Option<String>,
) -> Result<crate::services::provider::EditorView, String> {
    super::run_db_task(&state, move |state| {
        with_environment(state, environment, tool, |source| {
            let snapshot = source.snapshot()?;
            let mut provider = crate::provider::Provider::with_id(
                provider_id.clone().unwrap_or_default(),
                String::new(),
                settings,
                None,
            );
            provider.category = provider_id
                .as_ref()
                .and_then(|id| snapshot.providers.get(id))
                .and_then(|p| p.category.clone())
                .or(category);
            provider.meta = meta;
            source.editor_view(&provider)
        })
    })
    .await
}

/// Shared supplier-library references only. Listing does not import anything
/// into an island or claim a supplier is active in a selected environment.
#[tauri::command]
pub async fn get_execution_environment_provider_catalog(
    state: tauri::State<'_, crate::store::AppState>,
) -> Result<Vec<crate::execution_environment::ProviderCatalogEntry>, String> {
    super::run_db_task(&state, |state| {
        let mut entries = Vec::new();
        for (tool, app) in [
            (EnvironmentTool::Claude, crate::app_config::AppType::Claude),
            (EnvironmentTool::Codex, crate::app_config::AppType::Codex),
        ] {
            for provider in state.db.get_all_providers(&app)?.values() {
                entries.push(crate::execution_environment::ProviderCatalogEntry::of(
                    tool, provider,
                )?);
            }
        }
        Ok::<_, crate::error::AppError>(entries)
    })
    .await
}

/// Read-only migration preview. In particular, the current installation may
/// already point at WSL; do not assume those pointers belong to Windows.
/// No credentials or full supplier configurations cross this endpoint.
#[tauri::command]
pub fn get_execution_environment_legacy_plan() -> Result<Vec<LegacyBinding>, String> {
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
        plan_legacy_binding(tool, path, pointer).map_err(|error| error.to_string())
    })
    .collect()
}
