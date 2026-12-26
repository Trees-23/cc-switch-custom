use super::*;
use crate::live::engine::LiveFile;
use crate::live::patch::json::JsonPatch;
use crate::live::patch::KeyPath;
use crate::mode::operation::FileChange;
use crate::mode::state::{self, Mode, ModeState, PendingTarget};
use serde_json::{json, Value};
use std::fs;

fn context(root: &Path) -> EnvironmentContext {
    EnvironmentContext::new(
        EnvironmentId::Windows,
        root.join("home"),
        root.join("home/.claude"),
        root.join("home/.codex"),
        root.join("device"),
    )
    .unwrap()
}

fn patch(value: &str) -> JsonPatch {
    JsonPatch {
        set: vec![(KeyPath::new(&["env", "ANTHROPIC_AUTH_TOKEN"]), json!(value))],
        ..Default::default()
    }
}

fn write(context: &EnvironmentContext, tool: EnvironmentTool, id: &str) -> Result<(), AppError> {
    let write = EnvironmentWrite::begin(context, tool)?;
    let json = patch(id);
    let toml = crate::live::patch::toml::TomlPatch {
        set: vec![(KeyPath::new(&["model"]), toml_edit::value(id))],
        ..Default::default()
    };
    let (filename, patch): (&str, &dyn crate::live::patch::LivePatch) = match tool {
        EnvironmentTool::Claude => ("settings.json", &json),
        EnvironmentTool::Codex => ("config.toml", &toml),
    };
    let path = context.directory(tool).join(filename);
    write.run(
        &[FileChange {
            file: LiveFile::private(path),
            patch,
        }],
        PendingTarget::pointer(Some(id.into())),
    )?;
    Ok(())
}

#[test]
fn environment_names_are_short_but_identity_includes_distribution_and_user() {
    let a = EnvironmentId::wsl("Ubuntu", "kdm").unwrap();
    assert_eq!(a.label(), "WSL");
    assert_eq!(EnvironmentId::Windows.label(), "Windows");
    assert_eq!(
        a.storage_key(),
        EnvironmentId::wsl("ubuntu", "kdm").unwrap().storage_key()
    );
    assert_ne!(
        a.storage_key(),
        EnvironmentId::wsl("Debian", "kdm").unwrap().storage_key()
    );
    assert_ne!(
        a.storage_key(),
        EnvironmentId::wsl("Ubuntu", "KDM").unwrap().storage_key()
    );
}

#[test]
fn unsafe_environment_identifiers_are_rejected() {
    for value in [
        "", "..", ".", " Ubuntu", "Ubuntu ", "a/b", r"a\b", "a:b", "a\nb",
    ] {
        assert!(EnvironmentId::wsl(value, "kdm").is_err(), "{value:?}");
        assert!(EnvironmentId::wsl("Ubuntu", value).is_err(), "{value:?}");
    }
}

#[test]
fn legacy_wsl_overrides_are_not_mislabelled_as_windows() {
    for prefix in [
        r"\\wsl.localhost\Ubuntu",
        r"\\wsl$\Ubuntu",
        r"\\?\UNC\wsl$\Ubuntu",
        r"\\?\unc\wsl$\Ubuntu",
    ] {
        let binding = plan_legacy_binding(
            EnvironmentTool::Codex,
            PathBuf::from(format!(r"{prefix}\home\kdm\.codex")),
            Some("saved-id".into()),
        )
        .unwrap();
        assert_eq!(
            binding.environment.storage_key(),
            EnvironmentId::wsl("Ubuntu", "kdm").unwrap().storage_key()
        );
        assert_eq!(binding.provider_id.as_deref(), Some("saved-id"));
    }
}

#[test]
fn legacy_bindings_are_classified_per_tool_without_copying_a_pointer() {
    let a = plan_legacy_binding(
        EnvironmentTool::Claude,
        PathBuf::from(r"C:\Users\demo\.claude"),
        Some("windows-claude".into()),
    )
    .unwrap();
    let b = plan_legacy_binding(
        EnvironmentTool::Codex,
        PathBuf::from(r"\\wsl$\Ubuntu\home\kdm\.codex"),
        Some("wsl-codex".into()),
    )
    .unwrap();
    assert_eq!(a.environment, EnvironmentId::Windows);
    assert!(matches!(b.environment, EnvironmentId::Wsl { .. }));
    assert_ne!(a.provider_id, b.provider_id);
}

