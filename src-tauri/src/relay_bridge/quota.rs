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
    let (balance, periods) = tokio::join!(
        commands::query_environment_provider_usage(
            app.state(),
            app.state(),
            app.state(),
            app.state(),
            reference.environment,
            reference.tool,
            reference.provider_id.clone()
        ),
        periods(provider, reference.tool)
    );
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

async fn periods(provider: &crate::provider::Provider, tool: EnvironmentTool) -> Value {
    let (base, key) = provider.resolve_usage_credentials(&tool.app_type());
    // Known protocol only; an arbitrary provider must not receive a new query.
    let Ok(mut endpoint) = url::Url::parse(&base) else {
        return json!({"available":false,"error":"unsupported"});
    };
    if endpoint.scheme() != "https"
        || endpoint.host_str() != Some("xindu.xyz")
        || endpoint.port_or_known_default() != Some(443)
        || !endpoint.username().is_empty()
        || endpoint.password().is_some()
    {
        return json!({"available":false,"error":"unsupported"});
    }
    endpoint.set_path("/v1/usage");
    endpoint.set_query(None);
    endpoint.set_fragment(None);
    let today = chrono::Utc::now()
        .with_timezone(&chrono::FixedOffset::east_opt(8 * 3600).unwrap())
        .date_naive();
    let start = today - chrono::Duration::days(29);
    endpoint
        .query_pairs_mut()
        .append_pair("start_date", &start.to_string())
        .append_pair("end_date", &today.to_string())
        .append_pair("days", "30")
        .append_pair("timezone", "Asia/Shanghai");
    match fetch_periods(endpoint, &key, today).await {
        Ok(value) => value,
        Err(code) => json!({"available":false,"error":code}),
    }
}

async fn fetch_periods(
    endpoint: url::Url,
    key: &str,
    today: chrono::NaiveDate,
) -> Result<Value, &'static str> {
    if key.is_empty() {
        return Err("credential_missing");
    }
    let builder = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .redirect(reqwest::redirect::Policy::none());
    #[cfg(test)]
    let builder = if endpoint.host_str() == Some("127.0.0.1") {
        builder.no_proxy()
    } else {
        builder
    };
    let client = builder.build().map_err(|_| "usage_unavailable")?;
    let mut response = client
        .get(endpoint)
        .bearer_auth(key)
        .send()
        .await
        .map_err(|_| "usage_unavailable")?;
    if response.status() == reqwest::StatusCode::UNAUTHORIZED {
        return Err("unauthorized");
    }
    if !response.status().is_success() {
        return Err("usage_unavailable");
    }
    let mut bytes = vec![];
    while let Some(chunk) = response.chunk().await.map_err(|_| "usage_unavailable")? {
        if bytes.len() + chunk.len() > 2_000_000 {
            return Err("usage_too_large");
        }
        bytes.extend_from_slice(&chunk);
    }
    let value = serde_json::from_slice(&bytes).map_err(|_| "usage_invalid")?;
    parse_periods(&value, today)
}

