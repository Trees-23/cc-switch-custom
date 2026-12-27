use super::*;
use crate::execution_environment::EnvironmentId;
use serde_json::json;
use std::fs;

pub(super) fn fixture() -> (tempfile::TempDir, EnvironmentContext, Database) {
    let dir = tempfile::tempdir().unwrap();
    let context = EnvironmentContext::new(
        EnvironmentId::Windows,
        dir.path().join("home"),
        dir.path().join("home/.claude"),
        dir.path().join("home/.codex"),
        dir.path().join("state"),
    )
    .unwrap();
    (dir, context, Database::memory().unwrap())
}

pub(super) fn claude(id: &str) -> Provider {
    Provider::with_id(
        id.into(),
        format!("Source {id}"),
        json!({"env":{"ANTHROPIC_AUTH_TOKEN":format!("synthetic-{id}"),"ANTHROPIC_BASE_URL":"https://example.invalid","ANTHROPIC_MODEL":format!("model-{id}")}}),
        None,
    )
}

pub(super) fn codex(id: &str) -> Provider {
    Provider::with_id(
        id.into(),
        format!("Source {id}"),
        json!({"auth":{"OPENAI_API_KEY":format!("synthetic-{id}")},"config":format!("model = 'model-{id}'\nmodel_provider = 'custom'\n[model_providers.custom]\nname = 'relay'\nbase_url = 'https://example.invalid/v1'\nwire_api = 'responses'\nrequires_openai_auth = true\n")}),
        None,
    )
}

pub(super) fn service<'a>(
    db: &'a Database,
    context: &'a EnvironmentContext,
    tool: EnvironmentTool,
) -> EnvironmentProviders<'a> {
    EnvironmentProviders {
        context,
        db,
        tool,
        legacy_current: None,
        legacy_proxy_attached: false,
    }
}

#[test]
fn environment_bridge_stale_snapshot_cannot_publish_or_advance_pointer() {
    let (_dir, context, db) = fixture();
    db.save_provider(&AppType::Claude, &claude("a")).unwrap();
    db.save_provider(&AppType::Claude, &claude("b")).unwrap();
    let source = service(&db, &context, EnvironmentTool::Claude);
    source.switch("a").unwrap();
    let before = source.snapshot().unwrap();
    let mut changed = claude("b");
    changed.settings_config["env"]["ANTHROPIC_AUTH_TOKEN"] = json!("synthetic-new");
    source.save(changed, None, false).unwrap();
    let live = context
        .directory(EnvironmentTool::Claude)
        .join("settings.json");
    let bytes = fs::read(&live).unwrap();
    assert!(source
        .switch_with_expectation("b", &codex_direct::Prepared::default(), Some(&before))
        .is_err());
    assert_eq!(fs::read(&live).unwrap(), bytes);
    assert_eq!(source.snapshot().unwrap().current_provider_id, "a");
    let refreshed = source.snapshot().unwrap();
    source.switch("b").unwrap();
    let after = fs::read(&live).unwrap();
    assert!(source
        .switch_with_expectation("a", &codex_direct::Prepared::default(), Some(&refreshed))
        .is_err());
    assert_eq!(fs::read(&live).unwrap(), after);
    assert_eq!(source.snapshot().unwrap().current_provider_id, "b");
}

