use crate::execution_environment::{plan_legacy_binding, EnvironmentTool, LegacyBinding};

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
