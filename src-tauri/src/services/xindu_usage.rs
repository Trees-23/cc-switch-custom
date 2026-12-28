//! XinDu's model-key endpoint is /v1/usage, not the generic /user/balance.
//! The two applications share one bounded, credential-scoped reading.
use crate::{
    app_config::AppType,
    provider::{Provider, UsageData, UsageResult},
};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};

#[derive(Clone)]
pub(crate) struct Reading {
    pub balance: UsageResult,
    pub periods: Value,
}
type Entry = Arc<tokio::sync::Mutex<Option<(Instant, Result<Reading, String>)>>>;
static CACHE: OnceLock<Mutex<HashMap<String, Entry>>> = OnceLock::new();

pub(crate) fn endpoint(base: &str) -> Option<url::Url> {
    let mut value = url::Url::parse(base).ok()?;
    if value.scheme() != "https"
        || value.host_str() != Some("xindu.xyz")
        || value.port_or_known_default() != Some(443)
        || !value.username().is_empty()
        || value.password().is_some()
    {
        return None;
    }
    value.set_path("/v1/usage");
    value.set_query(None);
    value.set_fragment(None);
    Some(value)
}
pub(crate) fn supports(provider: &Provider, app: &AppType) -> bool {
    !provider.has_official_category()
        && matches!(app, AppType::Claude | AppType::Codex)
        && endpoint(&provider.resolve_usage_credentials(app).0).is_some()
}
pub(crate) async fn query(
    provider: &Provider,
    app: &AppType,
    scope: &str,
) -> Result<Reading, String> {
    let (base, key) = provider.resolve_usage_credentials(app);
    let mut url = endpoint(&base).ok_or("此供应商不是已适配的星渡站点")?;
    if key.trim().is_empty() {
        return Err("星渡配置缺少模型 Key".into());
    }
    let today = chrono::Utc::now()
        .with_timezone(&chrono::FixedOffset::east_opt(8 * 3600).unwrap())
        .date_naive();
    url.query_pairs_mut()
        .append_pair(
            "start_date",
            &(today - chrono::Duration::days(29)).to_string(),
        )
        .append_pair("end_date", &today.to_string())
        .append_pair("days", "30")
        .append_pair("timezone", "Asia/Shanghai");
    let identity = crate::live::engine::sha256_hex(
        format!("{scope}\0{app:?}\0{}\0{base}\0{key}\0{today}", provider.id).as_bytes(),
    );
    let entry = {
        let mut cache = CACHE
            .get_or_init(Default::default)
            .lock()
            .map_err(|_| "星渡查询暂忙")?;
        if cache.len() >= 128 && !cache.contains_key(&identity) {
            cache.retain(|_, entry| Arc::strong_count(entry) > 1);
        }
        cache
            .entry(identity)
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(None)))
            .clone()
    };
    let mut state = entry.lock().await;
    if let Some((at, value)) = state.as_ref() {
        if at.elapsed() < Duration::from_secs(if value.is_ok() { 30 } else { 10 }) {
            return value.clone();
        }
    }
    let result = fetch_root(url, &key)
        .await
        .map(|root| Reading {
            balance: parse_balance(&root),
            periods: parse_periods(&root, today)
                .unwrap_or_else(|code| json!({"available":false,"error":code})),
        })
        .map_err(|code| {
            match code {
                "unauthorized" => "星渡拒绝此 Key 查询（401/403），请检查 Key 的用量查询权限",
                "credential_missing" => "星渡配置缺少模型 Key",
                _ => "星渡用量接口暂不可用，请稍后刷新",
            }
            .to_string()
        });
    *state = Some((Instant::now(), result.clone()));
    result
}