#[test]
fn environment_import_and_terminal_planning_do_not_rewrite_the_client_or_other_library() {
    let (_dir, context, db) = fixture();
    let (_other_dir, other_context, _) = fixture();
    let directory = context.directory(EnvironmentTool::Claude);
    fs::create_dir_all(directory).unwrap();
    let original = br#"{"env":{"ANTHROPIC_AUTH_TOKEN":"synthetic-live","ANTHROPIC_MODEL":"synthetic-model"},"permissions":{"allow":["Read"]}}"#;
    fs::write(directory.join("settings.json"), original).unwrap();
    let source = service(&db, &context, EnvironmentTool::Claude);
    assert!(source.import_live().unwrap());
    assert_eq!(source.snapshot().unwrap().current_provider_id, "default");
    assert_eq!(fs::read(directory.join("settings.json")).unwrap(), original);
    assert!(db.get_all_providers(&AppType::Claude).unwrap().is_empty());
    assert!(service(&db, &other_context, EnvironmentTool::Claude)
        .snapshot()
        .unwrap()
        .providers
        .is_empty());
    let snapshot = fs::read(source.library_path()).unwrap();
    let plan = source.terminal_input("default").unwrap();
    assert_eq!(plan.context.id(), context.id());
    assert_eq!(
        plan.provider.settings_config["env"]["ANTHROPIC_AUTH_TOKEN"],
        "synthetic-live"
    );
    assert!(plan.current);
    assert!(!source.import_live().unwrap());
    assert_eq!(fs::read(source.library_path()).unwrap(), snapshot);
    assert_eq!(fs::read(directory.join("settings.json")).unwrap(), original);
}

#[test]
fn environment_codex_import_keeps_official_tokens_out_of_supplier_rows() {
    let (_dir, context, db) = fixture();
    let directory = context.directory(EnvironmentTool::Codex);
    fs::create_dir_all(directory).unwrap();
    fs::write(directory.join("config.toml"), "model='synthetic'\n").unwrap();
    let login = json!({"auth_mode":"chatgpt", "tokens":{"access_token":"synthetic-official-access", "refresh_token":"synthetic-official-refresh"}});
    fs::write(directory.join("auth.json"), login.to_string()).unwrap();
    let source = service(&db, &context, EnvironmentTool::Codex);
    assert!(source.import_live().unwrap());
    let snapshot = source.snapshot().unwrap();
    assert!(snapshot.providers["default"].has_official_category());
    assert_eq!(
        snapshot.providers["default"].settings_config["auth"],
        json!({})
    );
    assert!(!fs::read_to_string(source.library_path())
        .unwrap()
        .contains("synthetic-official"));
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(directory.join("auth.json")).unwrap()).unwrap(),
        login
    );
}

#[test]
fn environment_codex_terminal_resolves_catalogs_against_its_linux_directory() {
    let mut row = codex("session");
    let text = row.settings_config["config"].as_str().unwrap().to_owned();
    row.settings_config["config"] = json!(format!("model_catalog_json='models.json'\n{text}"));
    let launch = super::super::codex_terminal::terminal_launch_in_environment(
        &row,
        "",
        false,
        "/home/synthetic/.codex",
    )
    .unwrap();
    assert!(launch
        .overrides
        .iter()
        .any(|value| value.contains("/home/synthetic/.codex/models.json")));
    assert!(launch
        .env
        .iter()
        .any(|(key, value)| *key == "CODEX_HOME"
            && value.as_deref() == Some("/home/synthetic/.codex")));
}

