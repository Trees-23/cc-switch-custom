//! Explicit-target terminal launch. Credentials stay in private files or the
//! terminal's environment; they never become wsl.exe arguments.
use super::*;
use crate::execution_environment::registry::EnvironmentSelection;
use crate::execution_environment::{EnvironmentContext, EnvironmentId, EnvironmentTool};
use crate::services::provider::environment::TerminalInput;

#[tauri::command]
pub async fn open_environment_provider_terminal(
    state: State<'_, crate::store::AppState>,
    environment: EnvironmentSelection,
    tool: EnvironmentTool,
    id: String,
    cwd: Option<String>,
    skip_permissions: Option<bool>,
    extra_args: Option<String>,
) -> Result<bool, String> {
    let input = crate::commands::run_db_task(&state, move |state| {
        crate::commands::execution_environment::with_environment(
            state,
            environment,
            tool,
            |source| source.terminal_input(&id),
        )
    })
    .await?;
    tokio::task::spawn_blocking(move || {
        launch_captured(input, cwd, skip_permissions.unwrap_or(false), extra_args)
    })
    .await
    .map_err(|_| "环境终端准备任务失败".to_owned())??;
    Ok(true)
}

pub(crate) fn cli_path(context: &EnvironmentContext, path: &Path) -> Result<String, String> {
    match context.id() {
        EnvironmentId::Windows => Ok(path.to_string_lossy().into_owned()),
        EnvironmentId::Wsl { distribution, .. } => {
            let raw = path.to_string_lossy().replace('\\', "/");
            let raw = raw
                .strip_prefix("//?/UNC/")
                .map(|v| format!("//{v}"))
                .unwrap_or(raw);
            let parts: Vec<_> = raw.splitn(5, '/').collect();
            if parts.len() != 5
                || !["wsl$", "wsl.localhost"]
                    .iter()
                    .any(|server| parts[2].eq_ignore_ascii_case(server))
                || !parts[3].eq_ignore_ascii_case(distribution)
            {
                return Err("终端路径不属于所选 WSL 发行版".into());
            }
            Ok(format!("/{}", parts[4]))
        }
    }
}

fn wsl_command(context: &EnvironmentContext) -> Result<std::process::Command, String> {
    let EnvironmentId::Wsl { distribution, user } = context.id() else {
        return Err("未选择 WSL 环境".into());
    };
    let mut command = std::process::Command::new("wsl.exe");
    command.args(["--distribution", distribution, "--user", user, "--exec"]);
    #[cfg(windows)]
    command.creation_flags(CREATE_NO_WINDOW);
    Ok(command)
}

fn wsl_checked(context: &EnvironmentContext, args: &[&str]) -> Result<(), String> {
    let output = wsl_command(context)?
        .args(args)
        .output()
        .map_err(|_| "无法启动所选 WSL".to_owned())?;
    if !output.status.success() {
        return Err("所选 WSL 的终端目录准备失败".into());
    }
    Ok(())
}

fn script_text(launch: &ProviderLaunch, cwd: &str, files: &[String]) -> Result<String, String> {
    let mut script = String::from("#!/usr/bin/env bash\nset -e\n");
    let cleanup = files
        .iter()
        .map(|path| shell_single_quote(path))
        .collect::<Vec<_>>()
        .join(" ");
    script.push_str(&format!(
        "trap {} EXIT\n",
        shell_single_quote(&format!("rm -f -- {cleanup}"))
    ));
    script.push_str(&format!("cd -- {}\n", shell_single_quote(cwd)));
    for (name, value) in &launch.env {
        if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Err("无效终端环境变量名".into());
        }
        match value {
            Some(value) => {
                script.push_str(&format!("export {name}={}\n", shell_single_quote(value)))
            }
            None => script.push_str(&format!("unset {name}\n")),
        }
    }
    script.push_str("set +e\n");
    script.push_str(&shell_single_quote(launch.program));
    for argument in &launch.args {
        script.push(' ');
        script.push_str(&shell_single_quote(argument));
    }
    script.push_str("\nexit $?\n");
    Ok(script)
}

