use super::*;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};

fn current_user_security() -> std::io::Result<Vec<u16>> {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, LocalFree},
        Security::{
            Authorization::ConvertSidToStringSidW, GetTokenInformation, TokenUser, TOKEN_QUERY,
            TOKEN_USER,
        },
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    };
    unsafe {
        let mut token = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(std::io::Error::last_os_error());
        }
        let mut needed = 0;
        GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut needed);
        let mut buffer = vec![0usize; (needed as usize).div_ceil(std::mem::size_of::<usize>())];
        if GetTokenInformation(
            token,
            TokenUser,
            buffer.as_mut_ptr().cast(),
            needed,
            &mut needed,
        ) == 0
        {
            let error = std::io::Error::last_os_error();
            CloseHandle(token);
            return Err(error);
        }
        let user = &*(buffer.as_ptr().cast::<TOKEN_USER>());
        let mut text = std::ptr::null_mut();
        let converted = ConvertSidToStringSidW(user.User.Sid, &mut text);
        let error = std::io::Error::last_os_error();
        CloseHandle(token);
        if converted == 0 {
            return Err(error);
        }
        let mut len = 0;
        while *text.add(len) != 0 {
            len += 1;
        }
        let sid = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
        LocalFree(text.cast());
        // Explicit TokenUser rather than OW: an elevated token's default owner
        // may be the Administrators group, which is broader than this user.
        Ok(format!("O:{sid}D:P(A;;GA;;;{sid})\0")
            .encode_utf16()
            .collect())
    }
}

fn bind(name: &str, first: bool, sddl: &[u16]) -> std::io::Result<NamedPipeServer> {
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::{
            Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW,
            SECURITY_ATTRIBUTES,
        },
    };
    let mut descriptor = std::ptr::null_mut();
    // The protected DACL grants only the explicit process user SID.
    unsafe {
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            1,
            &mut descriptor,
            std::ptr::null_mut(),
        ) == 0
        {
            return Err(std::io::Error::last_os_error());
        }
        let attributes = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor,
            bInheritHandle: 0,
        };
        let result = ServerOptions::new()
            .first_pipe_instance(first)
            .reject_remote_clients(true)
            .max_instances(16)
            .create_with_security_attributes_raw(
                format!(r"\\.\pipe\{name}"),
                &attributes as *const _ as *mut _,
            );
        LocalFree(descriptor);
        result
    }
}

pub(super) fn start(app: tauri::AppHandle) {
    // Tokio's overlapped pipe registration requires its I/O reactor. Tauri
    // invokes setup on the UI thread, outside that runtime.
    tauri::async_runtime::spawn(async move {
        let name = format!("cc-switch-brimdeck-{}", uuid::Uuid::new_v4());
        let security = match current_user_security() {
            Ok(value) => value,
            Err(_) => {
                log::warn!("本机联动用户身份读取失败");
                return;
            }
        };
        let server = match bind(&name, true, &security) {
            Ok(server) => server,
            Err(_) => {
                log::warn!("本机联动管道创建失败，联动未启动");
                return;
            }
        };
        let discovery = crate::config::get_app_config_dir().join("brimdeck-bridge.json");
        let value = json!({"version":1,"pipeName":name,"processId":std::process::id()});
        if crate::config::atomic_write_private(
            &discovery,
            &serde_json::to_vec(&value).expect("discovery"),
        )
        .is_err()
        {
            return;
        }
        let permits = std::sync::Arc::new(tokio::sync::Semaphore::new(8));
        let mut next = server;
        loop {
            if next.connect().await.is_err() {
                break;
            }
            let connected = next;
            next = match bind(&name, false, &security) {
                Ok(server) => server,
                Err(_) => break,
            };
            let Ok(permit) = permits.clone().try_acquire_owned() else {
                continue;
            };
            let handle = app.clone();
            tokio::spawn(async move {
                let _permit = permit;
                let mut reader = BufReader::new(connected.take(65_537));
                let mut bytes = Vec::new();
                if !matches!(tokio::time::timeout(Duration::from_secs(5),reader.read_until(b'\n',&mut bytes)).await,Ok(Ok(n)) if n>0 && n<=65_536 && bytes.last()==Some(&b'\n'))
                {
                    return;
                }
                let response = respond(&handle, &bytes).await;
                let mut pipe = reader.into_inner().into_inner();
                if let Ok(mut bytes) = serde_json::to_vec(&response) {
                    if bytes.len() > 4_000_000 {
                        return;
                    }
                    bytes.push(b'\n');
                    let _ =
                        tokio::time::timeout(Duration::from_secs(5), pipe.write_all(&bytes)).await;
                }
            });
        }
    });
}