#[tokio::test]
async fn environment_codex_managed_switch_checks_its_own_token_generation() {
    use crate::proxy::providers::codex_oauth_auth::CodexOAuthManager;
    use std::sync::Arc;
    let (_dir, context, db) = fixture();
    let (_other_dir, other_context, _) = fixture();
    let vault = tempfile::tempdir().unwrap();
    let manager = Arc::new(CodexOAuthManager::new(vault.path().to_path_buf()));
    let id_token = crate::codex_config::test_codex_id_token("synthetic-subject");
    manager
        .add_test_account_with_workspace_and_access_token(
            "managed-a",
            "synthetic-workspace",
            "synthetic-access",
            Some(&id_token),
        )
        .await
        .unwrap();
    let mut official = Provider::with_id(
        "official".into(),
        "Official".into(),
        json!({"auth":{},"config":""}),
        None,
    );
    official.category = Some("official".into());
    official.meta = Some(
        serde_json::from_value(
            json!({"authBinding":{"source":"managed_account","authProvider":"codex_oauth","accountId":"managed-a"}}),
        )
        .unwrap(),
    );
    db.save_provider(&AppType::Codex, &official).unwrap();
    let relay = codex("relay");
    db.save_provider(&AppType::Codex, &relay).unwrap();
    let source = service(&db, &context, EnvironmentTool::Codex);
    let prepared =
        codex_direct::Prepared::for_environment(&manager, &context, None, Some(&official))
            .await
            .unwrap();
    source.switch_with_auth("official", &prepared).unwrap();
    assert!(crate::codex_config::read_environment_codex_managed_refresh(
        &other_context,
        "managed-a"
    )
    .unwrap()
    .is_none());
    let old = fs::read(context.directory(EnvironmentTool::Codex).join("auth.json")).unwrap();
    let prepared =
        codex_direct::Prepared::for_environment(&manager, &context, Some(&official), Some(&relay))
            .await
            .unwrap();
    let mut rotated: Value = serde_json::from_slice(&old).unwrap();
    rotated["tokens"]["refresh_token"] = json!("synthetic-cli-rotated");
    fs::write(
        context.directory(EnvironmentTool::Codex).join("auth.json"),
        rotated.to_string(),
    )
    .unwrap();
    assert!(source.switch_with_auth("relay", &prepared).is_err());
    assert_eq!(source.snapshot().unwrap().current_provider_id, "official");
    fs::write(
        context.directory(EnvironmentTool::Codex).join("auth.json"),
        &old,
    )
    .unwrap();
    source.switch_with_auth("relay", &prepared).unwrap();
    assert!(!context
        .directory(EnvironmentTool::Codex)
        .join("auth.json")
        .exists());
    assert!(!other_context.directory(EnvironmentTool::Codex).exists());
}

#[test]
fn environment_provider_sort_is_atomic_and_does_not_touch_clients_or_other_target() {
    let (_dir, context, db) = fixture();
    let (_other_dir, other_context, _) = fixture();
    db.save_provider(&AppType::Claude, &claude("a")).unwrap();
    db.save_provider(&AppType::Claude, &claude("b")).unwrap();
    let source = service(&db, &context, EnvironmentTool::Claude);
    let other = service(&db, &other_context, EnvironmentTool::Claude);
    let update = |id: &str, index| super::super::ProviderSortUpdate {
        id: id.into(),
        sort_index: index,
    };
    assert!(source
        .update_sort_order(vec![update("a", 1), update("missing", 0)])
        .is_err());
    assert!(!source.library_path().exists());
    assert!(source
        .update_sort_order(vec![update("a", 1), update("a", 0)])
        .is_err());
    assert!(!source.library_path().exists());
    assert!(source
        .update_sort_order(vec![update("a", 1), update("b", 0)])
        .unwrap());
    assert_eq!(
        source.snapshot().unwrap().providers["a"].sort_index,
        Some(1)
    );
    assert_eq!(other.snapshot().unwrap().providers["a"].sort_index, None);
    assert_eq!(
        db.get_all_providers(&AppType::Claude).unwrap()["a"].sort_index,
        None
    );
    let saved = fs::read(source.library_path()).unwrap();
    assert!(!source.update_sort_order(vec![update("a", 1)]).unwrap());
    assert_eq!(fs::read(source.library_path()).unwrap(), saved);
    assert!(source.snapshot().unwrap().current_provider_id.is_empty());
    assert!(!context.directory(EnvironmentTool::Claude).exists());
    assert!(!context.directory(EnvironmentTool::Codex).exists());
}

#[test]
fn environment_provider_view_is_read_only_and_legacy_current_has_explicit_owner() {
    let (dir, context, db) = fixture();
    db.save_provider(&AppType::Claude, &claude("a")).unwrap();
    let mut source = service(&db, &context, EnvironmentTool::Claude);
    assert!(source.snapshot().unwrap().current_provider_id.is_empty());
    source.legacy_current = Some("a".into());
    assert_eq!(source.snapshot().unwrap().current_provider_id, "a");
    assert!(!context.device_store().state_path().exists());
    assert!(!dir.path().join("home").exists());
}

