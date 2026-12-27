# BrimDeck 本机联动（个人二开）

仅在 `CC_SWITCH_ENVIRONMENTS_PREVIEW=1` 时启用。官方 upstream 禁止推送；本分支仅发布到个人 origin。此功能仍限于 Claude/Codex 直连，未扩大原环境预览的其他写入边界。

桥接在原进程内复用环境化供应商服务、认证准备和事务；没有第二个直接改库的实现。Windows 命名管道 DACL 仅授予 TokenUser SID，拒绝远程。discovery 在应用数据目录 `brimdeck-bridge.json`，包含版本、随机管道名和 PID。

JSON 行协议 version=1，UUID requestId；操作 catalog/quota/switch/ackImport。引用包含 environment/environmentId/tool/providerId，使用还需 expectedRevision。目录返回显示元数据、当前指针、随机 revision 和已验证工具目录供原日志只读统计；不导出 Key、完整配置或 OAuth 登录。

切换在原环境写锁内复核目标配置和当前指针；相同变更请求重放结果，不同载荷拒绝。发布后无法确认状态或客户端断线时视为结果不确定，调用者不得盲目重试。quota 查询结束后复核配置；星渡日期使用模型 Key，在 CC Switch 内查询 daily_usage，上海自然日汇总 actual_cost/total_tokens/requests。缺失字段和401不补零，不跟随重定向发送Key。

原菜单“添加到 BrimDeck”写持久导入意图，BrimDeck 保存显示绑定后 ack；目录读取不会自动发起导入，选择显示配置也不切换。

2026-12-27：70项环境测试含实际WSL、4项桥接专项（部分重叠）、48项相关前端回归通过。最终Release EXE内嵌renderer，实际Rust/C#管道30项、当前用户DACL、原WebView/原WPF岛双向刷新及隔离失败/重启检查通过。真实官方HTTP/网页登录未用真实账号验收，官方丰富UI另用受控协议数据验证。

构建 `scripts/Build-WindowsLocal.ps1 -PrepareFrontend`；环境测试 `scripts/Test-ExecutionEnvironments.ps1`；原生隔离 `scripts/Test-NativeEnvironmentAcceptance.ps1`。完整Spec/验收/下一步维护在相邻BrimDeck仓库 `docs/zh-CN/relay-environment-spec.md`、`relay-stage7-acceptance.md`、`relay-stage8-plan.md`。尚未迁移真实配置、未安装覆盖日常版。
