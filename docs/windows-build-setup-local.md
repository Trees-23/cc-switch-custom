# 本机 Windows 构建环境与二开仓库

更新：2026-12-25。

## 安装后验证结果

用户已完成安装，`vswhere` 确认完整、可启动且无需重启。安装位置为 `D:\software\Microsoft Visual Studio`，MSVC 工具版本 14.44.35207，Windows SDK 10.0.26100.0；Tauri 环境检查确认 MSVC、Rust 1.95 与 WebView2 均可用。

已实际完成完整桌面 Release 构建（不是实验组件或 `cargo check`），首次耗时 9 分 24 秒：

- EXE：`src-tauri/target/release/cc-switch.exe`，约 55.8 MiB，已校验为 x64 Windows GUI PE。
- MSI：`src-tauri/target/release/bundle/msi/CC Switch_4.0.61_x64_en-US.msi`，约 19.23 MiB。
- 可复现入口：`scripts/Build-WindowsLocal.ps1`，可加 `-PrepareFrontend` 与 `-Bundle`。

WiX 自动下载曾超时，现已通过本机网络代理下载，并与 Tauri 2.12.4 源码中固定的 SHA-256 校验一致后放入用户缓存。重复打包曾提示二进制类型标记已不存在，本地验收包改用 `--no-binary-patching`；本地包禁用 updater 签名产物且不使用官方签名密钥，不用于官方更新分发。

构建日志：`D:\Code\Worker\.brimdeck-tools\cc-msvc-release-build.log`；打包日志：同目录 `cc-msvc-msi-bundle.log`。本次没有安装 MSI、替换日常程序或启动新 EXE；GUI 运行行为与二开功能集成仍需后续独立验收。下文的缺少组件和手动安装说明是此前背景，当前已解除。

## 仓库

- 个人私有仓库：<https://github.com/Trees-23/cc-switch-custom>。
- `origin`：个人仓库；默认推送目标为 `origin`。
- `upstream`：官方仓库，只用于拉取和合并，push URL 已禁用。
- `main`：保留官方源码基线；`feature/relay-environments`：当前环境隔离二开工作。
- 仓库初建时关闭 GitHub Actions，避免导入官方工作流后自动运行发布和定时任务；需要自己的 CI 时再定向开启。
- Windows GitHub CLI 已登录 `Trees-23`。不在文档、仓库或脚本中保存访问令牌。

## 本机当前缺少什么

完整 Windows 桌面程序应按项目 `rust-toolchain.toml` 的 Rust 1.95 与 MSVC 工具链构建。早期实验组件使用的 GNU / MinGW 编译结果，不等同于完整 Tauri 桌面构建。

本机 `vswhere` 没有发现有效的 Visual Studio C++ 构建工具安装。之前自动执行静默安装的命令被工具执行策略拒绝，只返回 `blocked by policy`，没有提供更细的命中原因。不能将其解释成杀毒拦截、安装器损坏或许可证问题。

Microsoft 官方安装器已下载并验证 Authenticode 签名有效：

`D:\Code\Worker\.brimdeck-tools\vs_BuildTools.exe`

## 用户只需完成一次安装

1. 在资源管理器中双击上述安装器；若 Windows 弹出 UAC，请确认发布者为 Microsoft Corporation 后允许。
2. 安装界面勾选“使用 C++ 的桌面开发”。
3. 确保包含 MSVC v143（VS 2022）x64/x86 编译工具，以及一个 Windows 10 / 11 SDK，建议 Windows 11 SDK 10.0.22621 或更新版本。
4. 不需要安装完整 Visual Studio IDE。安装位置可以放在 D 盘；C 盘仍需保留安装缓存、共享组件空间。
5. 安装完成后告知开发者“安装好了”；仅在安装器要求时重启。

不需要提供 GitHub Token、密码、私钥或管理员密码。UAC 与安装器交互由用户本人完成。

## 已经准备好的部分

- Windows GitHub CLI 已登录，个人私有仓库已创建。
- 已单独安装 Rust `1.95.0-x86_64-pc-windows-msvc`，并安装 `rustfmt`、`clippy`，未修改系统 PATH。
- 已按锁文件使用 pnpm 10.12.3 完成前端依赖安装。
- `pnpm run typecheck` 已通过。
- `pnpm run build:renderer` 已通过；Vite 给出的资源块大小提示不影响本次前端构建成功。

## 安装后开发者负责

1. 用 `vswhere` 定位 C++ 工具链和 Windows SDK，用 `VsDevCmd.bat` 建立当前构建进程的环境。
2. 使用项目固定的 Rust 1.95 MSVC 工具链，安装 `rustfmt`、`clippy`；不再用 stable 1.101 替代。
3. 准备项目固定的 pnpm，执行 `pnpm install --frozen-lockfile`、前端检查和 `pnpm build:renderer`。
4. 构建完整 Tauri 应用（先验证可执行文件，再验证安装包），不以 `cargo check` 或实验进程的通过替代。
5. 在隔离配置与禁用自更新、协议注册等副作用的前提下验证 GUI 启动；不覆盖原安装和日常 Key。
6. 记录编译日志、产物位置、测试结果与剩余问题。完整构建是否通过以实际产物为准，不能预先保证不存在源码或依赖问题。
