# 独立安装与联动配置

两个应用是独立程序，不要求相同父目录。建议结构：

```text
<软件目录>/CCSwitch-Custom/     完整 CC Switch 发布目录
<软件目录>/BrimDeck-Custom/    完整 BrimDeck 发布目录（包含.NET运行时或系统已装运行时）
<私有数据目录>/CCSwitch/
<私有数据目录>/BrimDeck/
```

## 当前实现的启动模式

| 用法 | CC Switch | BrimDeck |
| --- | --- | --- |
| 不提供二开profile | 保留上游默认启动路径/行为，不能当作已隔离安装 | 保留上游原有功能，不启用CC Switch岛内联动 |
| 提供有效二开profile | 独立数据与身份，启用Windows/WSL作用域和本机桥接 | 独立数据与身份，启用原岛联动用量面板；原其他页面保留 |
| 只运行其中一个 | CC Switch可独立管理当前支持范围内的配置 | 原音乐等功能可用；联动导入/刷新/使用需要魔改CC Switch后台运行 |

BrimDeck联动模式仍需配置有效的CC Switch数据目录及标记，哪怕CC Switch进程暂时没启动。当前不是自动发现/首次设置向导；普通模式与联动模式的差别须如实理解。CC Switch可关到托盘，不能完全退出后仍要求岛切换。CLI已经使用的配置不依赖两程序常驻。

## profile模板

以下是占位符，不可照抄路径；替换为本机绝对路径。不要分发维护者的真实profile或私有数据库。

CC Switch EXE旁的`relay-profile.json`：

```json
{"version":1,"application":"cc-switch","profileId":"my-relay","dataDirectory":"C:\\YOUR_PRIVATE_DATA\\CCSwitch","updateMode":"manual"}
```

BrimDeck EXE旁的`relay-profile.json`：

```json
{"version":1,"application":"brimdeck","profileId":"my-relay","dataDirectory":"C:\\YOUR_PRIVATE_DATA\\BrimDeck","ccSwitchDataDirectory":"C:\\YOUR_PRIVATE_DATA\\CCSwitch","updateMode":"manual"}
```

两个数据根分别需要UTF-8标记文件`.relay-data-owned`，内容精确为`relay-data-v1:cc-switch`和`relay-data-v1:brimdeck`（不带额外换行）。profile损坏/标记不对会拒绝，不能用删除profile的方法绕过后再误写原版数据。

数据库/设置迁移必须从你自己的当前数据制作一致性副本。源码中的`scripts/delivery`和本机验证文档记录维护者部署过程，有本机假设，**不是通用一键安装器**。首次普通使用不会凭空提供WSL绑定：需要明确的同一发行版/用户的Claude/Codex目录；未绑定WSL时不回退Windows。不要直接修改运行中的SQLite或复制旧OAuth覆盖轮换凭据。

## 使用与独立启动

1. 分别运行两个完整目录内的EXE，不需要联合启动器；只用CC Switch时无需BrimDeck。
2. 在CC Switch选择Windows/WSL，添加/编辑供应商。仅点击“使用”会写实际CLI配置。
3. 原更多菜单“添加到BrimDeck”，或岛内＋选择指定配置；不会自动带入同站其他Key。
4. 岛上选择显示Key不切换；“使用”才切换；列外“移除”需确认，只删除显示。
5. 原版与魔改版不要同时写同一实际CLI配置。两个后台登录启动项独立，但磁盘是否可用由Windows登录环境决定。

## 构建

CC Switch：按当前`rust-toolchain.toml`、Node/pnpm配置及Tauri构建要求安装MSVC/Windows SDK/WebView2，执行前端安装/类型检查和`pnpm build`；独立Cargo发布必须启用`tauri/custom-protocol`才能内嵌界面。本机`scripts/Build-WindowsLocal.ps1`的工具路径需要按环境调整。

BrimDeck：安装.NET 10 SDK，`dotnet build src/BrimDeck/BrimDeck.csproj -c Release`；自包含发布：`dotnet publish src/BrimDeck/BrimDeck.csproj -c Release -r win-x64 --self-contained true -p:PublishSingleFile=false -o <独立输出目录>`。保留完整输出、LICENSE、ThirdPartyNotices，不只复制小EXE。

无通用公开发行包时，从源码构建；不要把上游release当作已包含本fork功能。手动更新避免官方自动更新覆盖。后续维护使用同目录[安全更新提示词](SAFE_UPDATE_PROMPT.md)。