#[test]
fn environment_provider_switch_uses_original_claude_projection_and_keeps_legacy_pointers() {
    let (_dir, context, db) = fixture();
    db.save_provider(&AppType::Claude, &claude("a")).unwrap();
    db.save_provider(&AppType::Claude, &claude("b")).unwrap();
    db.set_current_provider(&AppType::Claude, "a").unwrap();
    let file = context
        .directory(EnvironmentTool::Claude)
        .join("settings.json");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(
        &file,
        r#"{"permissions":{"allow":["Read"]},"env":{"USER_VALUE":"keep"}}"#,
    )
    .unwrap();
    let source = service(&db, &context, EnvironmentTool::Claude);
    source.switch("b").unwrap();
    let live: Value = serde_json::from_slice(&fs::read(file).unwrap()).unwrap();
    assert_eq!(live["env"]["ANTHROPIC_AUTH_TOKEN"], "synthetic-b");
    assert_eq!(live["env"]["USER_VALUE"], "keep");
    assert_eq!(live["permissions"]["allow"][0], "Read");
    assert_eq!(source.snapshot().unwrap().current_provider_id, "b");
    assert_eq!(
        db.get_current_provider(&AppType::Claude)
            .unwrap()
            .as_deref(),
        Some("a")
    );
}

#[test]
fn environment_provider_codex_switch_writes_real_toml_and_keeps_comments() {
    let (_dir, context, db) = fixture();
    db.save_provider(&AppType::Codex, &codex("a")).unwrap();
    let file = context
        .directory(EnvironmentTool::Codex)
        .join("config.toml");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(
        &file,
        "# user's comment\n[projects.'example']\ntrust_level = 'trusted'\n",
    )
    .unwrap();
    let source = service(&db, &context, EnvironmentTool::Codex);
    source.switch("a").unwrap();
    let text = fs::read_to_string(&file).unwrap();
    let doc: ::toml::Value = ::toml::from_str(&text).unwrap();
    assert_eq!(doc["model"].as_str(), Some("model-a"));
    assert_eq!(
        doc["model_providers"]["custom"]["experimental_bearer_token"].as_str(),
        Some("synthetic-a")
    );
    assert!(text.contains("# user's comment"));
    assert_eq!(
        doc["projects"]["example"]["trust_level"].as_str(),
        Some("trusted")
    );
    assert_eq!(source.snapshot().unwrap().current_provider_id, "a");
}

#[test]
fn environment_provider_edit_and_add_are_atomic_and_do_not_modify_legacy_rows() {
    let (_dir, context, db) = fixture();
    db.save_provider(&AppType::Claude, &claude("a")).unwrap();
    let source = service(&db, &context, EnvironmentTool::Claude);
    source.switch("a").unwrap();
    let original = source.snapshot().unwrap().providers["a"].clone();
    let base = source.editor_view(&original).unwrap().settings;
    let mut edited = original.clone();
    edited.name = "名称来自现有编辑表单".into();
    edited.settings_config = base.clone();
    edited.settings_config["env"]["ANTHROPIC_AUTH_TOKEN"] = json!("synthetic-edited");
    edited.settings_config["permissions"] = json!({"allow":["Read"]});
    source
        .save(
            edited,
            Some(EditorSave {
                base,
                draft: None,
                on_conflict: Default::default(),
            }),
            false,
        )
        .unwrap();
    assert_eq!(
        source.snapshot().unwrap().providers["a"].name,
        "名称来自现有编辑表单"
    );
    assert_eq!(
        db.get_provider_by_id("a", &AppType::Claude)
            .unwrap()
            .unwrap()
            .name,
        original.name
    );
    source.save(claude("b"), None, true).unwrap();
    assert!(db
        .get_provider_by_id("b", &AppType::Claude)
        .unwrap()
        .is_none());
    assert_eq!(source.snapshot().unwrap().current_provider_id, "a");
    source.switch("b").unwrap();
    source.delete("a").unwrap();
    assert!(!source.snapshot().unwrap().providers.contains_key("a"));
    assert!(source.delete("b").is_err());
}

