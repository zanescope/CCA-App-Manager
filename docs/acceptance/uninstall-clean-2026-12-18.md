# Windows 三端卸载与清理验收 · 2026-12-18

## 方案与通过条件

覆盖 Codex、Claude、Antigravity 的「卸载与清理」与受管安装分级卸载。以现有对话、附件、历史索引、项目配置和未选副本得到保留为前提。

| 环境 | 操作 | 通过条件 |
| --- | --- | --- |
| 当前 Windows 用户 | 只读发现安装、进程、历史目录，生成清缓存、卸载、含个人数据的预览 | 预览不执行。保留模式下任何命中对话的候选都必须排除或明确阻断。对比前后既有记录，区分活动会话自然新增 |
| 独立临时目录 | 使用三端目录布局，放入合成对话、历史库、配置和缓存。执行清理、卸载，再扫描 | 目标消失，保留项逐字节一致，目录外无删除，审计匹配。系统驱动、快捷方式和协议隔离 |
| 故障场景 | 切换目标、旧预览、进程复起、卸载器失败、重放、路径重叠、未完成事务和目录联接 | 拒绝越界、过期和未确认操作。失败不得显示全部成功。含个人数据的实际删除仅限合成样本 |

不关闭或启动当前用户的客户端，不对真实配置调用执行入口，不复制实际会话或登录数据，不移除真实商店包、凭据和注册项。记录仅保存汇总，验收范围及未验证项随实测结果列出。

## 现有记录核验

本轮 Windows 验收覆盖的 **9,922 个原有文件全部存在，原长度范围内的 SHA-256 全部匹配**。基线共 2,506,568,385 字节。两次遍历读取错误和跳过的链接均为 0。活动文件只追加时单列统计，新增文件不参与原有字节的判定。

| 客户端 | 基线文件数 | 复核文件数 | 缺失 | 原有字节变化 | 仅追加 | 新增 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Codex | 1,810 | 1,811 | 0 | 0 | 14 | 1 |
| Claude | 247 | 247 | 0 | 0 | 0 | 0 |
| Antigravity | 7,865 | 7,865 | 0 | 0 | 0 | 0 |

[核验脚本](../../scripts/check-uninstall-history.mjs)覆盖已存在的 Codex 会话、归档与历史索引，Claude 项目、会话、编辑历史和桌面本地会话目录，以及 Antigravity 对话、Brain、知识库及编辑历史。未记录会话名称、正文和逐文件摘要。运行中的 SQLite、浏览器数据库及云端记录不计入表内。其本地路径在预览范围检查或隔离样本中另行验证。

## 审查结果和修复

| 发现 | 修改与验证 |
| --- | --- |
| 旧的缓存规则包含 Claude 文件历史、任务和会话快照，Codex 任意包含 `.tmp-` 的文件，以及整个本地 Antigravity 目录 | [目录发现](../../crates/workbench/src/deep_clean/roots.rs)改成已知缓存子项与明确的临时文件格式。登录痕迹清理也保留 IndexedDB、Local Storage、Local State、离线存储、Codex web 和 Antigravity 应用状态 |
| 局部卸载可能清除未选版本的备份，整目录清理可能覆盖其他应用、对话或保留的副本 | [执行前检查](../../crates/workbench/src/deep_clean/safety.rs)核对目录重叠和便携清单，按安装加锁。L2 只选备份及事务子目录，保留锁和其他状态，遇到未恢复事务拒绝操作 |
| 系统包卸载的影响范围可能超出文件列表。卸载器失败后原流程还会尝试删除程序和用户文件 | 已有商店包容器时，保留个人数据的方案阻止删除对应商店包。排除 Codex 独立运行时。外部卸载失败时停止后续删除，执行前和外部卸载返回后重查进程 |
| 分级卸载重放使用额外的删除清单，可能与原预览、当前安装或当前用户根不符 | [引擎](../../crates/engines/installer/src/uninstall.rs)与[工作台](../../crates/workbench/src/coordinator/lifecycle.rs)重核登记、版本、删除目标、CLI 摘要、目录授权和未完成事务。覆盖替换文件、联接、配置迁移和删除后仅收尾 |
| 预览刷新可能沿用上次删除确认。切换客户端、关闭进程或请求延迟可能留下陈旧计划 | [前端状态](../../src/features/lifecycle/deepCleanState.ts)撤销确认并丢弃迟到响应。展示阻止原因，支持调整选择，区分部分失败与完成。发现中断的受管卸载时显示原计划入口 |

首轮真机测试发现 Codex 的 `Codex.exe` 是小型入口，改用当前包内的 `ChatGPT.exe` 并增加三端 `resources/app.asar` 副本。首轮受管预览还拒绝了两个清单外文件。现场 `LaunchCodex.exe` 与仓库构建产物的 SHA-256 一致，另一个文件为两行启动配置。两者在发布清单生成后由管理器写入。[修复](../../crates/engines/installer/src/portable_publish.rs)仅在 Codex 启动器标记、配置格式和清单内目标都匹配时认可该组合。单凭同名文件不能通过。预览没有修改现场清单。

