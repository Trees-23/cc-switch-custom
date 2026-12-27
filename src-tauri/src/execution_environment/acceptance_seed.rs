//! A manually enabled test fixture for the real desktop acceptance instance.
//! It cannot initialize a daily home or an arbitrary WSL directory.

#[cfg(windows)]
#[test]
#[ignore = "Manual native acceptance fixture; leaves a synthetic interrupted transaction"]
fn native_acceptance_interrupt() {
    use crate::execution_environment::{
        registry::{self, EnvironmentSelection},
        EnvironmentTool,
    };
    use crate::services::provider::{codex_direct::Prepared, environment::EnvironmentProviders};
    use std::path::PathBuf;
    let root =
        PathBuf::from(std::env::var_os("CC_SWITCH_ACCEPTANCE_ROOT").expect("acceptance root"));
    assert_eq!(crate::config::get_home_dir(), root);
    assert!(
        root.file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("native-acceptance-")
            && root.join(".acceptance-owned").is_file()
    );
    let db = crate::database::Database::init().unwrap();
    let bindings = registry::legacy_bindings(&db).unwrap();
    let context = registry::resolve(EnvironmentSelection::Windows, &bindings).unwrap();
    let source = EnvironmentProviders {
        context: &context,
        tool: EnvironmentTool::Claude,
        db: &db,
        legacy_current: None,
        legacy_proxy_attached: false,
    };
    let snapshot = source.snapshot().unwrap();
    let mut current = snapshot.providers[&snapshot.current_provider_id].clone();
    current.name = "Recovered · 验收配置".into();
    current.settings_config["env"]["ANTHROPIC_AUTH_TOKEN"] =
        serde_json::json!("synthetic-after-interruption");
    crate::mode::operation::failpoint::crash_at(Some("published:0"));
    let result = source.save_with_auth(current, None, false, &Prepared::default());
    crate::mode::operation::failpoint::crash_at(None);
    assert!(result.is_err());
    assert!(source.snapshot().is_err());
}
#[cfg(windows)]
#[tokio::test]
#[ignore = "Requires explicit isolated CC_SWITCH_ACCEPTANCE_ROOT and WSL root"]
async fn native_acceptance_seed() {
    use crate::{app_config::AppType, provider::Provider};
    use serde_json::json;
    use std::{fs, path::PathBuf};
    let root =
        PathBuf::from(std::env::var_os("CC_SWITCH_ACCEPTANCE_ROOT").expect("acceptance root"));
    assert_eq!(crate::config::get_home_dir(), root);
    assert!(
        root.is_absolute()
            && root
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("native-acceptance-")
    );
    assert!(root.join(".acceptance-owned").is_file());
    let wsl = PathBuf::from(
        std::env::var_os("CC_SWITCH_ACCEPTANCE_WSL_ROOT").expect("WSL acceptance root"),
    );
    assert!(crate::execution_environment::wsl_location(&wsl)
        .unwrap()
        .is_some());
    assert!(wsl
        .file_name()
        .unwrap()
        .to_string_lossy()
        .starts_with(".brimdeck-environment-tests-acceptance-"));
    let mut settings = crate::settings::AppSettings::default();
    settings.language = Some("zh".into());
    settings.first_run_notice_confirmed = Some(true);
    settings.official_quota_manual_only = true;
    settings.session_auto_sync_enabled = false;
    settings.claude_config_dir = Some(wsl.join(".claude").to_string_lossy().into_owned());
    settings.codex_config_dir = Some(wsl.join(".codex").to_string_lossy().into_owned());
    settings.current_provider_claude = Some("relay-a".into());
    settings.current_provider_codex = Some("relay-a".into());
    let mut visible = serde_json::to_value(crate::settings::VisibleApps::default()).unwrap();
    if let Some(map) = visible.as_object_mut() {
        for value in map.values_mut() {
            *value = json!(false);
        }
    }
    visible["claude"] = json!(true);
    visible["codex"] = json!(true);
    settings.visible_apps = Some(serde_json::from_value(visible).unwrap());
    crate::settings::update_settings(settings).unwrap();
    let db = crate::database::Database::init().unwrap();
    for (app, tool) in [(AppType::Claude, "claude"), (AppType::Codex, "codex")] {
        for (id, name) in [("relay-a", "XinDu · A"), ("relay-b", "XinDu · B")] {
            let config = if tool == "claude" {
                json!({"env":{"ANTHROPIC_AUTH_TOKEN":format!("synthetic-{tool}-{id}"),"ANTHROPIC_BASE_URL":"https://example.invalid","ANTHROPIC_MODEL":"synthetic-model"}})
            } else {
                json!({"auth":{"OPENAI_API_KEY":format!("synthetic-{tool}-{id}")},"config":"model='synthetic-model'\nmodel_provider='custom'\n[model_providers.custom]\nname='Synthetic'\nbase_url='https://example.invalid/v1'\nwire_api='responses'\nrequires_openai_auth=true\n"})
            };
            db.save_provider(
                &app,
                &Provider::with_id(id.into(), name.into(), config, None),
            )
            .unwrap();
        }
        db.set_current_provider(&app, "relay-a").unwrap();
        for (home, tag) in [(&root, "windows-preexisting"), (&wsl, "wsl-preexisting")] {
            let directory = home.join(if tool == "claude" {
                ".claude"
            } else {
                ".codex"
            });
            fs::create_dir_all(&directory).unwrap();
            if tool == "claude" {
                fs::write(directory.join("settings.json"), json!({"env":{"ANTHROPIC_AUTH_TOKEN":format!("synthetic-{tag}")},"permissions":{"allow":["Read"]}}).to_string()).unwrap();
            } else {
                fs::write(
                    directory.join("config.toml"),
                    "# acceptance fixture\nmodel='synthetic-original'\n",
                )
                .unwrap();
                fs::write(
                    directory.join("auth.json"),
                    json!({"OPENAI_API_KEY":format!("synthetic-{tag}")}).to_string(),
                )
                .unwrap();
            }
        }
    }
}