#[test]
fn unknown_or_traversing_wsl_layout_never_falls_back_to_windows() {
    for path in [
        r"\\wsl$\Ubuntu\tmp\config",
        r"\\wsl$\Ubuntu\home\kdm\..\.codex",
        r"\\wsl$\Ubuntu",
    ] {
        assert!(wsl_location(Path::new(path)).is_err(), "{path}");
    }
    let root = wsl_location(Path::new(r"\\wsl$\Ubuntu\root\.codex"))
        .unwrap()
        .unwrap();
    assert_eq!(root.user, "root");
}

#[test]
fn wsl_aliases_match_but_linux_filename_case_is_preserved() {
    assert!(overlaps(
        Path::new(r"\\wsl$\UBUNTU\home\kdm\.codex"),
        Path::new(r"\\wsl.localhost\ubuntu\home\kdm\.codex\auth.json")
    ));
    assert!(!overlaps(
        Path::new(r"\\wsl$\Ubuntu\home\kdm\Config"),
        Path::new(r"\\wsl$\Ubuntu\home\kdm\config")
    ));
    assert!(!overlaps(
        Path::new(r"C:\demo\.claude"),
        Path::new(r"C:\demo\.claude-backup")
    ));
}

#[test]
fn constructing_and_viewing_context_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let context = context(dir.path());
    let store = context.device_store();
    let write = EnvironmentWrite::begin(&context, EnvironmentTool::Claude).unwrap();
    assert_eq!(write.current_provider().unwrap(), None);
    assert!(write.recover().unwrap().is_none());
    assert!(!store.state_path().exists());
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
fn overlapping_or_relative_directories_are_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    assert!(EnvironmentContext::new(
        EnvironmentId::Windows,
        root.into(),
        root.join("shared"),
        root.join("shared/child"),
        root.join("device")
    )
    .is_err());
    assert!(EnvironmentContext::new(
        EnvironmentId::Windows,
        root.into(),
        PathBuf::from("relative"),
        root.join(".codex"),
        root.join("device")
    )
    .is_err());
    assert!(EnvironmentContext::new(
        EnvironmentId::Windows,
        root.into(),
        root.join("a/../.claude"),
        root.join(".codex"),
        root.join("device")
    )
    .is_err());
}

#[test]
fn duplicate_registry_environment_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let a = context(&dir.path().join("a"));
    let b = context(&dir.path().join("b"));
    assert!(EnvironmentContext::validate_registry(&[a, b]).is_err());
}

#[test]
fn separate_tools_use_independent_pointers_and_preserve_client_settings() {
    let dir = tempfile::tempdir().unwrap();
    let context = context(dir.path());
    let claude = context
        .directory(EnvironmentTool::Claude)
        .join("settings.json");
    fs::create_dir_all(claude.parent().unwrap()).unwrap();
    let original = "{\n  \"theme\": \"dark\",\n  \"env\": {\"MY_CUSTOM_VAR\": \"keep\"}\n}\n";
    fs::write(&claude, original).unwrap();
    write(&context, EnvironmentTool::Claude, "synthetic-claude").unwrap();
    write(&context, EnvironmentTool::Codex, "synthetic-codex").unwrap();
    for (tool, id) in [
        (EnvironmentTool::Claude, "synthetic-claude"),
        (EnvironmentTool::Codex, "synthetic-codex"),
    ] {
        let write = EnvironmentWrite::begin(&context, tool).unwrap();
        assert_eq!(write.current_provider().unwrap().as_deref(), Some(id));
    }
    let live: Value = serde_json::from_slice(&fs::read(&claude).unwrap()).unwrap();
    assert_eq!(live["theme"], "dark");
    assert_eq!(live["env"]["MY_CUSTOM_VAR"], "keep");
    let backups = context.device_store().first_write_backup_dir();
    assert!(fs::read_dir(backups).unwrap().any(
        |entry| fs::read(entry.unwrap().path()).is_ok_and(|bytes| bytes == original.as_bytes())
    ));
    assert!(
        !dir.path().join("device/live-state.json").exists(),
        "legacy state must remain untouched"
    );
}

#[test]
fn refused_file_or_mode_leaves_files_and_pointer_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let context = context(dir.path());
    let write = EnvironmentWrite::begin(&context, EnvironmentTool::Claude).unwrap();
    for path in [
        context.directory(EnvironmentTool::Codex).join("auth.json"),
        dir.path().join("outside.json"),
    ] {
        assert!(write
            .run(
                &[FileChange {
                    file: LiveFile::private(&path),
                    patch: &patch("synthetic")
                }],
                PendingTarget::pointer(Some("bad".into()))
            )
            .is_err());
        assert!(!path.exists());
    }
    let target = PendingTarget::mode(ModeState {
        mode: Some(Mode::Proxy),
        ..Default::default()
    });
    assert!(write.run(&[], target).is_err());
    assert!(write.current_provider().unwrap().is_none());
    assert!(!context.device_store().state_path().exists());
}

