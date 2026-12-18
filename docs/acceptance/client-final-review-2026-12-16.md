# 三端安装、更新、汉化与配置审查

2026-12-16 · Windows x64 · Codex Desktop、Claude Desktop、Antigravity

## 已修复的问题

| 场景 | 原来的风险 | 处理与回归依据 |
| --- | --- | --- |
| 便携更新和故障恢复 | Claude 更新过早清理旧目录，登记或审计失败时可能丢失额外文件。恢复旧任务时也可能把旧版本报告当作新请求的结果 | [Claude 协调器](../../crates/workbench/src/coordinator/claude_portable.rs)与 [Codex 协调器](../../crates/workbench/src/coordinator/portable.rs)共用文件快照、流式复制和两代目录发布机制。模拟审计写入失败、同一路径换包、旧版恢复后再升级，核验最终版本和文件内容 |
| 目录归属 | 同名暂存目录或备份目录可能被当作本次安装创建的目录 | [目录发布器](../../crates/engines/installer/src/portable_publish.rs)在创建暂存目录前检查路径和已有记录。已有目录直接停止，创建失败时仅撤销本次记录。[离线测试](../../crates/engines/installer/tests/suite_e_offline/publication.rs)验证两个同名目录里的文件都保留 |
| 版本与安装包选择 | 预发布数字、四段包版本、构建后缀的比较不一致。商店外壳版本可能掩盖 Claude 应用降级 | [前后端共用测试数据](../../tests/fixtures/client_versions.json)。安装引擎持有产品锁后复核版本。Claude 便携升级比较两侧应用自身的版本。ARM64 只匹配清单实际提供的构建 |
| Windows 安装包签名 | 原来按普通扫描的 20 秒时限核验安装包。Codex 大包在本机两次到时，界面提示签名失败 | [安装器验证](../../crates/workbench/src/installer_trust.rs)单独使用 90 秒上限，普通扫描仍为 20 秒。超时阻止执行并允许重试。错误产品测试明确要求返回签名失败，避免把超时误算成拒绝成功 |
| 下载与重试 | 切换线路、刷新清单和并发操作后，早先的响应仍可能触发关闭应用或商店安装 | [安装流程](../../src/features/lifecycle/useLifecycle.ts)复用同一线路正在校验的清单，在重试前复核来源和清单。取消或校验失败立即停止。[前端回归](../../tests/frontend/lifecycle-safety.test.jsx)覆盖过期弹窗、旧缓存、并发拉取和降级提示 |
| 汉化和词库 | 三处入口的目标、备份与还原判定不一致。清除覆盖词库时可能删除无关 JSON | [统一目标判定](../../src/features/localization/clientMetadata.ts)并删除不可达的通用还原分支。[词库清理](../../crates/workbench/src/pack_updates.rs)只处理覆盖清单与按摘要命名的受管文件。生效版本重新从后端读取 |
| 配置与密钥 | 受限发行版可能读取已隐藏服务商的密钥。编辑生效项后，同内容的副本可能被标为生效。可选插件失败可能掩盖配置已保存的事实 | [配置引擎](../../crates/engines/connections/src/switch/provider_library.rs)在读取密钥前检查端点策略，保留待应用项的身份。[配置页](../../src/features/connections/ConnectionsPage.tsx)分别报告保存、切换和插件安装结果 |

## 用户文件与兼容性

便携更新会将旧目录中未列入安装清单的普通文件保留在相邻的 `<目录名>-Preserved-Files-<事务编号>`。旧副本缺少文件清单时，保守保留其全部普通文件，可能增加磁盘占用。代码清理保留了历史发布记录的恢复逻辑和旧版 IPC 兼容入口。

## 验证范围

| 验证 | 结果 |
| --- | --- |
| Rust 工作区与定向复测 | 按测试名合并各轮最终结果，595 项默认测试通过。首次工作区测试中受沙箱限制的 Windows 侧栏权限及桌面协议测试在宿主环境复测通过。另一次定向测试发现源包校验文件被移除后恢复失败，修复后重跑 4 组共 67 项通过 |
| Windows 安装包 | 只读核验 Codex 26.1209.32027、Claude 19.9903.0、Antigravity 2.40.0，三个包均通过对应产品校验，并在指定错误产品时被拒绝。整个测试耗时约 87 秒，未运行安装程序 |
| [原始资源回归](../../crates/workbench/tests/release_localization.rs) | Release 构建下 4 项全部通过。Codex 26.1209.22210 和 Antigravity 2.40.0 使用项目本地样本，Claude 19.9903.1 使用本机原始备份的临时副本。分别生成简、繁体补丁计划并校验 Claude 消息参数 |
| 前端与浏览器 | 生产构建、TypeScript 未使用项检查、76 项脚本测试、225 项组件与交互测试、11 组 Edge 实际浏览器测试通过 |
| 静态检查 | Rust 格式、Clippy 和 Git 差异空白检查通过。Clippy 带代码位置的 9 条警告与修改前一致，构建仍有 ts-rs 属性解析提示 |

Rust 合计 600 项通过，包含 595 项默认用例、1 项签名用例和 4 项原始资源用例。额外的 Windows 协议测试单独计。默认忽略的 32 项中本轮单独运行了上述 5 项，剩余 27 项未单独执行。未对日常使用的客户端执行安装、升级、汉化写入或配置切换。macOS 和 Linux 只覆盖分支逻辑与模拟场景。

### 汉化结果与资源占用

Codex 每种语言核验 328 个菜单键，补丁计划涉及 8 个文件。Antigravity 每种语言涉及 11 个文件。Claude 每种语言在主界面消息中匹配 52,567 / 53,085 个 ID，动态消息匹配 52 / 52，已映射译文的参数不兼容和应写未写均为 0。未匹配的 518 个主界面 ID 沿用原值。

使用 `cargo test --release --locked -p workbench --test release_localization -- --ignored --test-threads=2 --nocapture`，原包变量见[原始资源说明](client-lifecycle-localization-2026-12-13.md)。四项合计 210.99 秒，测试进程峰值工作集约 7.34 GiB。此值覆盖整个测试进程，不能直接推算单次汉化占用。为避免并行占用内存，在 Claude 简体核验后停止了重复的调试版测试，以上结果取自完整的 Release 测试。

## 四项架构改造的验收

以下改造已在本轮实施。各端实包性能、逐文件校验和回归范围见[三端架构改造复测](client-architecture-2026-12-16.md)。

1. [配置库发布](../../crates/engines/connections/src/switch/provider_library.rs)与客户端写入共用目标锁，按提交决定补发或撤销，避免误覆盖新配置。
2. [安装结果](../../crates/workbench/src/installer_trust.rs)分别记录进程、实际版本、便携同步与重新汉化状态。
3. [清单安装能力](../../crates/workbench/src/installer_trust.rs)由后端针对宿主平台、来源和文件格式计算。列表与一键更新共用[版本判定与操作选择](../../src/features/lifecycle/clientUpdates.ts)。
4. [归档分析](../../crates/foundation/i18n-pack/src/js_patch.rs)逐模块释放语法树，压缩依赖图，复用与语言无关的受保护字段判定。