## Windows x64 实测

真机的三端进程检查均报告有运行中的程序。表内数字为计划项数，含有阻止原因的计划也展示选择范围。没有执行这些计划。

| 客户端 | 发现 | 仅缓存 | 清理痕迹 | 卸载并清理 | 含 L4 的只读预览 |
| --- | ---: | ---: | ---: | ---: | ---: |
| Codex 商店包 26.1212.5555.0 及便携版 | 35 | 26 | 30 | 32，商店包阻止 | 35，需二次确认 |
| Claude 官网及商店包 19.9903.1.0、便携版 | 37 | 14 | 27 | 31，商店包阻止 | 37，需二次确认 |
| Antigravity 2.40.0 | 30 | 17 | 27 | 28 | 30，需二次确认 |

另行读取受管分级卸载计划，Codex 4 项、Claude 2 项，均未勾选个人数据，无待重放计划。三端预览的审计写入为零。

[隔离执行](../../crates/workbench/src/deep_clean/tests/acceptance.rs)使用同机复制的主程序和应用归档。复制前后及操作结束后比对原件 SHA-256。每端先实际清除一项缓存，补入合成缓存后再删除程序副本、备份、缓存与合成 Cookie，分别生成审计。两步复扫均为零项待处理。

| 副本 | 主程序字节 | 归档字节 | 两步均保持原字节的合成样本 |
| --- | ---: | ---: | ---: |
| Codex | 5,046,576 | 29,280,957 | 14 |
| Claude | 250,943,824 | 131,481,260 | 16 |
| Antigravity | 246,746,776 | 8,672,323 | 12 |

上述隔离验证覆盖真实文件系统上的副本清理。未启动复制的程序，未调用当前用户的系统卸载器。Windows 注册表、凭据、快捷方式、协议和系统卸载的写操作使用测试实现。未做线上对话收发或云端恢复测试。旧版便携目录缺少归属清单时依赖目录保护，不能逐个确认目录内用户自行放入的文件。

## 回归结果

- 安装引擎单元及套件 E 共 43 项通过。套件 E 工作台 29 项、套件 F 8 项、Tauri IPC 7 项、接口契约 2 项通过。两个显式选择的 Windows 专项均通过。未运行其他依赖外部安装包或服务的可选现场用例。
- 工作台单元测试合计 109 项通过，含深度清理 15 项。Windows 沙箱内有两项创建目录联接的准备步骤被拒绝，涉及下载暂存目录和 Antigravity 插件目录。将临时目录固定在工作区后，在沙箱外复跑相关测试均通过，以上数字不重复计数。
- TypeScript 检查、Vite 生产打包和前端 11 个文件共 275 项测试通过。[Edge 159 验收](../../scripts/test-deep-clean-edge.mjs)使用[独立页面](../../scripts/test-deep-clean-edge.jsx)，三端合计 76 项断言通过，合成预览 12 次，执行 0 次。涵盖阻断文案、隐私遮罩、切端、取消冲突对象、L4 重新确认和中断计划入口。
- 安装引擎和工作台通过 `cargo clippy --offline --locked -p installer -p workbench --lib --tests --no-deps -- -D warnings`。首次检查命中现有关闭进程测试中的复杂类型标注，改由编译器推断类型。构建时仍有 ts-rs 对部分既有 serde 属性的解析提醒，生成的类型通过契约核对。

## 复测入口

1. 运行 `node scripts/check-uninstall-history.mjs`，保持该进程到验收结束。脚本在内存中保留基线，回车后按原长度对比 SHA-256，单列新增文件和原字节不变的追加。数据库活动文件不做整库静态比对。
2. 运行 `cargo test --offline --locked -p workbench --lib deep_clean::`。用 `node scripts/test-deep-clean-edge.mjs` 检查隔离 Edge 中的生产组件。页面使用合成数据，禁用 Tauri 和网络访问。
3. Windows 真机专项使用下列 PowerShell 命令。在仓库根运行，按实际安装位置指定程序文件，每个程序的同级目录须有 `resources/app.asar`。命令限于两个明确标记的用例。

```powershell
$env:CCA_TEST_CODEX_EXE = Join-Path (Get-AppxPackage -Name OpenAI.Codex).InstallLocation 'app\ChatGPT.exe'
$env:CCA_TEST_CLAUDE_EXE = Join-Path (Get-AppxPackage -Name Claude).InstallLocation 'app\Claude.exe'
$env:CCA_TEST_ANTIGRAVITY_EXE = Join-Path $env:LOCALAPPDATA 'Programs\Antigravity\Antigravity.exe'
cargo test --locked --offline -p workbench --lib deep_clean::tests::acceptance::windows_ -- --ignored --nocapture --test-threads=1
```