#[test]
fn malformed_second_file_does_not_publish_first_or_advance_pointer() {
    let dir = tempfile::tempdir().unwrap();
    let context = context(dir.path());
    write(&context, EnvironmentTool::Claude, "baseline").unwrap();
    let path = context
        .directory(EnvironmentTool::Claude)
        .join("settings.json");
    let invalid = context
        .directory(EnvironmentTool::Claude)
        .join("other.json");
    let before = fs::read(&path).unwrap();
    fs::write(&invalid, "{ malformed").unwrap();
    let write = EnvironmentWrite::begin(&context, EnvironmentTool::Claude).unwrap();
    assert!(write
        .run(
            &[
                FileChange {
                    file: LiveFile::private(&path),
                    patch: &patch("changed")
                },
                FileChange {
                    file: LiveFile::private(&invalid),
                    patch: &patch("changed")
                },
            ],
            PendingTarget::pointer(Some("changed".into()))
        )
        .is_err());
    assert_eq!(fs::read(path).unwrap(), before);
    assert_eq!(
        write.current_provider().unwrap().as_deref(),
        Some("baseline")
    );
    assert!(
        state::pending(&context.device_store(), EnvironmentTool::Claude.as_str())
            .unwrap()
            .is_none()
    );
}

#[test]
fn parallel_tools_do_not_share_locks_or_lose_pointer_updates() {
    let dir = tempfile::tempdir().unwrap();
    let context = context(dir.path());
    std::thread::scope(|scope| {
        scope.spawn(|| write(&context, EnvironmentTool::Claude, "parallel-claude").unwrap());
        scope.spawn(|| write(&context, EnvironmentTool::Codex, "parallel-codex").unwrap());
    });
    assert_eq!(
        EnvironmentWrite::begin(&context, EnvironmentTool::Claude)
            .unwrap()
            .current_provider()
            .unwrap()
            .as_deref(),
        Some("parallel-claude")
    );
    assert_eq!(
        EnvironmentWrite::begin(&context, EnvironmentTool::Codex)
            .unwrap()
            .current_provider()
            .unwrap()
            .as_deref(),
        Some("parallel-codex")
    );
}

#[cfg(windows)]
#[test]
#[ignore = "Requires CC_SWITCH_TEST_WSL_ROOT pointing at a dedicated test directory"]
fn actual_windows_and_wsl_four_targets_remain_independent() {
    let raw = std::env::var_os("CC_SWITCH_TEST_WSL_ROOT").expect("explicit isolated WSL root");
    let base = PathBuf::from(raw);
    let location = wsl_location(&base).unwrap().expect("must be a WSL share");
    assert!(base
        .file_name()
        .unwrap()
        .to_string_lossy()
        .starts_with(".brimdeck-environment-tests"));
    fs::create_dir_all(&base).unwrap();
    let wsl_dir = tempfile::Builder::new()
        .prefix("case-")
        .tempdir_in(&base)
        .unwrap();
    let win_dir = tempfile::tempdir().unwrap();
    let windows = context(win_dir.path());
    let wsl = EnvironmentContext::new(
        EnvironmentId::wsl(&location.distribution, &location.user).unwrap(),
        location.home,
        wsl_dir.path().join(".claude"),
        wsl_dir.path().join(".codex"),
        win_dir.path().join("device"),
    )
    .unwrap();
    EnvironmentContext::validate_registry(&[windows.clone(), wsl.clone()]).unwrap();
    for (context, prefix) in [(&windows, "windows"), (&wsl, "wsl")] {
        for tool in [EnvironmentTool::Claude, EnvironmentTool::Codex] {
            write(context, tool, &format!("{prefix}-{}", tool.as_str())).unwrap();
        }
    }
    // Reopen contexts, just as after a process restart; no pointer falls back.
    for (context, prefix) in [(&windows, "windows"), (&wsl, "wsl")] {
        for tool in [EnvironmentTool::Claude, EnvironmentTool::Codex] {
            let expected = format!("{prefix}-{}", tool.as_str());
            assert_eq!(
                EnvironmentWrite::begin(context, tool)
                    .unwrap()
                    .current_provider()
                    .unwrap()
                    .as_deref(),
                Some(expected.as_str())
            );
            match tool {
                EnvironmentTool::Claude => {
                    let value: Value = serde_json::from_slice(
                        &fs::read(context.directory(tool).join("settings.json")).unwrap(),
                    )
                    .unwrap();
                    assert_eq!(value["env"]["ANTHROPIC_AUTH_TOKEN"], expected);
                }
                EnvironmentTool::Codex => {
                    let value: toml::Value = toml::from_str(
                        &fs::read_to_string(context.directory(tool).join("config.toml")).unwrap(),
                    )
                    .unwrap();
                    assert_eq!(value["model"].as_str(), Some(expected.as_str()));
                }
            }
        }
    }
}

