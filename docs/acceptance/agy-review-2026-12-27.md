# CCA-App-Manager 审查复核与修复记录

复核基准为 Phase 1 里程碑 `0a744e7` 及同一工作区的并行改动。下表沿用收到的审查编号。复核时将实际入口与底层 API 分开验证，回归使用合成安装、独立目录、测试凭据及模拟驱动。

## 结论和覆盖

| 编号 | 结论与处理 | 定位与验证 |
| --- | --- | --- |
| 1 | 官方卸载器的工作目录和立即判定整个根目录消失确有问题。使用安装树外的临时目录。Squirrel 须先证明原有载荷消失，核对原目录身份和更新器摘要，仅清理已识别外壳。Antigravity 在锁外最多轮询 60 秒，重新加锁后核实载荷、目录及仅含已知日志或空 resources 的残留。遇到取消、未知文件、替换目录或链接即保留后续数据。 | `crates/workbench/src/deep_clean/{platform,native,mod}.rs`、`deep_clean/tests/acceptance.rs`。分别模拟退出码 0 但取消、子进程延迟、Squirrel 残壳、目录替换及未知文件。无法据此推断任意版本的厂商卸载器都会保留相同外壳。 |
| 2 | Claude 休眠网关原先可能在凭据写入失败时留下半成品。保存与同步共用带阶段的 pending.json，先验证凭据、槽位和仅在凭据库保存的前像，再发布宿主文件及 current.json。中断后核验每个文件仍为旧值或已应用值，第三方编辑冲突时保留恢复记录。 | `crates/engines/connections/src/switch{.rs,/dormant.rs}`、`tests/switch/gateway_recovery.rs`。覆盖存储拒绝、写入中断、库发布、冲突保留和重放。 |
| 3 | 外部余额模块的可选核验不能替代内嵌路由模块核验。新安装、自动恢复和重放均在实际装入前比对主程序与 .node。五处文件检查改按实际重解析标签判断。 | `crates/adapters/codex/src/{account_portal,plugins,locale_toml}.rs`、`workbench/src/{compatibility/preferences,coordinator/codex_native_mcp}.rs`。见 `crates/workbench/tests/support/codex_addon_abi.rs` 的四类 PE 正反矩阵、无余额模块、缺宿主及伪 MZ 夹具。 |
| 4、5 | Codex 读端统一校验可打印 ASCII，沿用已有 8 KiB 读取上限及 2 KiB 编辑上限。本机分支同样检查类型。双栈 TUN 只在受支持路径且地址精确配对时剔除匹配的 AAAA，其他不安全或混合地址继续拒绝。 | `crates/adapters/{codex/src/account_portal/main.cjs,shared/portal-main-helpers.cjs}`、`scripts/test-codex-account-portal-https.cjs`。另对独立导出的门户代码验证。 |
| 6 | 工作台原本已拦截一般受管原生卸载和非单根关进程。底层卸载仍需释放资源、重取锁、复核计划、产品及本体后再清理。进程守卫显式拒绝空根和多根，按所选副本匹配嵌套 helper，核实退出后计入审计。 | `crates/engines/installer/src/uninstall.rs`、`installer/tests/suite_e_offline/uninstall.rs`、`crates/workbench/src/process_guard.rs`。未运行真实卸载、真实提权或强制终止桌面进程。 |
| 7 | 扫描登记非活跃并存副本，保留物理根的首选次序。macOS 删除一份后保留其余副本。仅有插件和有效备份时两布局均能完整还原，单独关汉化仍要求存在汉化。 | `crates/workbench/src/scan.rs`、`scan/{macos,capabilities}.rs`、`src/features/localization`、`tests/frontend/client-controls.test.jsx`。 |
| 8.1、8.2 | 分开处理保存刷新与明确切换。同一线路保留门户槽位、多模型及档位，禁止刷新直接替换活跃的其他网关。重读并核对代次。探测额外校验实际协议与请求头。 | `crates/workbench/src/coordinator/{connections,antigravity_portal}.rs`、`crates/engines/connections/src/profiles/{mod,antigravity}.rs`，覆盖槽位反转、非根路径、协议与自定义请求头。 |
| 8.3 | USD 从验证器传到管理器、账户窗口、CLI 和 MCP 侧栏。保留人民币 IPC 数字格式，美元带明确单位，隐私状态移除两种余额，人民币预警阈值不套用到美元。 | `verifier/src/portal/tests.rs`、`src-tauri/tests/support/{portal_account_cases.rs,portal_sidebar_account.cjs}`、`tests/frontend/portal-currency.test.jsx`。旧的 USD 不支持用例改为 EUR 和非法小写单位，并添加 USD 正负值、零值、回显密钥及无效响应测试。 |
| 8.4 | Linux 凭据槽使用 Secret Service 所在 D-Bus 连接的独占名称，限时退避，不能获得所有权时不写，传输错误不重试写入。Linux 路径不再持有本地凭据库文件锁执行 D-Bus 调用，凭据分块及存储格式不变。 | `connections/src/vault/{linux,session_lease}.rs`、`vault.rs`。连接断开时总线释放名称。验证了争用、拒绝及 Linux 目标编译，未在实际 Linux 桌面操作凭据库。 |
| W-P1-1 | 临时模型收据先写入同步过的同目录临时文件，再无覆盖发布。损坏、超长、旧路径不匹配时隔离旧证据，不用旧值覆盖用户列表。Rust 在预览时仅读取，核对目录、原默认值、受管模型和完整列表摘要，在事务中保留真实前像。 | `crates/engines/connections/src/switch/gateway_overlay.rs`、`gateway_recovery.rs`、`crates/adapters/antigravity/src/portal/main.cjs`、`scripts/test-antigravity-routing.cjs`。 |
| W-P1-2 | Codex 项目或 CLI 层覆盖上下文窗口和自动压缩上限时拒绝热切换。切回官方只还原确实改过的受管整数，保留未接管字段、注释及用户其他配置。 | `crates/adapters/codex/src/account_portal/route-switch.cjs`、`scripts/test-codex-route-switch.cjs`、`connections/src/profiles/{codex,tests}.rs`。 |
| 补充项 | Codex 恢复时优先处理独立的 thread-sync.json。Windows 补充 LocalAppData 和受信商店来源的缓存目录，限制在对应应用的 Code Cache 叶目录。not-listed 重试仍要求新 Key。模型桥转发压缩响应时保留 Content-Encoding。两个 stdio 入口在原始输入阶段按 64 KiB 限流，整帧仅报一次错，遇分隔符恢复。 | `switch/codex_live.rs`、`tests/switch/portal_legacy.rs`、`coordinator/code_cache.rs`、`scripts/test-portal-widget-layout.cjs`、`portal/model-gateway.cjs`、`src-tauri/src/portal_package/rpc.cjs`、`scripts/test-portal-transition.cjs`。 |

