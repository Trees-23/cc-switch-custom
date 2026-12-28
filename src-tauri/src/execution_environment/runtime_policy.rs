//! The scoped runtime uses an explicit allowlist. A new upstream global writer
//! must be assessed before it can run under Windows/WSL mode.
pub(crate) fn command_allowed(command: &str, scoped: bool) -> bool {
    if !scoped {
        return true;
    }
    matches!(
        command,
        "get_execution_environment_legacy_plan"
            | "get_relay_delivery_status"
            | "set_auto_launch"
            | "add_provider_to_brimdeck"
            | "get_execution_environments"
            | "get_environment_providers"
            | "get_environment_subscription_quota"
            | "get_environment_claude_default_plan"
            | "get_environment_provider_mode"
            | "get_environment_claude_login_switch"
            | "get_environment_claude_account_quota"
            | "get_environment_codex_account_quota"
            | "get_codex_oauth_models"
            | "fetch_models_for_config"
            | "test_api_endpoints"
            | "query_environment_provider_usage"
            | "switch_environment_provider"
            | "save_environment_provider"
            | "delete_environment_provider"
            | "get_environment_provider_editor_view"
            | "update_environment_providers_sort_order"
            | "test_environment_usage_script"
            | "import_environment_default_config"
            | "read_environment_live_provider_settings"
            | "open_environment_provider_terminal"
            | "get_execution_environment_provider_catalog"
            | "get_settings"
            | "save_settings"
            | "get_init_error"
            | "get_migration_result"
            | "get_skills_migration_result"
            | "get_log_config"
            | "get_app_config_dir"
            | "get_tool_versions"
            | "get_tool_version"
            | "get_cli_installations"
            | "get_config_dirs"
            | "get_home_dir"
            | "get_app_version"
            | "get_proxy_status"
            | "auth_get_status"
            | "auth_start_login"
            | "auth_poll_for_account"
            | "auth_cancel_login"
            | "claude_account_submit_paste"
            | "get_unreadable_providers"
            | "get_universal_providers"
            | "get_custom_endpoints"
            | "get_installed_skills"
            | "get_missing_skills"
            | "get_skill_repos"
            | "get_mcp_servers"
            | "get_unreadable_mcp_servers"
            | "get_prompts"
            | "get_models_dev_sync_config"
            | "get_model_pricing"
            | "get_exchange_rates"
            | "get_usage_summary"
            | "get_usage_summary_by_app"
            | "get_daily_stats"
            | "get_provider_stats"
            | "get_model_stats"
            | "get_first_usage_date"
            | "get_session_usage_last_sync"
            | "get_session_usage_summary"
            | "get_interface_preferences"
            | "get_window_state"
            | "get_lightweight_mode"
            | "peek_pending_deeplink"
            | "ack_pending_deeplink"
            | "update_tray_menu"
            | "report_frontend_error"
            | "frontend_log"
            | "log_frontend_error"
    )
}

pub(crate) fn ui_settings_change_only(
    before: &crate::settings::AppSettings,
    after: &crate::settings::AppSettings,
) -> Result<bool, String> {
    let before = serde_json::to_value(before).map_err(|e| e.to_string())?;
    let after = serde_json::to_value(after).map_err(|e| e.to_string())?;
    let mut before = before.as_object().ok_or("设置格式错误")?.clone();
    let mut after = after.as_object().ok_or("设置格式错误")?.clone();
    for key in [
        "language",
        "theme",
        "showInTray",
        "minimizeToTrayOnClose",
        "launchOnStartup",
        "silentStartup",
        "useAppWindowControls",
        "showProviderSearch",
        "showProfileSwitcher",
        "nativeTrayMenu",
        "firstRunNoticeConfirmed",
        "onboardingTourSeen",
        "newLayoutNoticeConfirmed",
        "whatsNewSeenVersion",
        "usageConfirmed",
        "usageDisplay",
        "usageDashboardRefreshIntervalMs",
        "visibleApps",
        "appOrder",
        "lastApp",
        "activeApp",
        "sidebarCollapsed",
        "preferredTerminal",
        "windowState",
        "quotaDisplay",
        "quotaPaceDisplay",
        "officialQuotaManualOnly",
        "hiddenAuthSections",
        "authSectionOrder",
    ] {
        before.remove(key);
        after.remove(key);
    }
    Ok(before == after)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn environment_runtime_rejects_global_and_unknown_writers_but_keeps_legacy_mode() {
        for command in [
            "switch_provider",
            "upsert_mcp_server",
            "toggle_skill_app",
            "sync_universal_provider",
            "set_proxy_takeover_for_app",
            "import_config_from_file",
            "set_codex_session_compression",
            "future_upstream_writer",
        ] {
            assert!(!command_allowed(command, true), "{command}");
            assert!(command_allowed(command, false));
        }
        assert!(command_allowed("switch_environment_provider", true));
        assert!(command_allowed("open_environment_provider_terminal", true));
        assert!(command_allowed("set_auto_launch", true));
    }

    #[test]
    fn environment_runtime_settings_preserve_client_paths_and_mode_policy() {
        let before = crate::settings::AppSettings::default();
        let mut after = before.clone();
        after.language = Some("en".into());
        after.onboarding_tour_seen = Some(true);
        after.new_layout_notice_confirmed = Some(true);
        after.whats_new_seen_version = Some("4.0.61".into());
        after.launch_on_startup = true;
        after.silent_startup = true;
        assert!(ui_settings_change_only(&before, &after).unwrap());
        after.enable_local_proxy = !before.enable_local_proxy;
        assert!(!ui_settings_change_only(&before, &after).unwrap());
    }
}
