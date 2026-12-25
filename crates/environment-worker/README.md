# 独立环境工作进程原型

用于 BrimDeck 二开版的隔离验收，当前只接受 `sandbox-v1` 清单及路径中带 `brimdeck-lab-` 的实验目录。**不能用于日常配置，不是 CC Switch 桌面程序的替代品。**

## 已实现

- Windows / WSL × Claude / Codex 的显式目标与独立配置指针。
- 按组列出多个 Key 配置；IPC 目录响应不返回 Key、接口地址或本机路径。
- 直接编译复用官方 `src-tauri/src/live/floor.rs` 与 `live/patch/`，保留 JSON 用户字段及 TOML 注释、MCP 设置。
- 每目标跨进程文件锁、预期版本校验、首写备份、恢复初始内容。
- pending 写入日志及中断后的前滚恢复；外部编辑冲突时停止，不覆盖。
- 状态读取能发现外部改动。每个请求都有版本和请求 ID；输入有长度限制，错误只返回固定代码。
- 第三方 Codex 实验路由显式 `requires_openai_auth = false`；不会读取或改动 `auth.json`。

## 范围限制

本组件是新增的实验进程，不依赖完整 Tauri GUI 的启动。它复用字段定义和补丁器，**尚未复用生产 `ProviderService::switch` 的全部认证、模式和登录事务，也没有接入原 CC Switch UI**。

首轮仅支持合成的直连 API Key。官方订阅登录、账户切换、Key 增删与真实凭证存储、真实额度桥接、代理模式、模型目录等仍待实现。启用 Codex profile 或部分认证覆盖时会拒绝修改，不假装支持。

实验清单内的 Key 是合成字符串，可写入清单方便检查。**不要把真实 Key 放入该清单。** 日常版本必须使用既有凭证管理或受保护的本机存储。

配置文件与状态文件通过 pending 日志实现可恢复发布，不承诺外部程序并发写入时具有文件系统级原子事务。外部写入不参与本组件文件锁，最后比对与 rename 之间仍有竞争窗口；实验原型不应用到生产目录。

## 构建和检查

```powershell
cargo test --manifest-path crates/environment-worker/Cargo.toml
cargo build --release --manifest-path crates/environment-worker/Cargo.toml
```

本机验证使用独立安装的 GNU Rust 工具链及现有 MinGW。主项目 Tauri 编译仍需单独验证，不以此组件的编译成功代替。

运行：`cc-switch-environment-worker.exe --manifest <实验清单绝对路径>`，stdin/stdout 逐行 JSON。生产客户端不应直接接入此实验协议。

操作：`catalog`、`state`、`switch`、`restore`。后三项指定 `environment` 和 `tool`；写操作另需 `expectedRevision`，切换还需 `profileId`。传输使用父子进程私有 stdio，未开放端口或全局管道。

## 仓库约定

用户提供源码目录：`D:\Code\Worker\cc-switch`。二开分支为 `feature/relay-environments`。官方仓库作为 `upstream` 拉取更新，已禁用其推送地址；个人 `origin` 为 `https://github.com/Trees-23/cc-switch-custom.git`（私有仓库），不向官方推送。
