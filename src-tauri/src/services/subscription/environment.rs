//! File-backed official quota reads for an explicit execution target.
//! Never invokes a CLI, refreshes credentials, or falls back to host keychains.

use std::path::Path;

use crate::execution_environment::{EnvironmentContext, EnvironmentTool, EnvironmentWrite};

use super::{CredentialStatus, SubscriptionQuota};

enum Credentials {
    Claude(Option<String>, CredentialStatus, Option<String>),
    Codex(super::CodexCredentials),
}

pub(crate) async fn get_environment_claude_account_quota(
    slot: Option<crate::services::claude_account::snapshot::store::Slot>,
    account: String,
) -> Result<super::ClaudeAccountQuota, String> {
    use crate::services::claude_account::snapshot::{
        self,
        store::{CredentialStore, FileStore},
    };
    let missing = || super::ClaudeAccountQuota {
        quota: SubscriptionQuota::not_found("claude"),
        plan: None,
    };
    let Some(slot) = slot else {
        return Ok(missing());
    };
    let slot_before = slot.clone();
    let account_before = account.clone();
    let found = tokio::task::spawn_blocking(move || {
        if snapshot::resolve_slot(&account_before, &slot_before, &FileStore, || None).is_none() {
            return Ok::<_, String>(None);
        }
        let secret = FileStore.read(&slot_before).map_err(|e| e.to_string())?;
        Ok(secret.map(|secret| {
            let profile = std::fs::read(slot_before.global_config())
                .ok()
                .and_then(|bytes| serde_json::from_slice(&bytes).ok());
            let plan = snapshot::login_plan(&secret, profile.as_ref());
            (secret, plan)
        }))
    })
    .await
    .map_err(|_| "账号凭据读取任务失败".to_owned())??;
    let Some((secret, plan)) = found else {
        return Ok(missing());
    };
    let before = secret.fingerprint();
    let (token, status, message) =
        super::parse_claude_credentials_json(&String::from_utf8_lossy(&secret.to_bytes()));
    let result = query_credentials(Credentials::Claude(token, status, message)).await;
    let unchanged = tokio::task::spawn_blocking(move || {
        snapshot::resolve_slot(&account, &slot, &FileStore, || None).is_some()
            && FileStore
                .read(&slot)
                .ok()
                .flatten()
                .is_some_and(|after| after.fingerprint() == before)
    })
    .await
    .map_err(|_| "账号凭据校验任务失败".to_owned())?;
    if !unchanged {
        return Ok(super::ClaudeAccountQuota {
            quota: SubscriptionQuota::error(
                "claude",
                CredentialStatus::ParseError,
                "查询期间账号登录已变化，请重试".into(),
            ),
            plan: None,
        });
    }
    Ok(super::ClaudeAccountQuota {
        quota: result?,
        plan: Some(plan),
    })
}

pub(crate) async fn get_environment_codex_account_quota(
    context: &EnvironmentContext,
    manager: &crate::proxy::providers::codex_oauth_auth::CodexOAuthManager,
    account: Option<String>,
) -> Result<SubscriptionQuota, String> {
    use crate::proxy::providers::codex_oauth_auth::CodexOAuthError;
    let account = match account {
        Some(id) => Some(id),
        None => manager.default_account_id().await,
    };
    let Some(account) = account else {
        return Ok(SubscriptionQuota::not_found("codex_oauth"));
    };
    let bundle = match manager
        .get_valid_token_bundle_in(&account, Some(context))
        .await
    {
        Ok(bundle) => bundle,
        Err(
            error @ (CodexOAuthError::NetworkError(_)
            | CodexOAuthError::TokenFetchFailed(_)
            | CodexOAuthError::IoError(_)),
        ) => return Err(error.to_string()),
        Err(error) => {
            return Ok(SubscriptionQuota::error(
                "codex_oauth",
                CredentialStatus::Expired,
                error.to_string(),
            ))
        }
    };
    // This is an account-scoped query, including accounts not currently in use.
    // Reuse the original protocol without the legacy global routing observer.
    let (usage, resets) = tokio::join!(
        super::query_codex_usage(
            &bundle.access_token,
            Some(&bundle.chatgpt_account_id),
            "codex_oauth",
            "官方账号登录已失效，请重新登录"
        ),
        super::query_codex_reset_credits(&bundle.access_token, Some(&bundle.chatgpt_account_id))
    );
    let mut quota = usage?;
    if quota.success {
        quota.reset_credits = resets;
    }
    Ok(quota)
}