#[test]
fn environment_provider_three_way_conflict_rolls_back_library_as_well_as_client() {
    let (_dir, context, db) = fixture();
    db.save_provider(&AppType::Claude, &claude("a")).unwrap();
    let source = service(&db, &context, EnvironmentTool::Claude);
    source.switch("a").unwrap();
    let original = source.snapshot().unwrap().providers["a"].clone();
    let base = source.editor_view(&original).unwrap().settings;
    let file = context
        .directory(EnvironmentTool::Claude)
        .join("settings.json");
    let mut external = base.clone();
    external["theme"] = json!("external");
    fs::write(&file, serde_json::to_vec(&external).unwrap()).unwrap();
    let before_library = fs::read(source.library_path()).unwrap();
    let mut edited = original;
    edited.name = "must not save".into();
    edited.settings_config = base.clone();
    edited.settings_config["theme"] = json!("my edit");
    assert!(source
        .save(
            edited,
            Some(EditorSave {
                base,
                draft: None,
                on_conflict: Default::default()
            }),
            false
        )
        .is_err());
    assert_eq!(fs::read(source.library_path()).unwrap(), before_library);
    let live: Value = serde_json::from_slice(&fs::read(file).unwrap()).unwrap();
    assert_eq!(live["theme"], "external");
}

#[test]
fn environment_provider_two_targets_keep_independent_edits_and_active_keys() {
    let (_dir, a, db) = fixture();
    let dir = tempfile::tempdir().unwrap();
    let b = EnvironmentContext::new(
        EnvironmentId::Windows,
        dir.path().join("home"),
        dir.path().join("home/.claude"),
        dir.path().join("home/.codex"),
        dir.path().join("state"),
    )
    .unwrap();
    db.save_provider(&AppType::Codex, &codex("a")).unwrap();
    db.save_provider(&AppType::Codex, &codex("b")).unwrap();
    let first = service(&db, &a, EnvironmentTool::Codex);
    let second = service(&db, &b, EnvironmentTool::Codex);
    first.switch("a").unwrap();
    second.switch("b").unwrap();
    let mut changed = codex("a");
    changed.name = "Windows only".into();
    first.save(changed, None, false).unwrap();
    assert_eq!(
        first.snapshot().unwrap().providers["a"].name,
        "Windows only"
    );
    assert_eq!(second.snapshot().unwrap().providers["a"].name, "Source a");
    assert_eq!(second.snapshot().unwrap().current_provider_id, "b");
}

#[test]
fn environment_provider_existing_proxy_is_rejected_before_writes() {
    let (_dir, context, db) = fixture();
    db.save_provider(&AppType::Codex, &codex("a")).unwrap();
    let mut source = service(&db, &context, EnvironmentTool::Codex);
    source.legacy_proxy_attached = true;
    assert!(source.switch("a").is_err());
    assert!(!context.device_store().state_path().exists());
    assert!(!context.directory(EnvironmentTool::Codex).exists());
}

