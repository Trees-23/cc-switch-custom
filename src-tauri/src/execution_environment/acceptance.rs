//! Isolated native acceptance uses the real runtime and IPC, with a different
//! single-instance ID and WebView data directory from the daily installation.
pub(crate) fn configure(context: &mut tauri::Context<tauri::Wry>) -> Result<(), String> {
    if std::env::var_os("CC_SWITCH_NATIVE_ACCEPTANCE").as_deref() != Some(std::ffi::OsStr::new("1"))
    {
        return Ok(());
    }
    if !super::registry::preview_enabled() {
        return Err("原生隔离验收必须启用环境作用域".into());
    }
    let root = crate::config::test_home_override().ok_or("原生验收必须指定独立测试目录")?;
    let root = std::fs::canonicalize(&root).map_err(|_| "原生验收目录不存在")?;
    if crate::config::is_wsl_path(&root)
        || !root
            .file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with("native-acceptance-"))
        || std::fs::read(root.join(".acceptance-owned"))
            .ok()
            .as_deref()
            != Some(b"cc-switch-native-acceptance-v1")
    {
        return Err("原生验收目录缺少专用标记，未启动客户端".into());
    }
    let digest = crate::live::engine::sha256_hex(root.to_string_lossy().as_bytes());
    context.config_mut().identifier = format!("com.trees.ccswitch.acceptance{}", &digest[..12]);
    for window in &mut context.config_mut().app.windows {
        window.data_directory = Some(root.join("webview"));
    }
    Ok(())
}