fn read_text(path: &Path) -> Result<Option<String>, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        // Error details can contain directory names, but never echo file text.
        Err(_) => Err("无法读取所选环境的登录文件".into()),
    }
}

fn read_credentials(
    context: &EnvironmentContext,
    tool: EnvironmentTool,
) -> Result<Credentials, String> {
    // Hold the same lock as switching while reading. A view must not finish a
    // pending credential switch as a side effect of an automatic quota query.
    let read = EnvironmentWrite::inspect(context, tool).map_err(|e| e.to_string())?;
    let directory = context.directory(tool);
    for name in match tool {
        EnvironmentTool::Claude => vec![".credentials.json"],
        EnvironmentTool::Codex => vec!["config.toml", "auth.json"],
    } {
        read.validate_file(&directory.join(name))
            .map_err(|e| e.to_string())?;
    }
    match tool {
        EnvironmentTool::Claude => match read_text(&directory.join(".credentials.json"))? {
            Some(text) => {
                let (token, status, message) = super::parse_claude_credentials_json(&text);
                Ok(Credentials::Claude(token, status, message))
            }
            None => Ok(Credentials::Claude(None, CredentialStatus::NotFound, None)),
        },
        EnvironmentTool::Codex => {
            let config = read_text(&directory.join("config.toml"))?.unwrap_or_default();
            // Codex file credentials must not be mistaken for the login in a
            // Linux keyring. Do not use a Windows keychain on behalf of WSL.
            if !config.trim().is_empty() && config.parse::<toml_edit::DocumentMut>().is_err() {
                return Err("所选环境的 Codex 配置无法解析，未查询额度".into());
            }
            match crate::codex_config::codex_config_auth_store_mode(&config) {
                crate::codex_config::CodexAuthStoreMode::File => {}
                _ => {
                    return Err(
                        "此 Codex 环境未明确使用文件登录，暂不支持该凭据存储方式的额度查询".into(),
                    )
                }
            }
            match read_text(&directory.join("auth.json"))? {
                Some(text) => Ok(Credentials::Codex(super::parse_codex_credentials_json(
                    &text,
                ))),
                None => Ok(Credentials::Codex((
                    None,
                    None,
                    CredentialStatus::NotFound,
                    None,
                ))),
            }
        }
    }
}

pub(crate) async fn get_environment_quota(
    context: &EnvironmentContext,
    tool: EnvironmentTool,
) -> Result<SubscriptionQuota, String> {
    get_with_query(context, tool, query_credentials).await
}

/// Read only the plan paired with this target's login; never consult the host
/// account manager or refresh the login to obtain a display label.
pub(crate) fn read_environment_claude_plan(
    context: &EnvironmentContext,
) -> Result<Option<crate::services::claude_account::AccountPlan>, String> {
    use crate::execution_environment::{canonical_existing_ancestor, path_key};
    let tool = EnvironmentTool::Claude;
    let read = EnvironmentWrite::inspect(context, tool).map_err(|e| e.to_string())?;
    let directory = context.directory(tool);
    let credential = directory.join(".credentials.json");
    read.validate_file(&credential).map_err(|e| e.to_string())?;
    let Some(json) = read_text(&credential)? else {
        return Ok(None);
    };
    let parent = if path_key(directory) == path_key(&context.home().join(".claude")) {
        context.home()
    } else {
        directory
    };
    let profile_path = parent.join(".claude.json");
    let resolved_parent = canonical_existing_ancestor(parent).map_err(|e| e.to_string())?;
    let resolved_profile = canonical_existing_ancestor(&profile_path).map_err(|e| e.to_string())?;
    if resolved_profile.parent().map(path_key) != Some(path_key(&resolved_parent)) {
        return Err("所选环境的 Claude 资料文件指向其他目录，未读取套餐".into());
    }
    let profile = read_text(&profile_path)?
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok());
    Ok(super::plan_from_credentials_json(&json, profile.as_ref()))
}