## 需要纠正的审查建议

Electron 的 [Fuse Wire 说明](https://github.com/electron/electron/blob/main/docs/tutorial/fuses.md) 将 `r` 定义为已移除。该字节不能说明当前完整性校验实际关闭。[官方 FuseState 定义](https://github.com/electron/fuses/blob/main/src/constants.ts) 中 Inherit 是 `0x90`。[写入实现](https://github.com/electron/fuses/blob/main/src/index.ts) 遇到 Inherit 保留原始值。因而不把 `r`、字符 `4` 或 `0x90` 解释为明确关闭。新增 `binary-inspect/src/tests.rs` 边界测试，保留原有拒绝断言。

## 工作区边界

- 独立修复按文件或增量提交，原有的模型桥、上下文窗口和排序等并行修改原地保留。依赖这些未提交功能的 JS 启动覆盖与压缩转发、窗口漂移恢复及配套回归随对应文件保留在工作区。只取 Git 提交不会带走这些在途能力。
- 未触发管理器或兼容数据发布，没有修改管理器版本。Cargo.lock 仅将已锁定的 binary-inspect 和 zbus 加入相应现有包的依赖列表。
- 真实 Windows 厂商向导、UAC、OneDrive 脱机文件、macOS 多副本卸载和 Linux 桌面凭据库需在对应环境复验。交叉编译和模拟夹具不等于真机验收。
