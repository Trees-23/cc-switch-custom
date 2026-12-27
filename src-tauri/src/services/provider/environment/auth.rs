//! Reuses Claude's original move/refresh-lock/recovery engine with an explicit
//! default slot. The global account vault is shared; live login and journal are not.
use super::*;
use crate::services::claude_account::{self, snapshot};
use snapshot::store::{CredentialStore, FileStore, Secret, Slot};
use std::path::Path;

pub(crate) fn pending(context: &EnvironmentContext) -> Result<bool, AppError> {
    use crate::execution_environment::{canonical_existing_ancestor as canonical, path_key};
    let data = context.device_store().file("claude-auth");
    if canonical(&data)?.parent().map(path_key)
        != Some(path_key(&canonical(&context.device_store().file(""))?))
    {
        return Err(AppError::Message("官方登录恢复目录指向其他环境".into()));
    }
    let path = context
        .device_store()
        .file("claude-auth/claude-account-snapshot.json");
    if canonical(&path)?.parent().map(path_key) != Some(path_key(&canonical(&data)?)) {
        return Err(AppError::Message("官方登录恢复记录指向其他目录".into()));
    }
    let Some(bytes) = read_current(&path)? else {
        return Ok(false);
    };
    let state: snapshot::State = serde_json::from_slice(&bytes)
        .map_err(|_| AppError::Message("该环境的官方登录恢复记录损坏，已停止操作".into()))?;
    Ok(state.journal.is_some())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::provider::environment::tests::{fixture, service};
    use serde_json::json;
    use std::fs;

    fn login(directory: &Path, account: &str, token: &str, default_home: bool) {
        fs::create_dir_all(directory).unwrap();
        fs::write(directory.join(".credentials.json"), json!({"claudeAiOauth":{"accessToken":token,"refreshToken":format!("{token}-refresh"),"subscriptionType":"max"},"organizationUuid":"synthetic-org","mcpOAuth":{"keep":true}}).to_string()).unwrap();
        let profile = if default_home {
            directory.parent().unwrap().join(".claude.json")
        } else {
            directory.join(".claude.json")
        };
        fs::write(
            profile,
            json!({"oauthAccount":{"accountUuid":account,"organizationUuid":"synthetic-org"}})
                .to_string(),
        )
        .unwrap();
    }

    fn vault_account(vault: &Path) -> Provider {
        let local = "11111111111111111111111111111111";
        let directory = claude_account::layout::config_dir(vault, local);
        login(&directory, "managed", "synthetic-managed", false);
        fs::write(
            vault.join("claude_accounts.json"),
            json!({"version":1,"accounts":{"managed:synthetic-org":{"localId":local,"addedAt":1}}})
                .to_string(),
        )
        .unwrap();
        let mut provider = Provider::with_id(
            "managed".into(),
            "Managed Claude".into(),
            json!({"env":{}}),
            None,
        );
        provider.category = Some("official".into());
        provider.meta = Some(serde_json::from_value(json!({"authBinding":{"source":"managed_account","authProvider":"claude_official","accountId":"managed:synthetic-org"}})).unwrap());
        assert_eq!(
            super::super::super::claude_official::bound_account(&provider).as_deref(),
            Some("managed:synthetic-org")
        );
        provider
    }

    #[test]
    fn environment_claude_managed_login_rolls_back_only_its_selected_slot() {
        let (_root, context, db) = fixture();
        let (_other, other, _) = fixture();
        login(
            context.directory(EnvironmentTool::Claude),
            "old",
            "synthetic-old",
            true,
        );
        login(
            other.directory(EnvironmentTool::Claude),
            "other",
            "synthetic-other",
            true,
        );
        let other_before = fs::read(
            other
                .directory(EnvironmentTool::Claude)
                .join(".credentials.json"),
        )
        .unwrap();
        let vault = tempfile::tempdir().unwrap();
        let target = vault_account(vault.path());
        let source = service(&db, &context, EnvironmentTool::Claude);
        let before = fs::read(
            context
                .directory(EnvironmentTool::Claude)
                .join(".credentials.json"),
        )
        .unwrap();
        let write = EnvironmentWrite::begin(&context, EnvironmentTool::Claude).unwrap();
        let failure = source.with_claude_auth_from(&write, Some(&target), vault.path(), || {
            let live: serde_json::Value = serde_json::from_slice(
                &fs::read(
                    context
                        .directory(EnvironmentTool::Claude)
                        .join(".credentials.json"),
                )
                .unwrap(),
            )
            .unwrap();
            assert_eq!(live["claudeAiOauth"]["accessToken"], "synthetic-managed");
            assert_eq!(live["mcpOAuth"]["keep"], true);
            Err::<(), _>(AppError::Message("synthetic projection failure".into()))
        });
        assert!(failure.is_err());
        let after: serde_json::Value = serde_json::from_slice(
            &fs::read(
                context
                    .directory(EnvironmentTool::Claude)
                    .join(".credentials.json"),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(
            after,
            serde_json::from_slice::<serde_json::Value>(&before).unwrap()
        );
        assert_eq!(
            fs::read(
                other
                    .directory(EnvironmentTool::Claude)
                    .join(".credentials.json")
            )
            .unwrap(),
            other_before
        );
        assert!(!pending(&context).unwrap());
    }

    #[test]
    fn environment_claude_auth_interruption_blocks_views_then_recovers_matching_pointer() {
        let (_root, context, db) = fixture();
        login(
            context.directory(EnvironmentTool::Claude),
            "old",
            "synthetic-old",
            true,
        );
        let vault = tempfile::tempdir().unwrap();
        let target = vault_account(vault.path());
        db.save_provider(&AppType::Claude, &target).unwrap();
        let source = service(&db, &context, EnvironmentTool::Claude);
        // Stop after the original authentication engine has committed, before
        // the provider/configuration transaction begins.
        source
            .auth_ctx(vault.path(), |ctx| {
                snapshot::check_out(
                    ctx,
                    "managed:synthetic-org",
                    &ctx.accounts.dir_of("managed:synthetic-org").unwrap(),
                )
                .map(|_| ())
            })
            .unwrap();
        assert!(pending(&context).unwrap());
        assert!(source.snapshot().is_err());
        let write = EnvironmentWrite::begin(&context, EnvironmentTool::Claude).unwrap();
        let (library, _) = source.library().unwrap();
        source
            .recover_claude_auth_from(&write, &library, None, vault.path())
            .unwrap();
        assert!(!pending(&context).unwrap());
        let login: serde_json::Value = serde_json::from_slice(
            &fs::read(
                context
                    .directory(EnvironmentTool::Claude)
                    .join(".credentials.json"),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(login["claudeAiOauth"]["accessToken"], "synthetic-old");
    }

    #[test]
    fn environment_claude_auth_damaged_journal_is_not_silently_discarded() {
        let (_root, context, db) = fixture();
        let path = context
            .device_store()
            .file("claude-auth/claude-account-snapshot.json");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, b"damaged").unwrap();
        assert!(service(&db, &context, EnvironmentTool::Claude)
            .snapshot()
            .is_err());
        assert!(service(&db, &context, EnvironmentTool::Claude)
            .recover_pending()
            .is_err());
        assert_eq!(fs::read(path).unwrap(), b"damaged");
        assert!(!context.directory(EnvironmentTool::Claude).exists());
    }
}

struct CheckedFiles<'a> {
    context: &'a EnvironmentContext,
    vault: &'a Path,
    data: &'a Path,
}

impl CheckedFiles<'_> {
    fn check(&self, slot: &Slot) -> Result<(), AppError> {
        use crate::execution_environment::{canonical_existing_ancestor as canonical, path_key};
        let root = canonical(&slot.secure_dir())?;
        let key = path_key(&root);
        let default = path_key(&canonical(self.context.directory(EnvironmentTool::Claude))?);
        let allowed = [
            self.vault.join("claude-accounts"),
            self.data.join("claude-login-stash"),
        ];
        if key != default
            && !allowed.iter().any(|allowed| {
                canonical(allowed).ok().is_some_and(|root| {
                    let prefix = path_key(&root);
                    key == prefix || key.starts_with(&(prefix + "/"))
                })
            })
        {
            return Err(AppError::Message(
                "官方登录槽位不属于所选环境或账号库".into(),
            ));
        }
        for path in [slot.credentials_file(), slot.global_config()] {
            let parent = canonical(path.parent().expect("slot parent"))?;
            if canonical(&path)?.parent().map(path_key) != Some(path_key(&parent)) {
                return Err(AppError::Message("官方登录文件指向其他目录，未操作".into()));
            }
        }
        Ok(())
    }
}

impl CredentialStore for CheckedFiles<'_> {
    fn read(&self, slot: &Slot) -> Result<Option<Secret>, AppError> {
        self.check(slot)?;
        FileStore.read(slot)
    }
    fn write(&self, slot: &Slot, secret: &Secret) -> Result<(), AppError> {
        self.check(slot)?;
        FileStore.write(slot, secret)
    }
    fn delete(&self, slot: &Slot) -> Result<(), AppError> {
        self.check(slot)?;
        FileStore.delete(slot)
    }
}

