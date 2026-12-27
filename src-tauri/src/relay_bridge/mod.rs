//! Current-user bridge into the same scoped services used by the original UI.
use crate::commands::{self, execution_environment::with_environment};
use crate::execution_environment::registry::{self, EnvironmentSelection};
use crate::execution_environment::{EnvironmentContext, EnvironmentTool};
use crate::services::provider::environment::ProviderSnapshot;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use tauri::{Emitter, Manager};

mod quota;
#[cfg(windows)]
mod transport;

#[derive(Default)]
pub(crate) struct BridgeState {
    observations: Mutex<HashMap<String, (String, String)>>,
    imports: Mutex<()>,
    completed: tokio::sync::Mutex<VecDeque<(String, Vec<u8>, Value)>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Reference {
    pub environment: EnvironmentSelection,
    pub environment_id: String,
    pub tool: EnvironmentTool,
    pub provider_id: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ImportIntent {
    id: String,
    reference: Reference,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Outbox {
    version: u32,
    items: Vec<ImportIntent>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Request {
    version: u8,
    request_id: String,
    operation: String,
    reference: Option<Reference>,
    expected_revision: Option<String>,
    intent_id: Option<String>,
}

pub(crate) fn start(app: tauri::AppHandle) {
    #[cfg(windows)]
    transport::start(app);
    #[cfg(not(windows))]
    let _ = app;
}

fn outbox() -> Result<Outbox, String> {
    let path = crate::config::get_app_config_dir().join("brimdeck-imports.json");
    if std::fs::metadata(&path).is_ok_and(|meta| meta.len() > 1_000_000) {
        return Err("import_store_invalid".into());
    }
    let result = match std::fs::read(&path) {
        Ok(bytes) => {
            serde_json::from_slice::<Outbox>(&bytes).map_err(|_| "import_store_invalid")?
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Outbox {
            version: 1,
            items: vec![],
        },
        Err(_) => return Err("import_store_unavailable".into()),
    };
    if result.version != 1 || result.items.len() > 256 {
        return Err("import_store_invalid".into());
    }
    Ok(result)
}

fn save_outbox(value: &Outbox) -> Result<(), String> {
    crate::config::atomic_write_private(
        &crate::config::get_app_config_dir().join("brimdeck-imports.json"),
        &serde_json::to_vec(value).map_err(|_| "import_store_invalid")?,
    )
    .map_err(|_| "import_store_unavailable".into())
}

pub(super) async fn capture(
    app: &tauri::AppHandle,
    reference: &Reference,
) -> Result<(EnvironmentContext, ProviderSnapshot), String> {
    let target = reference.clone();
    commands::run_db_task(&app.state::<crate::store::AppState>(), move |state| {
        with_environment(state, target.environment, target.tool, |source| {
            if source.context.id().storage_key() != target.environment_id {
                return Err(crate::error::AppError::Message(
                    "environment_rebound".into(),
                ));
            }
            let snapshot = source.snapshot()?;
            if !target.provider_id.is_empty()
                && !snapshot.providers.contains_key(&target.provider_id)
            {
                return Err(crate::error::AppError::Message("provider_missing".into()));
            }
            Ok((source.context.clone(), snapshot))
        })
    })
    .await
    .map_err(|_| "target_unavailable".into())
}

fn revision(
    app: &tauri::AppHandle,
    context: &EnvironmentContext,
    tool: EnvironmentTool,
    snapshot: &ProviderSnapshot,
) -> Result<String, String> {
    let fingerprint = crate::live::engine::sha256_hex(
        &serde_json::to_vec(snapshot).map_err(|_| "catalog_invalid")?,
    );
    let key = format!("{}:{}", context.id().storage_key(), tool.as_str());
    let state = app.state::<BridgeState>();
    let mut values = state.observations.lock().map_err(|_| "bridge_busy")?;
    let entry = values
        .entry(key)
        .or_insert_with(|| (String::new(), String::new()));
    if entry.0 != fingerprint {
        *entry = (fingerprint, uuid::Uuid::new_v4().to_string());
    }
    // Only a random revision leaves the process; credential fingerprints do not.
    Ok(entry.1.clone())
}

async fn catalog(app: &tauri::AppHandle) -> Result<Value, String> {
    let availability = commands::get_execution_environments(app.state())
        .await
        .map_err(|_| "catalog_unavailable")?;
    let mut environments = vec![EnvironmentSelection::Windows];
    if availability.wsl_available {
        environments.push(EnvironmentSelection::Wsl);
    }
    let mut targets = vec![];
    for environment in environments {
        for tool in [EnvironmentTool::Claude, EnvironmentTool::Codex] {
            let captured =
                commands::run_db_task(&app.state::<crate::store::AppState>(), move |state| {
                    with_environment(state, environment, tool, |source| {
                        Ok::<_, crate::error::AppError>((
                            source.context.clone(),
                            source.snapshot()?,
                        ))
                    })
                })
                .await;
            let Ok((context, snapshot)) = captured else {
                targets.push(
                    json!({"environment":environment,"tool":tool,"available":false,"providers":[]}),
                );
                continue;
            };
            let rows:Vec<_>=snapshot.providers.values().map(|p| {
            let (base,_)=p.resolve_usage_credentials(&tool.app_type());
            let station=url::Url::parse(&base).ok().and_then(|u|u.host_str().map(str::to_owned));
            json!({"id":p.id,"name":p.name,"official":p.has_official_category(),"station":station})
        }).collect();
            targets.push(json!({"environment":environment,"environmentId":context.id().storage_key(),"tool":tool,
            "available":true,"usageDirectory":context.directory(tool).to_string_lossy(),"currentProviderId":snapshot.current_provider_id,"revision":revision(app,&context,tool,&snapshot)?,"providers":rows}));
        }
    }
    let imports = {
        let state = app.state::<BridgeState>();
        let _lock = state.imports.lock().map_err(|_| "bridge_busy")?;
        outbox()?.items
    };
    Ok(json!({"targets":targets,"imports":imports}))
}

#[tauri::command]
pub(crate) async fn add_provider_to_brimdeck(
    app: tauri::AppHandle,
    environment: EnvironmentSelection,
    tool: EnvironmentTool,
    id: String,
) -> Result<bool, String> {
    if !registry::preview_enabled() {
        return Err("双环境联动尚未启用".into());
    }
    let state = app.state::<crate::store::AppState>();
    let reference = commands::run_db_task(&state, move |state| {
        with_environment(state, environment, tool, |source| {
            if !source.snapshot()?.providers.contains_key(&id) {
                return Err(crate::error::AppError::Message("配置不存在".into()));
            }
            Ok(Reference {
                environment,
                environment_id: source.context.id().storage_key(),
                tool,
                provider_id: id,
            })
        })
    })
    .await?;
    let state = app.state::<BridgeState>();
    let _lock = state.imports.lock().map_err(|_| "bridge_busy")?;
    let mut pending = outbox()?;
    if !pending.items.iter().any(|item| item.reference == reference) {
        if pending.items.len() >= 256 {
            return Err("待导入配置过多，请先打开 BrimDeck".into());
        }
        pending.items.push(ImportIntent {
            id: uuid::Uuid::new_v4().to_string(),
            reference,
        });
        save_outbox(&pending)?;
    }
    Ok(true)
}

async fn dispatch(app: &tauri::AppHandle, request: &Request) -> Result<Value, String> {
    if request.version != 1 || uuid::Uuid::parse_str(&request.request_id).is_err() {
        return Err("protocol_mismatch".into());
    }
    if !registry::preview_enabled() {
        return Err("integration_disabled".into());
    }
    if request.operation == "catalog" {
        return catalog(app).await;
    }
    if request.operation == "ackImport" {
        let id = request.intent_id.as_ref().ok_or("intent_required")?;
        let state = app.state::<BridgeState>();
        let _lock = state.imports.lock().map_err(|_| "bridge_busy")?;
        let mut pending = outbox()?;
        pending.items.retain(|item| &item.id != id);
        save_outbox(&pending)?;
        return Ok(json!(true));
    }
    let reference = request.reference.as_ref().ok_or("reference_required")?;
    if reference.provider_id.is_empty() || reference.provider_id.len() > 256 {
        return Err("reference_invalid".into());
    }
    let (context, snapshot) = capture(app, reference).await?;
    if request.operation == "quota" {
        let provider = &snapshot.providers[&reference.provider_id];
        let result = quota::query(
            app,
            reference,
            &context,
            provider,
            &snapshot.current_provider_id,
        )
        .await?;
        let (_, after) = capture(app, reference).await?;
        if serde_json::to_value(after.providers.get(&reference.provider_id)).ok()
            != serde_json::to_value(Some(provider)).ok()
            || after.current_provider_id != snapshot.current_provider_id
        {
            return Err("revision_conflict".into());
        }
        return Ok(result);
    }
    if request.operation != "switch" {
        return Err("operation_unsupported".into());
    }
    let expected = revision(app, &context, reference.tool, &snapshot)?;
    if request.expected_revision.as_deref() != Some(expected.as_str()) {
        return Err("revision_conflict".into());
    }
    let auth = commands::execution_environment::prepare_environment_auth(
        &app.state(),
        &app.state::<commands::CodexOAuthState>(),
        reference.environment,
        reference.tool,
        Some(reference.provider_id.clone()),
        None,
        false,
    )
    .await
    .map_err(|_| "authentication_failed")?;
    let target = reference.clone();
    let result = commands::run_db_task(&app.state::<crate::store::AppState>(), move |state| {
        with_environment(state, target.environment, target.tool, |source| {
            if source.context.id().storage_key() != target.environment_id {
                return Err(crate::error::AppError::Message(
                    "environment_rebound".into(),
                ));
            }
            source.switch_with_expectation(&target.provider_id, &auth, Some(&snapshot))
        })
    })
    .await
    .map_err(|_| "switch_not_confirmed")?;
    let _ = app.emit(
        "environment-providers-changed",
        json!({"environment":reference.environment,"tool":reference.tool}),
    );
    let after = catalog(app).await.map_err(|_| "result_unknown")?;
    Ok(json!({"warnings":result.warnings,"catalog":after}))
}

pub(super) async fn respond(app: &tauri::AppHandle, bytes: &[u8]) -> Value {
    let Ok(request) = serde_json::from_slice::<Request>(bytes) else {
        return json!({"version":1,"requestId":"","ok":false,"error":{"code":"request_invalid"}});
    };
    let state = app.state::<BridgeState>();
    // Only mutations serialize. Slow HTTP reads must not block directory reads.
    let mutation = request.operation != "catalog" && request.operation != "quota";
    let mut completed = if mutation {
        Some(state.completed.lock().await)
    } else {
        None
    };
    if let Some(cache) = completed.as_ref() {
        if let Some((_, payload, response)) =
            cache.iter().find(|(id, _, _)| id == &request.request_id)
        {
            return if payload == bytes {
                response.clone()
            } else {
                json!({"version":1,"requestId":request.request_id,"ok":false,"error":{"code":"request_id_conflict"}})
            };
        }
    }
    let response = match dispatch(app, &request).await {
        Ok(data) => json!({"version":1,"requestId":request.request_id,"ok":true,"data":data}),
        Err(code) => {
            json!({"version":1,"requestId":request.request_id,"ok":false,"error":{"code":code}})
        }
    };
    if let Some(cache) = completed.as_mut() {
        if cache.len() >= 128 {
            cache.pop_front();
        }
        cache.push_back((request.request_id, bytes.to_vec(), response.clone()));
    }
    response
}