async fn get_with_query<F, Fut>(
    context: &EnvironmentContext,
    tool: EnvironmentTool,
    query: F,
) -> Result<SubscriptionQuota, String>
where
    F: FnOnce(Credentials) -> Fut,
    Fut: std::future::Future<Output = Result<SubscriptionQuota, String>>,
{
    // Release the file lock before HTTP. The result is checked again afterwards
    // so an in-flight request cannot publish the old account under a new login.
    let credentials = match read_off_runtime(context, tool).await {
        Ok(credentials) => credentials,
        Err(error) => {
            return Ok(SubscriptionQuota::error(
                tool.as_str(),
                CredentialStatus::ParseError,
                error,
            ))
        }
    };
    let fingerprint = fingerprint(&credentials);
    let result = query(credentials).await;

    let after = match read_off_runtime(context, tool).await {
        Ok(credentials) => credentials,
        Err(error) => {
            return Ok(SubscriptionQuota::error(
                tool.as_str(),
                CredentialStatus::ParseError,
                error,
            ))
        }
    };
    if fingerprint != self::fingerprint(&after) {
        // A deterministic identity change must clear keep-last-good snapshots;
        // a rejected transport promise would retain the old account's quota.
        return Ok(SubscriptionQuota::error(
            tool.as_str(),
            CredentialStatus::ParseError,
            "查询期间所选环境的登录发生变化，请重试".into(),
        ));
    }
    result
}

async fn query_credentials(credentials: Credentials) -> Result<SubscriptionQuota, String> {
    match credentials {
        Credentials::Claude(token, status, message) => {
            super::claude_quota_from((token, status, message)).await
        }
        Credentials::Codex((token, account, status, message)) => match status {
            CredentialStatus::NotFound => Ok(SubscriptionQuota::not_found("codex")),
            CredentialStatus::ParseError => Ok(SubscriptionQuota::error(
                "codex",
                CredentialStatus::ParseError,
                message.unwrap_or_else(|| "无法解析所选环境的 Codex 登录".into()),
            )),
            CredentialStatus::Valid
            | CredentialStatus::Expired
            | CredentialStatus::RefreshPending => {
                let token = token.ok_or_else(|| "所选环境缺少登录令牌".to_owned())?;
                // Query-only variant: the legacy wrapper also updates global
                // proxy quota protection, which has no environment identity.
                let (quota, resets) = tokio::join!(
                    super::query_codex_usage(
                        &token,
                        account.as_deref(),
                        "codex",
                        "请在所选环境中重新登录 Codex CLI"
                    ),
                    super::query_codex_reset_credits(&token, account.as_deref())
                );
                let mut quota = quota?;
                if quota.success {
                    quota.reset_credits = resets;
                }
                Ok(quota)
            }
        },
    }
}

async fn read_off_runtime(
    context: &EnvironmentContext,
    tool: EnvironmentTool,
) -> Result<Credentials, String> {
    let context = context.clone();
    tokio::task::spawn_blocking(move || read_credentials(&context, tool))
        .await
        .map_err(|_| "读取所选环境登录的后台任务失败".to_owned())?
}

pub(crate) fn as_usage(quota: SubscriptionQuota) -> crate::provider::UsageResult {
    crate::provider::UsageResult {
        success: quota.success,
        error: if quota.success {
            None
        } else {
            quota
                .error
                .or(quota.credential_message)
                .or_else(|| Some("所选环境未登录官方账号".into()))
        },
        data: if quota.success {
            Some(
                quota
                    .tiers
                    .into_iter()
                    .map(|tier| crate::provider::UsageData {
                        pace_window: tier.pace_window,
                        plan_name: Some(tier.name),
                        remaining: Some(100.0 - tier.utilization),
                        remaining_kind: None,
                        total: Some(100.0),
                        used: Some(tier.utilization),
                        unit: Some("%".into()),
                        is_valid: Some(true),
                        invalid_message: None,
                        extra: tier.resets_at,
                    })
                    .collect(),
            )
        } else {
            None
        },
    }
}

