//! Adjacent, explicit personal-delivery profile. Never changes the OS home or
//! reads the original application's path-store when using a separate data root.
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Profile {
    version: u8,
    application: String,
    profile_id: String,
    data_directory: PathBuf,
    update_mode: String,
}
static PROFILE: OnceLock<Profile> = OnceLock::new();

fn read(path: &Path) -> Result<Profile, String> {
    if std::fs::metadata(path).map_err(|_| "无法读取二开启动配置")?.len() > 16_384 {
        return Err("二开启动配置过大".into());
    }
    let profile: Profile = serde_json::from_slice(&std::fs::read(path).map_err(|_| "无法读取二开启动配置")?)
        .map_err(|_| "二开启动配置无效")?;
    if profile.version != 1 || profile.application != "cc-switch" || profile.update_mode != "manual"
        || profile.profile_id.is_empty() || profile.profile_id.len() > 32
        || !profile.profile_id.bytes().all(|c|c.is_ascii_lowercase() || c.is_ascii_digit() || c==b'-')
        || !profile.data_directory.is_absolute()
        || profile.data_directory.components().any(|c| matches!(c,std::path::Component::ParentDir))
        || std::fs::read(profile.data_directory.join(".relay-data-owned")).ok().as_deref() != Some(b"relay-data-v1:cc-switch")
    { return Err("二开启动配置或数据目录标记无效，未回退到原版目录".into()); }
    Ok(profile)
}

pub(crate) fn configure(context: &mut tauri::Context<tauri::Wry>) -> Result<(), String> {
    let executable=std::env::current_exe().map_err(|_| "无法确定二开启动路径")?;
    let file=executable.parent().ok_or("无法确定二开启动路径")?.join("relay-profile.json");
    match std::fs::metadata(&file) {
        Err(e) if e.kind()==std::io::ErrorKind::NotFound => return Ok(()),
        Err(_) => return Err("无法读取二开启动配置，未使用原版目录".into()),
        Ok(_) => (),
    }
    let profile=read(&file)?;
    context.config_mut().identifier=format!("com.trees.ccswitch.{}",profile.profile_id);
    if let Some(deep_link)=context.config_mut().plugins.0.get_mut("deep-link") {
        *deep_link=serde_json::json!({"desktop":{"schemes":["ccswitch-trees-relay"]}});
    }
    for window in &mut context.config_mut().app.windows {
        window.data_directory=Some(profile.data_directory.join("webview"));
    }
    PROFILE.set(profile).map_err(|_| "二开启动配置重复初始化".to_string())?;
    Ok(())
}
pub(crate) fn active()->bool { PROFILE.get().is_some() }
pub(crate) fn data_directory()->Option<PathBuf> { PROFILE.get().map(|p|p.data_directory.clone()) }

#[tauri::command]
pub(crate) fn get_relay_delivery_status()->serde_json::Value {
    serde_json::json!({"custom":active(),"manualUpdatesOnly":active(),"repository":"https://github.com/Trees-23/cc-switch-custom"})
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn environment_delivery_profile_requires_owned_root_and_never_falls_back() {
        let temp=tempfile::tempdir().unwrap();
        let file=temp.path().join("relay-profile.json");
        let value=serde_json::json!({"version":1,"application":"cc-switch","profileId":"trees-relay","dataDirectory":temp.path(),"updateMode":"manual"});
        std::fs::write(&file,value.to_string()).unwrap();
        assert!(read(&file).is_err());
        std::fs::write(temp.path().join(".relay-data-owned"),b"relay-data-v1:cc-switch").unwrap();
        assert_eq!(read(&file).unwrap().data_directory,temp.path());
        for (field,bad) in [("profileId","../original"),("updateMode","official"),("dataDirectory","relative"),("application","brimdeck")] {
            let mut changed=value.clone(); changed[field]=bad.into();
            std::fs::write(&file,changed.to_string()).unwrap();assert!(read(&file).is_err());
        }
    }
}