#[test]
fn damaged_or_future_state_is_not_quarantined_or_replaced_with_empty_pointers() {
    for bytes in [
        b"{ broken".as_slice(),
        br#"{"version":999,"apps":{}}"#.as_slice(),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let context = context(dir.path());
        let path = context.device_store().state_path();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
        assert!(EnvironmentWrite::begin(&context, EnvironmentTool::Claude).is_err());
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
    }
}

#[test]
fn pointer_only_changes_are_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let context = context(dir.path());
    let write = EnvironmentWrite::begin(&context, EnvironmentTool::Claude).unwrap();
    assert!(write
        .run(&[], PendingTarget::pointer(Some("pretend-success".into())))
        .is_err());
    assert!(write.current_provider().unwrap().is_none());
    assert!(!context.device_store().state_path().exists());
}

#[test]
fn partially_published_operation_recovers_without_changing_the_other_tool() {
    use crate::mode::operation::failpoint;
    let dir = tempfile::tempdir().unwrap();
    let context = context(dir.path());
    write(&context, EnvironmentTool::Claude, "claude-before").unwrap();
    write(&context, EnvironmentTool::Codex, "codex-before").unwrap();
    let a = context
        .directory(EnvironmentTool::Claude)
        .join("settings.json");
    let b = context.directory(EnvironmentTool::Claude).join("auth.json");
    fs::write(&b, "{}").unwrap();
    {
        let write = EnvironmentWrite::begin(&context, EnvironmentTool::Claude).unwrap();
        failpoint::crash_at(Some("published:0"));
        let result = write.run(
            &[
                FileChange {
                    file: LiveFile::private(&a),
                    patch: &patch("claude-after"),
                },
                FileChange {
                    file: LiveFile::private(&b),
                    patch: &patch("claude-after"),
                },
            ],
            PendingTarget::pointer(Some("claude-after".into())),
        );
        failpoint::crash_at(None);
        assert!(result.is_err());
        assert_eq!(
            write.current_provider().unwrap().as_deref(),
            Some("claude-before")
        );
    }
    assert_eq!(
        EnvironmentWrite::begin(&context, EnvironmentTool::Codex)
            .unwrap()
            .current_provider()
            .unwrap()
            .as_deref(),
        Some("codex-before")
    );
    // Original engine requires retry after recovering a published operation.
    assert!(EnvironmentWrite::begin(&context, EnvironmentTool::Claude).is_err());
    let write = EnvironmentWrite::begin(&context, EnvironmentTool::Claude).unwrap();
    assert_eq!(
        write.current_provider().unwrap().as_deref(),
        Some("claude-after")
    );
    for path in [a, b] {
        let value: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        assert_eq!(value["env"]["ANTHROPIC_AUTH_TOKEN"], "claude-after");
    }
}

#[test]
fn pending_record_cannot_recover_into_the_other_tool_directory() {
    let dir = tempfile::tempdir().unwrap();
    let context = context(dir.path());
    let outside = context.directory(EnvironmentTool::Codex).join("auth.json");
    fs::create_dir_all(outside.parent().unwrap()).unwrap();
    fs::write(&outside, b"original").unwrap();
    let staged = context.directory(EnvironmentTool::Codex).join("auth.tmp");
    fs::write(&staged, b"synthetic-replacement").unwrap();
    let pending = state::Pending {
        op: "switch".into(),
        published: true,
        target: PendingTarget::pointer(Some("wrong-target".into())),
        files: vec![state::PendingFile {
            path: outside.clone(),
            pre: crate::live::engine::digest(Some(b"original")),
            planned: crate::live::engine::digest(Some(b"synthetic-replacement")),
            staged: Some(staged.clone()),
        }],
    };
    state::set_pending(
        &context.device_store(),
        EnvironmentTool::Claude.as_str(),
        Some(pending),
    )
    .unwrap();
    assert!(EnvironmentWrite::begin(&context, EnvironmentTool::Claude).is_err());
    assert_eq!(fs::read(outside).unwrap(), b"original");
    assert_eq!(fs::read(staged).unwrap(), b"synthetic-replacement");
}