fn fingerprint(credentials: &Credentials) -> String {
    // Only an in-memory digest, never persisted or logged.
    let value = match credentials {
        Credentials::Claude(token, status, _) => serde_json::json!([token, status]),
        Credentials::Codex((token, account, status, _)) => {
            serde_json::json!([token, account, status])
        }
    };
    crate::live::engine::sha256_hex(value.to_string().as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::execution_environment::EnvironmentId;
    use serde_json::json;
    use std::fs;

    fn context(root: &Path) -> EnvironmentContext {
        EnvironmentContext::new(
            EnvironmentId::Windows,
            root.join("home"),
            root.join("home/.claude"),
            root.join("home/.codex"),
            root.join("state"),
        )
        .unwrap()
    }

    fn write_codex(context: &EnvironmentContext, token: &str) {
        let dir = context.directory(EnvironmentTool::Codex);
        fs::create_dir_all(dir).unwrap();
        fs::write(
            dir.join("config.toml"),
            "cli_auth_credentials_store = 'file'\n",
        )
        .unwrap();
        fs::write(dir.join("auth.json"), json!({"auth_mode":"chatgpt","tokens":{"access_token":token,"account_id":format!("account-{token}")}}).to_string()).unwrap();
    }

    #[test]
    fn environment_quota_credentials_never_fall_back_to_other_target() {
        let dir = tempfile::tempdir().unwrap();
        let first = context(&dir.path().join("first"));
        let second = context(&dir.path().join("second"));
        write_codex(&first, "synthetic-first");
        write_codex(&second, "synthetic-second");
        let Credentials::Codex((token, account, _, _)) =
            read_credentials(&second, EnvironmentTool::Codex).unwrap()
        else {
            panic!("Codex");
        };
        assert_eq!(token.as_deref(), Some("synthetic-second"));
        assert_eq!(account.as_deref(), Some("account-synthetic-second"));
        fs::remove_file(second.directory(EnvironmentTool::Codex).join("auth.json")).unwrap();
        assert!(matches!(
            read_credentials(&second, EnvironmentTool::Codex).unwrap(),
            Credentials::Codex((None, None, CredentialStatus::NotFound, _))
        ));
        assert!(!second.device_store().state_path().exists());
    }

    #[test]
    fn environment_quota_rejects_keyring_unknown_and_malformed_config() {
        let dir = tempfile::tempdir().unwrap();
        let context = context(dir.path());
        write_codex(&context, "synthetic");
        let file = context
            .directory(EnvironmentTool::Codex)
            .join("config.toml");
        for text in [
            "cli_auth_credentials_store = 'keyring'",
            "cli_auth_credentials_store = 'auto'",
            "cli_auth_credentials_store = 'ephemeral'",
            "cli_auth_credentials_store = 'unrecognized'",
            "[ broken",
        ] {
            fs::write(&file, text).unwrap();
            assert!(read_credentials(&context, EnvironmentTool::Codex).is_err());
            assert_eq!(fs::read_to_string(&file).unwrap(), text);
        }
    }

    #[test]
    fn environment_claude_plan_uses_only_paired_login_and_profile_without_writes() {
        let root = tempfile::tempdir().unwrap();
        let source = context(root.path());
        assert_eq!(read_environment_claude_plan(&source).unwrap(), None);
        assert!(!source.home().exists());
        let directory = source.directory(EnvironmentTool::Claude);
        fs::create_dir_all(directory).unwrap();
        let credentials = directory.join(".credentials.json");
        fs::write(&credentials, r#"{"claudeAiOauth":{"accessToken":"synthetic","refreshToken":"synthetic-refresh","subscriptionType":"max"},"organizationUuid":"org-one"}"#).unwrap();
        let profile = source.home().join(".claude.json");
        let profile_text = r#"{"oauthAccount":{"accountUuid":"account-one","organizationUuid":"org-one","planDisplayName":"Paired Plan"}}"#;
        fs::write(&profile, profile_text).unwrap();
        let plan = read_environment_claude_plan(&source).unwrap().unwrap();
        assert_eq!(plan.subscription_type.as_deref(), Some("max"));
        assert_eq!(plan.display_name.as_deref(), Some("Paired Plan"));
        fs::write(&profile, profile_text.replace("org-one", "org-other")).unwrap();
        let other = read_environment_claude_plan(&source).unwrap().unwrap();
        assert_eq!(other.display_name, None);
        assert_eq!(other.subscription_type.as_deref(), Some("max"));
        fs::write(&profile, profile_text).unwrap();
        fs::remove_file(&credentials).unwrap();
        assert_eq!(read_environment_claude_plan(&source).unwrap(), None);
        assert_eq!(fs::read_to_string(&profile).unwrap(), profile_text);
        assert!(!source.device_store().state_path().exists());
    }

    #[test]
    fn environment_quota_claude_file_and_missing_credentials_are_read_only() {
        let dir = tempfile::tempdir().unwrap();
        let context = context(dir.path());
        assert!(matches!(
            read_credentials(&context, EnvironmentTool::Claude).unwrap(),
            Credentials::Claude(None, CredentialStatus::NotFound, _)
        ));
        let file = context
            .directory(EnvironmentTool::Claude)
            .join(".credentials.json");
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        let text = json!({"claudeAiOauth":{"accessToken":"synthetic-claude","expiresAt":4102444800000_i64}}).to_string();
        fs::write(&file, &text).unwrap();
        let Credentials::Claude(token, _, _) =
            read_credentials(&context, EnvironmentTool::Claude).unwrap()
        else {
            panic!("Claude");
        };
        assert_eq!(token.as_deref(), Some("synthetic-claude"));
        assert_eq!(fs::read_to_string(file).unwrap(), text);
        assert!(!context.device_store().state_path().exists());
    }

    #[test]
    fn environment_quota_login_change_changes_fingerprint() {
        let dir = tempfile::tempdir().unwrap();
        let context = context(dir.path());
        write_codex(&context, "first");
        let before = fingerprint(&read_credentials(&context, EnvironmentTool::Codex).unwrap());
        write_codex(&context, "second");
        assert_ne!(
            before,
            fingerprint(&read_credentials(&context, EnvironmentTool::Codex).unwrap())
        );
    }

    #[tokio::test]
    async fn environment_quota_no_login_returns_no_quota_without_network_or_writes() {
        let dir = tempfile::tempdir().unwrap();
        let context = context(dir.path());
        let result = get_environment_quota(&context, EnvironmentTool::Claude)
            .await
            .unwrap();
        assert!(!result.success);
        assert!(matches!(
            result.credential_status,
            CredentialStatus::NotFound
        ));
        assert!(result.tiers.is_empty());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn environment_quota_discards_success_when_login_changes_during_request() {
        let dir = tempfile::tempdir().unwrap();
        let context = context(dir.path());
        write_codex(&context, "synthetic-before");
        let source = &context;
        let result = get_with_query(&context, EnvironmentTool::Codex, |credentials| async move {
            assert!(matches!(credentials, Credentials::Codex((Some(ref token), _, _, _)) if token == "synthetic-before"));
            write_codex(source, "synthetic-after");
            let mut quota = SubscriptionQuota::not_found("codex");
            quota.success = true;
            quota.credential_status = CredentialStatus::Valid;
            Ok(quota)
        }).await.unwrap();
        assert!(!result.success);
        assert!(matches!(
            result.credential_status,
            CredentialStatus::ParseError
        ));
        assert!(result.error.unwrap().contains("登录发生变化"));
        assert!(!context.device_store().state_path().exists());
    }

    #[tokio::test]
    async fn environment_quota_unchanged_login_preserves_windows_and_wsl_period_shape() {
        let dir = tempfile::tempdir().unwrap();
        let context = context(dir.path());
        write_codex(&context, "synthetic-current");
        let result = get_with_query(&context, EnvironmentTool::Codex, |_| async {
            Ok(serde_json::from_value(json!({"tool":"codex","credentialStatus":"valid","credentialMessage":null,"success":true,"tiers":[{"name":"five_hour","utilization":22.0,"resetsAt":null},{"name":"seven_day","utilization":41.0,"resetsAt":null}],"extraUsage":null,"error":null,"queriedAt":1})).unwrap())
        }).await.unwrap();
        assert!(result.success);
        assert_eq!(result.tiers.len(), 2);
        assert_eq!(result.tiers[0].name, "five_hour");
        assert_eq!(result.tiers[1].name, "seven_day");
        assert!(!context.device_store().state_path().exists());
    }

    #[tokio::test]
    async fn environment_quota_unsupported_store_clears_old_quota_without_querying() {
        let dir = tempfile::tempdir().unwrap();
        let context = context(dir.path());
        write_codex(&context, "synthetic");
        fs::write(
            context
                .directory(EnvironmentTool::Codex)
                .join("config.toml"),
            "cli_auth_credentials_store = 'keyring'",
        )
        .unwrap();
        let result = get_with_query(&context, EnvironmentTool::Codex, |_| async {
            panic!("must not query unsupported credentials")
        })
        .await
        .unwrap();
        assert!(!result.success);
        assert!(matches!(
            result.credential_status,
            CredentialStatus::ParseError
        ));
        assert!(result.tiers.is_empty());
    }

    #[test]
    fn environment_quota_pending_switch_does_not_finish_or_read_credentials() {
        use crate::mode::state::{self, Pending, PendingTarget};
        let dir = tempfile::tempdir().unwrap();
        let context = context(dir.path());
        write_codex(&context, "synthetic-before");
        state::set_pending(
            &context.device_store(),
            "codex",
            Some(Pending {
                op: "switch".into(),
                files: vec![],
                target: PendingTarget::pointer(Some("new-provider".into())),
                published: true,
            }),
        )
        .unwrap();
        let before = fs::read(context.device_store().state_path()).unwrap();
        assert!(read_credentials(&context, EnvironmentTool::Codex).is_err());
        assert_eq!(
            fs::read(context.device_store().state_path()).unwrap(),
            before
        );
    }

    #[test]
    fn environment_quota_preserves_official_periods_in_usage_shape() {
        let quota: SubscriptionQuota = serde_json::from_value(json!({"tool":"claude","credentialStatus":"valid","credentialMessage":null,"success":true,"tiers":[{"name":"five_hour","utilization":34.0,"resetsAt":"2027-01-01T12:00:00Z"},{"name":"seven_day","utilization":58.0,"resetsAt":"2027-01-05T12:00:00Z"}],"extraUsage":null,"error":null,"queriedAt":1})).unwrap();
        let usage = as_usage(quota);
        let data = usage.data.unwrap();
        assert_eq!(data[0].plan_name.as_deref(), Some("five_hour"));
        assert_eq!(data[0].remaining, Some(66.0));
        assert_eq!(data[1].plan_name.as_deref(), Some("seven_day"));
        assert_eq!(data[1].extra.as_deref(), Some("2027-01-05T12:00:00Z"));
        let missing = as_usage(SubscriptionQuota::not_found("codex"));
        assert!(!missing.success);
        assert!(missing.data.is_none());
        assert!(missing.error.is_some());
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "Requires dedicated CC_SWITCH_TEST_WSL_ROOT"]
    fn environment_quota_actual_wsl_credentials_stay_separate_from_windows() {
        let base = std::path::PathBuf::from(
            std::env::var_os("CC_SWITCH_TEST_WSL_ROOT").expect("isolated WSL test root"),
        );
        assert!(base
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with(".brimdeck-environment-tests"));
        let location = crate::execution_environment::wsl_location(&base)
            .unwrap()
            .unwrap();
        fs::create_dir_all(&base).unwrap();
        let temporary = tempfile::Builder::new()
            .prefix("quota-")
            .tempdir_in(&base)
            .unwrap();
        let host_dir = tempfile::tempdir().unwrap();
        let host = context(host_dir.path());
        let wsl = EnvironmentContext::new(
            EnvironmentId::wsl(&location.distribution, &location.user).unwrap(),
            location.home,
            temporary.path().join(".claude"),
            temporary.path().join(".codex"),
            host_dir.path().join("state"),
        )
        .unwrap();
        write_codex(&host, "synthetic-windows");
        write_codex(&wsl, "synthetic-wsl");
        let Credentials::Codex((token, _, _, _)) =
            read_credentials(&wsl, EnvironmentTool::Codex).unwrap()
        else {
            panic!("Codex");
        };
        assert_eq!(token.as_deref(), Some("synthetic-wsl"));
        fs::remove_file(wsl.directory(EnvironmentTool::Codex).join("auth.json")).unwrap();
        assert!(matches!(
            read_credentials(&wsl, EnvironmentTool::Codex).unwrap(),
            Credentials::Codex((None, _, CredentialStatus::NotFound, _))
        ));
        let Credentials::Codex((token, _, _, _)) =
            read_credentials(&host, EnvironmentTool::Codex).unwrap()
        else {
            panic!("Codex");
        };
        assert_eq!(token.as_deref(), Some("synthetic-windows"));
    }
}