fn parse_balance(root: &Value) -> UsageResult {
    if root.get("isValid").and_then(Value::as_bool) == Some(false) {
        return UsageResult {
            success: false,
            data: None,
            error: Some("星渡返回 Key 无效".into()),
        };
    }
    let number = |name: &str| {
        root.get(name)
            .and_then(|v| v.as_f64().or_else(|| v.as_str()?.parse().ok()))
            .filter(|n| n.is_finite())
    };
    let remaining = number("remaining").or_else(|| number("balance"));
    let Some(remaining) = remaining else {
        return UsageResult {
            success: false,
            data: None,
            error: Some("星渡未返回余额字段".into()),
        };
    };
    // Unknown totals do not create a fictitious account progress bar.
    let unit = root
        .get("unit")
        .and_then(Value::as_str)
        .filter(|s| matches!(*s, "USD" | "$" | "CNY" | "¥" | "credits" | "tokens"))
        .map(str::to_owned);
    UsageResult {
        success: true,
        error: None,
        data: Some(vec![UsageData {
            pace_window: Default::default(),
            plan_name: None,
            extra: None,
            is_valid: Some(true),
            invalid_message: None,
            total: None,
            used: None,
            remaining: Some(remaining),
            remaining_kind: None,
            unit,
        }]),
    }
}

async fn fetch_root(endpoint: url::Url, key: &str) -> Result<Value, &'static str> {
    if key.is_empty() {
        return Err("credential_missing");
    }
    let builder = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .redirect(reqwest::redirect::Policy::none());
    #[cfg(test)]
    let builder = if endpoint.host_str() == Some("127.0.0.1") {
        builder.no_proxy()
    } else {
        builder
    };
    let mut response = builder
        .build()
        .map_err(|_| "usage_unavailable")?
        .get(endpoint)
        .bearer_auth(key)
        .send()
        .await
        .map_err(|_| "usage_unavailable")?;
    if matches!(response.status().as_u16(), 401 | 403) {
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
    let root: Value = serde_json::from_slice(&bytes).map_err(|_| "usage_invalid")?;
    if root.get("isValid").and_then(Value::as_bool) == Some(false) {
        return Err("unauthorized");
    }
    Ok(root)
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
    #[test]
    fn environment_xindu_endpoint_is_exact_and_does_not_need_scripts() {
        for base in [
            "https://xindu.xyz",
            "https://xindu.xyz/v1",
            "https://xindu.xyz/v1/",
        ] {
            assert_eq!(
                endpoint(base).unwrap().as_str(),
                "https://xindu.xyz/v1/usage"
            );
            let provider = Provider::with_id(
                "a".into(),
                "Any name".into(),
                json!({"env":{"ANTHROPIC_BASE_URL":base,"ANTHROPIC_AUTH_TOKEN":"synthetic"}}),
                None,
            );
            assert!(supports(&provider, &AppType::Claude));
            assert!(provider.meta.is_none());
        }
        for base in [
            "https://xindu.xyz.evil.invalid/v1",
            "http://xindu.xyz/v1",
            "https://xindu.xyz:8443/v1",
            "https://user:secret@xindu.xyz/v1",
        ] {
            assert!(endpoint(base).is_none());
        }
    }
    #[test]
    fn environment_xindu_balance_and_periods_share_response_and_keep_unknowns() {
        let root = json!({"isValid":true,"remaining":42.25,"balance":99,"unit":"USD","usage":{"total":{"actual_cost":999}},"daily_usage":[{"date":"2026-12-28","actual_cost":0.8,"total_tokens":5919151,"requests":17}]});
        let balance = parse_balance(&root);
        assert!(balance.success);
        let row = &balance.data.unwrap()[0];
        assert_eq!(row.remaining, Some(42.25));
        assert!(row.total.is_none());
        assert!(row.used.is_none());
        assert_eq!(
            parse_periods(
                &root,
                chrono::NaiveDate::from_ymd_opt(2026, 12, 28).unwrap()
            )
            .unwrap()["items"][0]["totalTokens"],
            5919151.0
        );
        assert!(!parse_balance(&json!({"remaining":0,"isValid":false})).success);
        assert!(!parse_balance(&json!({"usage":{"total":99}})).success);
        assert_eq!(
            parse_balance(&json!({"balance":0})).data.unwrap()[0].remaining,
            Some(0.0)
        );
        assert_eq!(
            parse_balance(&json!({"balance":"12.5"})).data.unwrap()[0].remaining,
            Some(12.5)
        );
        assert!(
            parse_balance(&json!({"remaining":2,"unit":"untrusted-label"}))
                .data
                .unwrap()[0]
                .unit
                .is_none()
        );
    }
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
            let result = fetch_root(endpoint, "synthetic-period-test")
                .await
                .and_then(|root| parse_periods(&root, today));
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