#[test]
fn external_client_changes_are_preserved_when_replanning() {
    use crate::mode::operation::failpoint;
    let dir = tempfile::tempdir().unwrap();
    let context = context(dir.path());
    write(&context, EnvironmentTool::Claude, "before").unwrap();
    let path = context
        .directory(EnvironmentTool::Claude)
        .join("settings.json");
    let external_path = path.clone();
    failpoint::on_before_publish(Some(Box::new(move |_, _| {
        fs::write(
            &external_path,
            r#"{"theme":"external-change","env":{"ANTHROPIC_AUTH_TOKEN":"before"}}"#,
        )
        .unwrap();
    })));
    let result = write(&context, EnvironmentTool::Claude, "after");
    failpoint::on_before_publish(None);
    // The hook runs on every replan, so the engine may eventually refuse the
    // constantly changing writer; either outcome must retain the user's theme.
    let value: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    assert_eq!(value["theme"], "external-change");
    let pointer = EnvironmentWrite::begin(&context, EnvironmentTool::Claude)
        .unwrap()
        .current_provider()
        .unwrap();
    assert_eq!(
        pointer.as_deref(),
        Some(if result.is_ok() { "after" } else { "before" })
    );
}

#[test]
fn provider_catalog_preserves_source_name_without_exporting_credentials() {
    let mut provider = crate::provider::Provider::with_id(
        "stable-source-id".into(),
        "XinDu-GPT · 我自己的备用配置".into(),
        json!({"auth":{"OPENAI_API_KEY":"synthetic-secret-must-not-be-exported"},"config":"model='demo'"}),
        None,
    );
    provider.notes = Some("private notes are not catalog metadata".into());
    let before = ProviderCatalogEntry::of(EnvironmentTool::Codex, &provider).unwrap();
    let serialized = serde_json::to_value(&before).unwrap();
    assert_eq!(serialized["name"], provider.name);
    assert_eq!(serialized.as_object().unwrap().len(), 4);
    assert!(!serialized.to_string().contains("synthetic-secret"));
    assert!(!serialized.to_string().contains("private notes"));
    provider.name = "改名后的供应商".into();
    let after = ProviderCatalogEntry::of(EnvironmentTool::Codex, &provider).unwrap();
    assert_eq!(before.id, after.id);
    assert_ne!(before.name, after.name);
    provider.name.clear();
    assert!(ProviderCatalogEntry::of(EnvironmentTool::Codex, &provider).is_err());
}

#[test]
fn parallel_changes_to_same_tool_commit_matching_file_and_pointer() {
    let dir = tempfile::tempdir().unwrap();
    let context = context(dir.path());
    std::thread::scope(|scope| {
        for id in ["same-tool-a", "same-tool-b"] {
            let context = &context;
            scope.spawn(move || write(context, EnvironmentTool::Claude, id).unwrap());
        }
    });
    let pointer = EnvironmentWrite::begin(&context, EnvironmentTool::Claude)
        .unwrap()
        .current_provider()
        .unwrap()
        .unwrap();
    let live: Value = serde_json::from_slice(
        &fs::read(
            context
                .directory(EnvironmentTool::Claude)
                .join("settings.json"),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(live["env"]["ANTHROPIC_AUTH_TOKEN"], pointer);
}

#[test]
fn separate_stores_do_not_share_locks_or_persist_absolute_paths_as_app_names() {
    let dir = tempfile::tempdir().unwrap();
    let a = context(&dir.path().join("a"));
    let b = context(&dir.path().join("b"));
    let first = EnvironmentWrite::begin(&a, EnvironmentTool::Claude).unwrap();
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            write(&b, EnvironmentTool::Claude, "independent").unwrap();
            sender.send(()).unwrap();
        });
        let result = receiver.recv_timeout(std::time::Duration::from_secs(10));
        // Release even on failure, so an incorrect global lock cannot leave
        // this test process permanently blocked while reporting the failure.
        drop(first);
        assert!(result.is_ok());
    });
    let state = state::load(&b.device_store()).unwrap();
    assert_eq!(
        state.apps.keys().map(String::as_str).collect::<Vec<_>>(),
        vec!["claude"]
    );
}