impl EnvironmentProviders<'_> {
    pub(crate) fn claude_login_status(
        &self,
    ) -> Result<crate::commands::claude_account::ClaudeLoginSwitchStatus, AppError> {
        let _read = EnvironmentWrite::inspect(self.context, EnvironmentTool::Claude)?;
        self.auth_ctx(&crate::config::get_app_config_dir(), |ctx| {
            Ok(crate::commands::claude_account::ClaudeLoginSwitchStatus {
                active: true,
                blocked: None,
                live: snapshot::default_owner(&ctx.default),
            })
        })
    }

    pub(crate) fn claude_account_slot(&self, account: &str) -> Result<Option<Slot>, AppError> {
        let _read = EnvironmentWrite::inspect(self.context, EnvironmentTool::Claude)?;
        self.auth_ctx(&crate::config::get_app_config_dir(), |ctx| {
            Ok(snapshot::resolve_slot(
                account,
                &ctx.default,
                ctx.store,
                || ctx.accounts.dir_of(account),
            ))
        })
    }

    fn auth_data(&self) -> std::path::PathBuf {
        self.context.device_store().file("claude-auth")
    }

    fn auth_ctx<R>(
        &self,
        vault: &Path,
        f: impl FnOnce(&snapshot::Ctx<'_>) -> Result<R, AppError>,
    ) -> Result<R, AppError> {
        let _ = pending(self.context)?;
        let data = self.auth_data();
        let store = CheckedFiles {
            context: self.context,
            vault,
            data: &data,
        };
        let default = if crate::execution_environment::path_key(
            self.context.directory(EnvironmentTool::Claude),
        ) == crate::execution_environment::path_key(
            &self.context.home().join(".claude"),
        ) {
            Slot::Default {
                home: self.context.home().to_path_buf(),
            }
        } else {
            Slot::Account(
                self.context
                    .directory(EnvironmentTool::Claude)
                    .to_path_buf(),
            )
        };
        // A user-created link must not turn a WSL profile write into a host write.
        let profile = default.global_config();
        let resolved = crate::execution_environment::canonical_existing_ancestor(&profile)?;
        let parent = crate::execution_environment::canonical_existing_ancestor(
            profile.parent().expect("profile parent"),
        )?;
        if resolved
            .parent()
            .map(crate::execution_environment::path_key)
            != Some(crate::execution_environment::path_key(&parent))
        {
            return Err(AppError::Message(
                "Claude 登录资料指向其他目录，未切换".into(),
            ));
        }
        let accounts = claude_account::DiskAccounts {
            data_dir: vault.to_path_buf(),
        };
        f(&snapshot::Ctx {
            data_dir: &data,
            default,
            store: &store,
            accounts: &accounts,
        })
    }

    pub(super) fn recover_claude_auth(
        &self,
        write: &EnvironmentWrite<'_>,
        library: &Library,
        current: Option<&str>,
    ) -> Result<(), AppError> {
        if self.tool != EnvironmentTool::Claude || !pending(self.context)? {
            return Ok(());
        }
        self.recover_claude_auth_from(
            write,
            library,
            current,
            &crate::config::get_app_config_dir(),
        )
    }

    fn recover_claude_auth_from(
        &self,
        write: &EnvironmentWrite<'_>,
        library: &Library,
        current: Option<&str>,
        vault: &Path,
    ) -> Result<(), AppError> {
        self.auth_ctx(vault, |ctx| {
            snapshot::recover(ctx)?;
            let Some(journal) = snapshot::load_state(ctx.data_dir)
                .journal
                .filter(|journal| journal.step == snapshot::Step::Done)
            else {
                return Ok(());
            };
            let pointer_account = current
                .and_then(|id| library.providers.get(id))
                .and_then(super::super::claude_official::bound_account);
            if pointer_account.as_deref() != Some(&journal.target)
                && snapshot::default_owner(&ctx.default).as_deref() == Some(&journal.target)
                && !matches!(
                    crate::mode::operation::pending_published(write.store(), self.tool.as_str())?,
                    Some(true)
                )
            {
                if let Some(previous) = &journal.before_owner {
                    let dir = ctx
                        .accounts
                        .dir_of(previous)
                        .or_else(|| snapshot::stashed_dir(ctx.data_dir, previous))
                        .ok_or_else(|| {
                            AppError::Message("原 Claude 登录暂存不可用，尚未完成恢复".into())
                        })?;
                    snapshot::check_back(ctx, previous, &dir)?;
                } else {
                    snapshot::vacate(ctx, &journal.target, &journal.target_dir)?;
                }
            }
            snapshot::confirm(ctx.data_dir);
            Ok(())
        })
    }

    pub(super) fn with_claude_auth<R>(
        &self,
        write: &EnvironmentWrite<'_>,
        target: Option<&Provider>,
        publish: impl FnOnce() -> Result<R, AppError>,
    ) -> Result<R, AppError> {
        self.with_claude_auth_from(write, target, &crate::config::get_app_config_dir(), publish)
    }

    fn with_claude_auth_from<R>(
        &self,
        write: &EnvironmentWrite<'_>,
        target: Option<&Provider>,
        vault: &Path,
        publish: impl FnOnce() -> Result<R, AppError>,
    ) -> Result<R, AppError> {
        let account = target.and_then(super::super::claude_official::bound_account);
        let Some(account) = account.filter(|_| self.tool == EnvironmentTool::Claude) else {
            return publish();
        };
        self.auth_ctx(vault, |ctx| {
            let directory = ctx.accounts.dir_of(&account).ok_or_else(|| {
                AppError::Message("此官方账号在本机不可用，请在授权中心重新登录".into())
            })?;
            let outcome = snapshot::check_out(ctx, &account, &directory)?;
            let result = publish();
            if result.is_err()
                && !matches!(
                    crate::mode::operation::pending_published(write.store(), self.tool.as_str()),
                    Ok(Some(true))
                )
            {
                match &outcome {
                    snapshot::Outcome::Switched {
                        previous: Some((account, directory)),
                    } => snapshot::check_back(ctx, account, directory)?,
                    snapshot::Outcome::Switched { previous: None } => {
                        snapshot::vacate(ctx, &account, &directory)?
                    }
                    snapshot::Outcome::AlreadyLive => {}
                }
                snapshot::confirm(ctx.data_dir);
            } else if result.is_ok() {
                snapshot::confirm(ctx.data_dir);
            }
            result
        })
    }
}