fn write_artifact(
    context: &EnvironmentContext,
    tool: EnvironmentTool,
    extension: &str,
    bytes: &[u8],
    files: &mut Vec<PathBuf>,
) -> Result<PathBuf, String> {
    let directory = context.directory(tool);
    let is_wsl = matches!(context.id(), EnvironmentId::Wsl { .. });
    let file = if is_wsl {
        let parent = directory.join(".cc-switch-terminals");
        let canonical = crate::execution_environment::canonical_existing_ancestor(&parent)
            .map_err(|e| e.to_string())?;
        let expected = crate::execution_environment::canonical_existing_ancestor(directory)
            .map_err(|e| e.to_string())?
            .join(".cc-switch-terminals");
        if crate::execution_environment::path_key(&canonical)
            != crate::execution_environment::path_key(&expected)
        {
            return Err("WSL 临时终端目录指向其他位置".into());
        }
        let linux = cli_path(context, &parent)?;
        wsl_checked(context, &["mkdir", "-p", "--", &linux])?;
        wsl_checked(context, &["chmod", "700", "--", &linux])?;
        parent.join(format!("{}.{}", uuid::Uuid::new_v4(), extension))
    } else {
        unique_temp_path("cc_switch_environment", extension)
    };
    crate::config::atomic_write_private(&file, bytes)
        .map_err(|_| "无法写入私有终端配置".to_owned())?;
    if is_wsl {
        wsl_checked(context, &["chmod", "600", "--", &cli_path(context, &file)?])?;
    }
    files.push(file.clone());
    Ok(file)
}