#[test]
fn environment_provider_native_official_login_survives_relay_round_trip() {
    let (_dir, context, db) = fixture();
    let mut official = Provider::with_id(
        "official".into(),
        "Codex Plus".into(),
        json!({"auth":{},"config":""}),
        None,
    );
    official.category = Some("official".into());
    db.save_provider(&AppType::Codex, &official).unwrap();
    db.save_provider(&AppType::Codex, &codex("relay")).unwrap();
    let directory = context.directory(EnvironmentTool::Codex);
    fs::create_dir_all(directory).unwrap();
    fs::write(
        directory.join("config.toml"),
        "cli_auth_credentials_store = 'file'\n",
    )
    .unwrap();
    let login = json!({"auth_mode":"chatgpt","OPENAI_API_KEY":null,"tokens":{"id_token":crate::codex_config::test_codex_id_token("synthetic-user"),"access_token":"synthetic-access","refresh_token":"synthetic-refresh","account_id":"synthetic-workspace"}});
    fs::write(
        directory.join("auth.json"),
        serde_json::to_vec(&login).unwrap(),
    )
    .unwrap();
    let source = service(&db, &context, EnvironmentTool::Codex);
    source.switch("official").unwrap();
    source.switch("relay").unwrap();
    source.switch("official").unwrap();
    let restored: Value =
        serde_json::from_slice(&fs::read(directory.join("auth.json")).unwrap()).unwrap();
    assert_eq!(restored, login);
    assert_eq!(source.snapshot().unwrap().current_provider_id, "official");
    let config: ::toml::Value =
        ::toml::from_str(&fs::read_to_string(directory.join("config.toml")).unwrap()).unwrap();
    assert_ne!(
        config.get("model_provider").and_then(::toml::Value::as_str),
        Some("custom")
    );
}

#[test]
fn environment_provider_codex_editor_reads_target_file_and_saves_global_diff_only_there() {
    let (_dir, context, db) = fixture();
    db.save_provider(&AppType::Codex, &codex("a")).unwrap();
    let source = service(&db, &context, EnvironmentTool::Codex);
    source.switch("a").unwrap();
    let original = source.snapshot().unwrap().providers["a"].clone();
    let base = source.editor_view(&original).unwrap().settings;
    let mut edited = original.clone();
    edited.settings_config = base.clone();
    edited.settings_config["config"] = json!(format!(
        "{}\n[projects.'isolated-project']\ntrust_level = 'trusted'\n",
        base["config"].as_str().unwrap()
    ));
    edited.name = "Codex 的原供应商名称".into();
    source
        .save(
            edited,
            Some(EditorSave {
                base,
                draft: None,
                on_conflict: Default::default(),
            }),
            false,
        )
        .unwrap();
    let text = fs::read_to_string(
        context
            .directory(EnvironmentTool::Codex)
            .join("config.toml"),
    )
    .unwrap();
    let doc: ::toml::Value = ::toml::from_str(&text).unwrap();
    assert_eq!(
        doc["projects"]["isolated-project"]["trust_level"].as_str(),
        Some("trusted")
    );
    assert_eq!(
        doc["model_providers"]["custom"]["experimental_bearer_token"].as_str(),
        Some("synthetic-a")
    );
    assert_eq!(
        db.get_provider_by_id("a", &AppType::Codex)
            .unwrap()
            .unwrap()
            .name,
        original.name
    );
}

#[test]
fn environment_provider_damaged_client_leaves_library_and_pointer_unchanged() {
    let (_dir, context, db) = fixture();
    for provider in [codex("a"), codex("b")] {
        db.save_provider(&AppType::Codex, &provider).unwrap();
    }
    let source = service(&db, &context, EnvironmentTool::Codex);
    source.switch("a").unwrap();
    let bytes = fs::read(source.library_path()).unwrap();
    let file = context
        .directory(EnvironmentTool::Codex)
        .join("config.toml");
    fs::write(&file, "[ broken toml").unwrap();
    assert!(source.switch("b").is_err());
    assert_eq!(source.snapshot().unwrap().current_provider_id, "a");
    assert_eq!(fs::read(source.library_path()).unwrap(), bytes);
    assert_eq!(fs::read_to_string(&file).unwrap(), "[ broken toml");
}

