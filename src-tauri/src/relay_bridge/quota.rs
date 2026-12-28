use super::*;

pub(super) async fn query(
    app: &tauri::AppHandle,
    reference: &Reference,
    context: &EnvironmentContext,
    provider: &crate::provider::Provider,
    current: &str,
) -> Result<Value, String> {
    let official = provider.has_official_category();
    if official {
        let quota = match reference.tool {
            EnvironmentTool::Claude => {
                if let Some(account) =
                    crate::services::provider::claude_official::bound_account(provider)
                {
                    commands::get_environment_claude_account_quota(
                        app.state(),
                        reference.environment,
                        account,
                    )
                    .await
                    .map(|r| r.quota)
                } else {
                    if current != reference.provider_id {
                        return Err("official_login_not_active".into());
                    }
                    crate::services::subscription::get_environment_quota(context, reference.tool)
                        .await
                }
            }
            EnvironmentTool::Codex => {
                if let Some(account) =
                    crate::services::ProviderService::managed_codex_oauth_account_id(provider)
                {
                    commands::get_environment_codex_account_quota(
                        app.state(),
                        app.state(),
                        reference.environment,
                        Some(account),
                    )
                    .await
                } else {
                    if current != reference.provider_id {
                        return Err("official_login_not_active".into());
                    }
                    crate::services::subscription::get_environment_quota(context, reference.tool)
                        .await
                }
            }
        }
        .map_err(|_| "quota_unavailable")?;
        // Never forward upstream error strings or arbitrary credential metadata.
        if !quota.success {
            return Err("quota_unavailable".into());
        }
        return Ok(
            json!({"reference":reference,"official":true,"subscription":{
                "tiers":quota.tiers,"planName":quota.plan_name,"extraUsage":quota.extra_usage,
                "creditsBalance":quota.credits_balance,"resetCredits":quota.reset_credits,"queriedAt":quota.queried_at
            }}),
        );
    }
    if crate::services::xindu_usage::supports(provider, &reference.tool.app_type()) {
        return match crate::services::xindu_usage::query(
            provider,
            &reference.tool.app_type(),
            &context.id().storage_key(),
        )
        .await
        {
            Ok(reading) => Ok(
                json!({"reference":reference,"official":false,"balance":{"available":reading.balance.success,"data":reading.balance.data},"periods":reading.periods}),
            ),
            Err(_) => Ok(
                json!({"reference":reference,"official":false,"balance":{"available":false,"error":"quota_unavailable"},"periods":{"available":false,"error":"quota_unavailable"}}),
            ),
        };
    }
    let balance = commands::query_environment_provider_usage(
        app.state(),
        app.state(),
        app.state(),
        app.state(),
        reference.environment,
        reference.tool,
        reference.provider_id.clone(),
    )
    .await;
    let periods = json!({"available":false,"error":"unsupported"});
    let balance = match balance {
        Ok(result) if result.success => {
            let data: Vec<_> = result
                .data
                .unwrap_or_default()
                .into_iter()
                .take(32)
                .filter(|row| row.is_valid != Some(false))
                .map(|row| {
                    let unit = row.unit.filter(|unit| {
                        matches!(
                            unit.as_str(),
                            "USD" | "CNY" | "$" | "¥" | "credits" | "tokens"
                        )
                    });
                    json!({"remaining":row.remaining,"total":row.total,"used":row.used,"unit":unit})
                })
                .collect();
            json!({"available":!data.is_empty(),"data":data})
        }
        _ => json!({"available":false,"error":"quota_unavailable"}),
    };
    Ok(json!({"reference":reference,"official":false,"balance":balance,"periods":periods}))
}
