# CC Switch Custom · Windows / WSL 魔改版

[English](#english-summary) · [简体中文](README_ZH.md) · [配套 BrimDeck Custom](https://github.com/Trees-23/BrimDeck-custom) · [上游 CC Switch](https://github.com/farion1231/cc-switch)

这是基于 **farion1231/cc-switch** 的独立二开项目，非官方发行版。目标是尽量保留原供应商页面，在 Windows 桌面分别管理 Windows / WSL 的 Claude、Codex 配置，并可选择与 BrimDeck 岛内额度显示联动。

> 原软件、原作者与许可证归上游所有。本 fork 不代表上游，也不与任何中转站建立默认账户或强制路由关系。新增能力的当前验证范围是 Windows 上的 Claude/Codex 直连，不能将上游全平台/全工具支持范围直接套到新增双环境模式。

## A → B：增加了什么

![原版与魔改版对照](docs/custom/images/before-after.png)

A 为仓库保留的上游 4.0.0 文档截图；B 为二开原生隔离验收截图，供应商和 Key 为合成数据。截图版本、平台与尺寸不同，用于展示交互增量，**不是像素级 UI 对照，也不展示真实账户账单**。

| 上游页面/工作流参考 | 本 fork 的增量 |
| --- | --- |
| 原供应商卡片、使用/编辑/添加操作 | 原布局保留；左上新增 Windows / WSL 分段，折叠显示 Win / WSL |
| 原配置管理路径 | 按环境保存供应商库、当前指针及事务恢复；查看环境不会改实际 CLI 文件 |
| 不通过此 fork 的本机桥接导入岛内 | 原“···”菜单增加“添加到 BrimDeck”，只导入选中的一条配置 |
| 通用用量脚本 | 精确识别星渡 `https://xindu.xyz`，内置 `/v1/usage` 余额与日期统计，无需每个新配置手写脚本 |
| 原应用身份和更新路径 | 有效 Custom profile 使用独立数据/单实例和独立自启动项，阻止官方安装包自动覆盖魔改 |

### 同一工具，两个目标

| Windows 目标 | WSL 目标 |
| --- | --- |
| ![Windows 隔离目标](docs/custom/images/after-windows.png) | ![WSL 隔离目标](docs/custom/images/after-wsl.png) |

界面标签仅显示 Windows / WSL，内部仍区分发行版与用户。名称来自所选环境 `Provider.name`，不按同名或同域名认作同一账户。供应商列表和 current 指针独立，**“使用”才写入对应实际配置**。

## 与 BrimDeck 的分工

- **本项目**：保存供应商/凭据，执行真实认证准备、配置切换、额度查询和事务恢复，可独立使用。
- **[BrimDeck Custom](https://github.com/Trees-23/BrimDeck-custom)**：原岛内主动导入、站点组、多 Key 显示选择、用量和使用入口；只保存显示引用。
- **本机桥接**：仅当前用户可访问的 Windows 命名管道、版本化请求、revision 守卫；不导出 Key/完整供应商配置/OAuth。

## 独立软件，可选联动

两个项目是两个独立应用，**不要求同一文件夹，也不要求一次启动两个**。

```text
D:/Apps/CCSwitch-Custom/     # 完整 CC Switch 程序目录
D:/Apps/BrimDeck-Custom/    # 完整 BrimDeck 程序目录
```

| 场景 | 是否需要另一个程序 |
| --- | --- |
| CC Switch 管理当前支持范围内的供应商/模型配置 | 不需要 BrimDeck |
| BrimDeck 音乐、天气、通知、系统监控等原有功能 | 不需要 CC Switch |
| BrimDeck 的 CC Switch 供应商导入、刷新额度和使用/切换 | 需要 **Custom CC Switch 在后台运行**，主窗口可以收进托盘 |
| 已配置好的 Claude/Codex CLI 调用模型 | 不要求两个管理软件常驻 |

BrimDeck 不另存模型 Key 或 OAuth，切换交给 CC Switch 原服务和事务完成。程序目录可以分开，联动通过 profile 中的 **CC Switch 数据目录**及当前用户命名管道发现，不靠 EXE 在同一文件夹。“联合启动”脚本只是一种可选快捷入口，不会自动导入、选供应商或切换 Key。

普通启动与联动模式有区别：不提供二开 profile 时保留上游默认行为；有效 profile 才启用独立数据/身份与双环境联动。BrimDeck 联动模式仍需有效的 CC Switch 数据目录和标记，暂未提供自动发现/首次设置向导。详见 [安装与配置](docs/custom/SETUP.md)。

## 星渡是不是绑定死了

不是默认供应商或代理。`src-tauri/src/services/xindu_usage.rs` 是 **专用站点适配器**，前端 `src/lib/xinduUsage.ts` 精确识别 HTTPS 的 xindu.xyz：使用当前配置自己的 Key 调 `/v1/usage`，不改模型/路由，不内置任何人的 Key，也不会把别的站点 Key 发给星渡。

这里确实显式写了星渡域名和接口，**不是所有中转站都遵循的通用协议**；其他站点继续原脚本/服务机制。1/7/30 日按上海时区含今天的自然日汇总 `daily_usage.actual_cost / total_tokens / requests`，字段缺失/401 不补零，拒绝重定向；余额与日期共用同次读取与缓存。

## 获取和构建

本仓库公开的是二开源码。请只把本 fork 的实际 Release 产物视为包含这些功能；**上游 Release 不包含本 fork 改动**，历史本机组合包也不是面向所有人的通用安装向导。

1. 阅读 [独立安装与配置](docs/custom/SETUP.md)，根据自己的目录准备 profile 和私有数据，不复制维护者的本机记录。
2. 按 `package.json` / `rust-toolchain.toml` 安装对应 Node、pnpm、Rust、MSVC 和 Windows SDK；Tauri 运行需要 WebView2。
3. 常规源码构建：`pnpm install --frozen-lockfile` → `pnpm typecheck` → `pnpm build`。直接 Cargo 发布必须带 `tauri/custom-protocol`，否则可能仍依赖开发服务器。
4. `scripts/Build-WindowsLocal.ps1` 是本机验证辅助脚本，其中工具路径需按环境调整。

完整构建、支持边界和协议说明见 [桥接说明](docs/relay-environment-bridge.md)。上游使用说明已保存在 [原英文 README](README.upstream.md) / [原中文 README](README.upstream.zh-CN.md)，其下载与赞助链接属于上游，不能当成本 fork 的发行承诺。

## 官方更新后如何保留魔改

两个仓库都附有可直接复制、**不依赖维护者电脑路径**的 [安全更新提示词](docs/custom/SAFE_UPDATE_PROMPT.md)。填写自己的源码、程序、数据路径与目标版本，交给助手执行：

> 读取本项目 `docs/custom/SAFE_UPDATE_PROMPT.md`，升级到官方【tag/commit】，保留定制功能；在独立升级分支适配、备份当前数据、完成双端兼容和原生隔离验证，再按我的安装授权交付。

基本流程：`fetch upstream → 独立升级分支合并适配 → 回归/双端联调 → 新包与回退方案 → 安装`。Git 无冲突不代表功能兼容，提示词也不等于自动升级保证。

- `upstream` 只拉取官方源码；个人 `origin` 保存修改，不向官方推送，不强推改写已发布历史。
- 当前二开数据继续保留，**不要重复首次 Activate，不要拿原版旧库覆盖已经使用的二开库**。
- 官方自动更新在有效 Custom profile 下被拦截，当前采用人工审阅后手动更新。
- 迁移目录或升级时保留完整运行时/DLL/profile，更新单独快捷方式、自启动项和卸载登记；不能只拿走一个 EXE。

## 当前边界与验证

新增的 Windows/WSL 作用域能力按 **Windows + Claude/Codex 直连**验证。路由/聚合/故障转移、非文件型 Codex 凭据、其他工具及未环境化的 MCP/Skills/全局提示词/云恢复等入口不因本 fork 自动获得双环境支持；受限入口会拒绝。未启用 Custom profile 时，上游普通模式行为保留。

官方原周期/重置/进度保留；官方“今日/七日”是所选环境本地 CLI 记录，不能当作按账户分开的账单，费用可能为估算。真实官方网页登录/网络未使用真实官方账号完成验收。星渡读取的是该凭证可见站点用量，同一 Key 在不同环境使用不代表两份独立账单。

曾通过实际 WSL、两端原窗口、Rust/C# 命名管道、离线/重启、导入/使用/移除、数据保留及相关核心/前端测试。具体批次见仓库内验收记录，筛选有重叠，不能简单累加；更换机器/版本后需重新验证。

## 贡献、隐私与许可证

请向本 fork 提交二开相关问题，附版本、复现步骤和去敏日志；**不要提交 Key、OAuth、个人数据库、真实配置或完整用量响应**。供应商适配器贡献应限制凭据发送目标、明确字段/时区/计费口径，并提供合成数据测试。

本项目保留上游 **MIT** 许可证，见 [LICENSE](LICENSE)。上游作者及贡献者版权不变，二开修改在现有许可证下提供。对比图 A 来源于上游仓库资源，B 来源于本 fork 合成验收；详见 [图片来源](docs/custom/images/SOURCES.md)。

## English summary

An independent, unofficial fork of [CC Switch](https://github.com/farion1231/cc-switch), focused on scoped Windows/WSL Claude/Codex direct configurations, explicit import into [BrimDeck Custom](https://github.com/Trees-23/BrimDeck-custom), a current-user local bridge, and a dedicated XinDu usage adapter. The original provider layout is retained. Both apps are independent; only optional island integration requires the custom CC Switch backend. Read [setup](docs/custom/SETUP.md) and copy the [safe update prompt](docs/custom/SAFE_UPDATE_PROMPT.md) before upgrading. No real credentials are bundled. MIT and upstream attribution are preserved.