#[test]
fn environment_provider_crash_recovers_library_and_client_as_one_operation() {
    use crate::mode::operation::failpoint;
    let (_dir, context, db) = fixture();
    db.save_provider(&AppType::Claude, &claude("a")).unwrap();
    let source = service(&db, &context, EnvironmentTool::Claude);
    source.switch("a").unwrap();
    let mut changed = claude("a");
    changed.name = "恢复后的名称".into();
    changed.settings_config["env"]["ANTHROPIC_AUTH_TOKEN"] = json!("synthetic-after-crash");
    failpoint::crash_at(Some("published:0"));
    let result = source.save(changed.clone(), None, false);
    failpoint::crash_at(None);
    assert!(result.is_err());
    assert!(
        source.snapshot().is_err(),
        "view must not finish a pending credential switch"
    );
    assert!(
        source.save(changed.clone(), None, false).is_err(),
        "original engine requests retry after recovery"
    );
    assert_eq!(
        source.snapshot().unwrap().providers["a"].name,
        "恢复后的名称"
    );
    let live: Value =
        serde_json::from_slice(&fs::read(source.claude_file().path).unwrap()).unwrap();
    assert_eq!(live["env"]["ANTHROPIC_AUTH_TOKEN"], "synthetic-after-crash");
}

#[cfg(windows)]
#[test]
#[ignore = "Requires dedicated CC_SWITCH_TEST_WSL_ROOT"]
fn environment_provider_real_wsl_switch_edit_add_does_not_touch_windows() {
    let raw = std::env::var_os("CC_SWITCH_TEST_WSL_ROOT").expect("explicit isolated WSL root");
    let base = std::path::PathBuf::from(raw);
    assert!(base
        .file_name()
        .unwrap()
        .to_string_lossy()
        .starts_with(".brimdeck-environment-tests"));
    let location = crate::execution_environment::wsl_location(&base)
        .unwrap()
        .expect("WSL test path");
    fs::create_dir_all(&base).unwrap();
    let temporary = tempfile::Builder::new()
        .prefix("provider-")
        .tempdir_in(&base)
        .unwrap();
    let (_dir, windows, db) = fixture();
    let wsl = EnvironmentContext::new(
        crate::execution_environment::EnvironmentId::wsl(&location.distribution, &location.user)
            .unwrap(),
        location.home,
        temporary.path().join(".claude"),
        temporary.path().join(".codex"),
        windows
            .device_store()
            .state_path()
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .to_path_buf(),
    )
    .unwrap();
    EnvironmentContext::validate_registry(&[windows.clone(), wsl.clone()]).unwrap();
    for (tool, maker) in [
        (EnvironmentTool::Claude, claude as fn(&str) -> Provider),
        (EnvironmentTool::Codex, codex as fn(&str) -> Provider),
    ] {
        for id in ["a", "b"] {
            db.save_provider(&tool.app_type(), &maker(id)).unwrap();
        }
        let win = service(&db, &windows, tool);
        let linux = service(&db, &wsl, tool);
        win.switch("a").unwrap();
        linux.switch("b").unwrap();
        let win_file = windows
            .directory(tool)
            .join(if tool == EnvironmentTool::Claude {
                "settings.json"
            } else {
                "config.toml"
            });
        let win_before = fs::read(&win_file).unwrap();
        let mut edited = maker("b");
        edited.name = "WSL 中修改的供应商".into();
        linux.save(edited, None, false).unwrap();
        linux.save(maker("c"), None, true).unwrap();
        linux.switch("c").unwrap();
        assert_eq!(fs::read(&win_file).unwrap(), win_before);
        assert_eq!(win.snapshot().unwrap().current_provider_id, "a");
        assert_eq!(linux.snapshot().unwrap().current_provider_id, "c");
        assert_eq!(win.snapshot().unwrap().providers["b"].name, "Source b");
        assert!(!win.snapshot().unwrap().providers.contains_key("c"));
        assert_eq!(
            db.get_provider_by_id("b", &tool.app_type())
                .unwrap()
                .unwrap()
                .name,
            "Source b"
        );
    }
}