fn launch_captured(
    input: TerminalInput,
    cwd: Option<String>,
    skip: bool,
    extra: Option<String>,
) -> Result<(), String> {
    let args = split_launch_args(extra.as_deref().unwrap_or_default())?;
    let context = &input.context;
    let directory = context.directory(input.tool);
    let mut files = Vec::new();
    let is_wsl = matches!(context.id(), EnvironmentId::Wsl { .. });
    let result = (|| {
        let config_directory = cli_path(context, directory)?;
        let mut launch = if input.tool == EnvironmentTool::Claude {
            // Reuse the original neutralization of keys owned by the previous
            // provider, without reading the host's default settings.
            let env =
                extract_env_vars_from_config(&input.provider.settings_config, &AppType::Claude);
            let path = write_artifact(context, input.tool, "json", b"{}", &mut files)?;
            write_claude_config(&path, &env, &input.provider.name, &input.claude_drops)?;
            if is_wsl {
                wsl_checked(context, &["chmod", "600", "--", &cli_path(context, &path)?])?;
            }
            let mut launch = claude_account_terminal_launch(Some(directory.to_path_buf()));
            launch.env.retain(|(key, _)| *key != "CLAUDE_CONFIG_DIR");
            launch
                .env
                .push(("CLAUDE_CONFIG_DIR", Some(config_directory)));
            launch.args = vec!["--settings".into(), cli_path(context, &path)?];
            // Windows batch receives a path, not a credential.
            launch
                .batch_vars
                .push(("CC_SWITCH_ENV_SETTINGS", cli_path(context, &path)?));
            launch.batch_command = "call claude --settings \"%CC_SWITCH_ENV_SETTINGS%\"".into();
            launch
        } else {
            let mut plan =
                crate::services::provider::codex_terminal::terminal_launch_in_environment(
                    &input.provider,
                    input.live["config"].as_str().unwrap_or_default(),
                    input.current,
                    &config_directory,
                )?;
            if let Some(bytes) = plan.catalog {
                let path = write_artifact(context, input.tool, "json", &bytes, &mut files)?;
                plan.overrides
                    .push(crate::services::provider::codex_terminal::catalog_override(
                        &cli_path(context, &path)?,
                    ));
            }
            // WSL has no cmd.exe quoting restrictions. Construct its arguments
            // directly; the values are written only to its private script.
            if is_wsl {
                let mut launch = claude_account_terminal_launch(None);
                launch.program = "codex";
                launch.env = plan.env;
                launch.args = plan
                    .overrides
                    .into_iter()
                    .flat_map(|value| ["-c".into(), value])
                    .collect();
                launch
            } else {
                codex_launch(&input.provider.name, plan.overrides, plan.env, Vec::new())?
            }
        };
        if skip {
            launch.skip_permissions();
        }
        if is_wsl {
            // Avoid the Windows-specific argument filter inside append_user_args.
            launch.args.extend(args);
            let cwd = match cwd.filter(|v| !v.trim().is_empty()) {
                None => cli_path(context, context.home())?,
                Some(cwd) if cwd.starts_with('/') => cwd,
                Some(cwd) if cwd.starts_with("\\\\") => cli_path(context, Path::new(&cwd))?,
                Some(cwd) => {
                    let output = wsl_command(context)?
                        .args(["wslpath", "-a", "-u", &cwd])
                        .output()
                        .map_err(|_| "无法转换 WSL 工作目录".to_owned())?;
                    if !output.status.success() {
                        return Err("无法转换 WSL 工作目录".into());
                    }
                    String::from_utf8(output.stdout)
                        .map_err(|_| "WSL 工作目录不是 UTF-8".to_owned())?
                        .trim()
                        .to_owned()
                }
            };
            wsl_checked(context, &["test", "-d", &cwd])?;
            let script = write_artifact(context, input.tool, "sh", b"", &mut files)?;
            let linux_files = files
                .iter()
                .map(|file| cli_path(context, file))
                .collect::<Result<Vec<_>, _>>()?;
            let text = script_text(&launch, &cwd, &linux_files)?;
            crate::config::atomic_write_private(&script, text.as_bytes())
                .map_err(|_| "无法写入 WSL 终端脚本".to_owned())?;
            wsl_checked(
                context,
                &["chmod", "600", "--", &cli_path(context, &script)?],
            )?;
            let EnvironmentId::Wsl { distribution, user } = context.id() else {
                unreachable!()
            };
            let mut wrapper = claude_account_terminal_launch(None);
            wrapper.program = "wsl";
            wrapper.env.clear();
            wrapper.batch_vars = vec![
                ("CC_SWITCH_ENV_DISTRO", distribution.clone()),
                ("CC_SWITCH_ENV_USER", user.clone()),
                ("CC_SWITCH_ENV_SCRIPT", cli_path(context, &script)?),
            ];
            wrapper.batch_command = "wsl.exe --distribution \"%CC_SWITCH_ENV_DISTRO%\" --user \"%CC_SWITCH_ENV_USER%\" --exec bash -il \"%CC_SWITCH_ENV_SCRIPT%\"".into();
            launch_provider_terminal(&wrapper, None)
        } else {
            launch.append_user_args(args)?;
            launch.cleanup = files.clone();
            let cwd = resolve_launch_cwd(cwd)?;
            if cwd
                .as_ref()
                .is_some_and(|path| crate::config::is_wsl_path(path))
            {
                return Err("Windows 终端不能使用 WSL 工作目录".into());
            }
            launch_provider_terminal(&launch, cwd.as_deref())
        }
    })();
    if result.is_err() {
        for file in files {
            let _ = std::fs::remove_file(file);
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn environment_terminal_script_quotes_values_and_cleans_only_its_own_artifacts() {
        let mut launch = claude_account_terminal_launch(None);
        launch.env = vec![
            ("CLAUDE_CONFIG_DIR", Some("/home/user/space ' dir".into())),
            ("ANTHROPIC_API_KEY", None),
        ];
        launch.args = vec!["--model".into(), "test; touch /unexpected".into()];
        let script = script_text(
            &launch,
            "/home/user/project with spaces",
            &["/home/user/owned.sh".into()],
        )
        .unwrap();
        assert!(script.contains("unset ANTHROPIC_API_KEY"));
        assert!(script.contains("'test; touch /unexpected'"));
        assert!(!script.contains("rm -rf"));
        assert!(!script.contains("wsl.exe"));
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "Requires dedicated CC_SWITCH_TEST_WSL_ROOT"]
    fn environment_terminal_script_runs_in_actual_wsl_without_switching_windows() {
        let root = PathBuf::from(
            std::env::var_os("CC_SWITCH_TEST_WSL_ROOT").expect("explicit WSL test root"),
        );
        assert!(root
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with(".brimdeck-environment-tests"));
        std::fs::create_dir_all(&root).unwrap();
        let fixture = tempfile::tempdir_in(&root).unwrap();
        let state = tempfile::tempdir().unwrap();
        let location = crate::execution_environment::wsl_location(&root)
            .unwrap()
            .unwrap();
        let context = EnvironmentContext::new(
            EnvironmentId::wsl(&location.distribution, &location.user).unwrap(),
            location.home,
            fixture.path().join(".claude"),
            fixture.path().join(".codex"),
            state.path().to_path_buf(),
        )
        .unwrap();
        let mut launch = claude_account_terminal_launch(None);
        launch.program = "/bin/sh";
        let report = fixture.path().join("report.txt");
        let linux_report = cli_path(&context, &report).unwrap();
        let expected = cli_path(&context, context.directory(EnvironmentTool::Codex)).unwrap();
        launch.env = vec![
            ("CODEX_HOME", Some(expected.clone())),
            ("SYNTHETIC_TOKEN", Some("synthetic' & $value".into())),
        ];
        launch.args = vec![
            "-c".into(),
            format!(
                "printf '%s\\n' \"$CODEX_HOME\" \"$SYNTHETIC_TOKEN\" > {}",
                shell_single_quote(&linux_report)
            ),
        ];
        let script = fixture.path().join("owned.sh");
        let linux_script = cli_path(&context, &script).unwrap();
        std::fs::write(
            &script,
            script_text(
                &launch,
                &cli_path(&context, fixture.path()).unwrap(),
                &[linux_script.clone()],
            )
            .unwrap(),
        )
        .unwrap();
        wsl_checked(&context, &["bash", &linux_script]).unwrap();
        let report = std::fs::read_to_string(report).unwrap();
        assert_eq!(
            report.lines().collect::<Vec<_>>(),
            vec![expected.as_str(), "synthetic' & $value"]
        );
        assert!(!script.exists());
        assert!(cli_path(
            &context,
            Path::new("\\\\wsl.localhost\\OtherDistribution\\home\\user\\file")
        )
        .is_err());
    }
}