fn parse_periods(root: &Value, today: chrono::NaiveDate) -> Result<Value, &'static str> {
    if root.get("isValid").and_then(Value::as_bool) == Some(false) {
        return Err("unauthorized");
    }
    let rows = root
        .get("daily_usage")
        .and_then(Value::as_array)
        .ok_or("usage_fields_missing")?;
    let mut unique = std::collections::HashSet::new();
    let mut daily = vec![];
    for row in rows {
        let date = chrono::NaiveDate::parse_from_str(
            row.get("date")
                .and_then(Value::as_str)
                .ok_or("usage_invalid")?,
            "%Y-%m-%d",
        )
        .map_err(|_| "usage_invalid")?;
        if !unique.insert(date) {
            return Err("usage_invalid");
        }
        if date > today || date < today - chrono::Duration::days(29) {
            continue;
        }
        let number = |field: &str| {
            row.get(field).and_then(Value::as_f64).filter(|n| {
                n.is_finite()
                    && *n >= 0.0
                    && (field == "actual_cost"
                        || (n.fract() == 0.0 && *n <= 9_007_199_254_740_991.0))
            })
        };
        daily.push((
            date,
            number("actual_cost"),
            number("total_tokens"),
            number("requests"),
        ));
    }
    let items:Vec<_>=[1,7,30].into_iter().map(|days| {
        let from=today-chrono::Duration::days(days-1);
        let selected:Vec<_>=daily.iter().filter(|(d,_,_,_)|*d>=from).collect();
        // No rows is not evidence of zero. Missing individual fields stay null.
        let sum=|field:usize|->Option<f64> {
            if selected.is_empty() {return None;}
            selected.iter().try_fold(0.0,|acc,row| {let value=match field {0=>row.1,1=>row.2,_=>row.3};value.map(|n|acc+n).filter(|n|n.is_finite())})
        };
        json!({"days":days,"startDate":from.to_string(),"endDate":today.to_string(),"actualCost":sum(0),"totalTokens":sum(1),"requests":sum(2)})
    }).collect();
    let currency = match root.get("unit").and_then(Value::as_str) {
        Some("USD" | "$") => Some("USD"),
        Some("CNY" | "¥" | "元" | "人民币") => Some("CNY"),
        _ => None,
    };
    Ok(json!({"available":true,"timezone":"Asia/Shanghai","currency":currency,"items":items}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn environment_bridge_period_http_uses_bearer_and_refuses_401_and_redirects() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let today = chrono::NaiveDate::from_ymd_opt(2026, 12, 27).unwrap();
        for status in ["200 OK", "401 Unauthorized", "302 Found"] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let upstream = tokio::spawn(async move {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut headers = vec![];
                while !headers.ends_with(b"\r\n\r\n") {
                    let mut byte = [0u8];
                    assert_eq!(socket.read(&mut byte).await.unwrap(), 1);
                    headers.push(byte[0]);
                    assert!(headers.len() < 8192);
                }
                let headers = String::from_utf8(headers).unwrap().to_lowercase();
                assert!(headers.contains("authorization: bearer synthetic-period-test"));
                assert!(headers.starts_with("get /v1/usage?days=30&timezone=asia%2fshanghai "));
                let body = r#"{"daily_usage":[{"date":"2026-12-27","actual_cost":3,"total_tokens":40,"requests":2}]}"#;
                let reply=format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nLocation: http://127.0.0.1:1/never-forward-key\r\nConnection: close\r\n\r\n{body}",body.len());
                socket.write_all(reply.as_bytes()).await.unwrap();
            });
            let endpoint = url::Url::parse(&format!(
                "http://{address}/v1/usage?days=30&timezone=Asia%2FShanghai"
            ))
            .unwrap();
            let result = fetch_periods(endpoint, "synthetic-period-test", today).await;
            tokio::time::timeout(std::time::Duration::from_secs(5), upstream)
                .await
                .expect("controlled upstream was not contacted")
                .unwrap();
            match status {
                "200 OK" => assert_eq!(result.unwrap()["items"][0]["actualCost"], 3.0),
                "401 Unauthorized" => assert_eq!(result.unwrap_err(), "unauthorized"),
                _ => assert_eq!(result.unwrap_err(), "usage_unavailable"),
            }
        }
    }
    #[test]
    fn environment_bridge_periods_use_actual_cost_and_inclusive_shanghai_dates() {
        let today = chrono::NaiveDate::from_ymd_opt(2026, 12, 27).unwrap();
        let root = json!({"usage":{"total":{"actual_cost":9999}},"daily_usage":[
            {"date":"2026-12-27","actual_cost":2,"cost":99,"total_tokens":10,"requests":1},
            {"date":"2026-12-21","actual_cost":3,"total_tokens":20,"requests":2},
            {"date":"2026-11-28","actual_cost":4,"total_tokens":30,"requests":3},
            {"date":"2026-11-27","actual_cost":888}, {"date":"2026-12-28","actual_cost":777}
        ]});
        let result = parse_periods(&root, today).unwrap();
        for (i, cost) in [2.0, 5.0, 9.0].into_iter().enumerate() {
            assert_eq!(result["items"][i]["actualCost"], cost);
        }
        assert_eq!(result["items"][2]["requests"], 6.0);
        assert_eq!(result["items"][2]["totalTokens"], 60.0);
    }
    #[test]
    fn environment_bridge_periods_missing_or_empty_is_not_zero() {
        let today = chrono::NaiveDate::from_ymd_opt(2026, 12, 27).unwrap();
        assert!(parse_periods(&json!({"usage":{"total":0}}), today).is_err());
        let empty = parse_periods(&json!({"daily_usage":[]}), today).unwrap();
        assert!(empty["items"][0]["actualCost"].is_null());
        let partial = parse_periods(
            &json!({"daily_usage":[{"date":"2026-12-27","cost":999,"requests":0}]}),
            today,
        )
        .unwrap();
        assert!(partial["items"][0]["actualCost"].is_null());
        assert_eq!(partial["items"][0]["requests"], 0.0);
        assert!(parse_periods(&json!({"isValid":false,"daily_usage":[]}), today).is_err());
        assert!(parse_periods(
            &json!({"daily_usage":[{"date":"2026-12-27"},{"date":"2026-12-27"}]}),
            today
        )
        .is_err());
    }
}
