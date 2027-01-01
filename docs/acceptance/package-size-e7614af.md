# CCA-App-Manager 0.1.0 安装包体积复核

> **历史测量。** 2027-01-01 的[Linux 启动复验](linux-packaging-636d2c8.md)发现本页两份 AppImage 缺少子进程，默认 DEB 和 RPM 的内部包类型错误。勿再使用这四份旧包。新的 [14 份文件摘要](linux-packaging-636d2c8.json)对应保留的 Windows 安装包和重建的 Linux 安装包。

2026-12-31。以 `e7614af` 为基线，`0203fa7` 调整 Windows 和 Linux 打包，`481a161` 增加 Windows 打包前检查。使用默认和实际外部格式 1 配置。未调整版本、依赖锁、发布工作流、签名策略或原有预算。

**按原定 15 MiB 单包目标，14 份中有 10 份达标。** [上轮超预算的 5 份](dual-replay-review-43784c4.md)合计减少 29.910 MiB。ARM64 默认 MSI 已达标。两份定制 MSI 及两份 AppImage 仍超标。旧 ARM64 主程序还存在入口页损坏，原包停止用于验收，改用本轮重建件。

## 逐包对照

1 MiB 等于 1,048,576 字节。以文件长度计算差值后再舍入。小于 0.001 MiB 的差额按字节列出。[原始字节、内部成员计量及 SHA-256](package-sizes-e7614af.json)不含外部配置正文或安装包。定制安装包仅留在本地。

| 宿主与配置 | 格式 | 原 MiB | 新 MiB | 增减 MiB | 变化 | 15 MiB 目标 |
|---|---|---:|---:|---:|---:|---:|
| Windows x64 默认 | NSIS | 9.079 | 9.083 | +0.005 | +0.050% | 达标 |
| Windows x64 默认 | MSI | 13.066 | 10.027 | -3.039 | -23.259% | 达标 |
| Windows x64 实际定制 | NSIS | 14.481 | 14.485 | +0.004 | +0.030% | 达标 |
| Windows x64 实际定制 | MSI | 20.625 | 16.121 | -4.504 | -21.837% | 超 1.121 |
| Windows ARM64 默认 | NSIS | 8.192 | 8.187 | -0.005 | -0.067% | 达标 |
| Windows ARM64 默认 | MSI | 15.984 | 9.543 | -6.441 | -40.298% | 达标 |
| Windows ARM64 实际定制 | NSIS | 13.674 | 13.677 | +0.003 | +0.023% | 达标 |
| Windows ARM64 实际定制 | MSI | 23.527 | 15.680 | -7.848 | -33.355% | 超 0.680 |
| Linux x64 默认 | DEB | 13.502 | 13.502 | -14 B | 小于 0.001% | 达标 |
| Linux x64 默认 | RPM | 13.508 | 13.508 | +0 B | 不变 | 达标 |
| Linux x64 默认 | AppImage | 87.600 | 82.045 | -5.555 | -6.341% | 超 67.045 |
| Linux x64 实际定制 | DEB | 13.672 | 13.672 | +6 B | 小于 0.001% | 达标 |
| Linux x64 实际定制 | RPM | 13.678 | 13.678 | +2 B | 小于 0.001% | 达标 |
| Linux x64 实际定制 | AppImage | 87.756 | 82.194 | -5.562 | -6.339% | 超 67.194 |

Windows 对照组使用基线封装流程和对应架构的正常主程序，在隔离目录复现旧 ARM64 输出目录中的额外 DLL。同一行的两次打包使用字节相同的主程序。与上轮相比，四份 MSI 长度均能复现。NSIS 未改压缩参数。展开四组 NSIS 的 LZMA 数据流，逐项核对后只有头部不同，其余成员完全一致，主程序也与填入 NSS 类型标识的构建输出一致。Linux 使用上轮保留的原始包与此次重建包对比，另核对重压缩前后的实际内容。DEB 和 RPM 只作对照。打包时间、容器元数据等会影响成品哈希，不能单凭两个安装包的哈希不同判断程序改变。

## Windows 构成和修复

[上游 Tauri 封装代码](https://github.com/tauri-apps/tauri/blob/tauri-cli-v2.12.6/crates/tauri-bundler/src/bundle/windows/msi/mod.rs#L990-L1008)会把主程序旁的 DLL 作为额外文件。旧流程把原生组件与同目标管理器放在同一 `release` 目录。旧 ARM64 的两个 MSI 都有一份额外的 `codex_sidebar_native.dll`，原始大小 8,392,704 字节。定制程序已内嵌它，默认程序甚至不使用它。上轮 x64 主程序使用无目标前缀的输出目录，没有带入该 DLL。显式指定 x64 目标也可能产生同样的冲突。

| 宿主与配置 | 主程序字节 | 原 CAB 字节 | 新 CAB 字节 | MSI 文件表条目 |
|---|---:|---:|---:|---:|
| x64 默认 | 36,583,424 | 13,392,599 | 10,210,523 | 1 → 1 |
| x64 实际定制 | 55,002,112 | 21,309,479 | 16,592,081 | 1 → 1 |
| ARM64 默认 | 33,805,312 | 16,447,800 | 9,700,491 | 2 → 1 |
| ARM64 实际定制 | 52,145,152 | 24,348,270 | 16,130,719 | 2 → 1 |

- **分离成因**　在原压缩方式下，仅取消外带 DLL 的独立制柜试验得到 ARM64 默认 12,743,926 字节、定制 20,644,654 字节。额外 DLL 解释了约 3.53 MiB，剩余收益主要来自 CAB 压缩。制柜试验和 WiX 的最终媒体数据分别统计。
- **保留必要载荷**　默认及定制都含两种架构的 `LaunchCodex.exe`，合计 512,512 字节。定制还含 x64 和 ARM64 两份原生模块，分别为 9,141,760 和 8,392,704 字节。两份定制主程序都逐段核对了四份载荷，各出现一次。未减语言、删离线资源或改为联网补装。
- **隔离构建目录**　[准备脚本](../../scripts/prepare-codex-sidebar.mjs)使用继承 `release` 的 `cca-native` 配置。[嵌入逻辑](../../src-tauri/build_support/native_payload.rs)对每种载荷要求同一配置下的双架构配对。新目录两侧都没有该文件才查手工构建的 `release`。验证了新旧完整对、缺一端、架构互换、标记错配和无目标前缀。身份或架构失败不会改用另一份文件。封装入口遇到遗留的同名 DLL 会停止 MSI 打包并保留现场，其他 DLL 仍按原规则处理。
- **改进压缩**　[WiX 模板](../../src-tauri/windows/main.wxs)基于 [Tauri CLI 2.12.6 的模板](https://raw.githubusercontent.com/tauri-apps/tauri/tauri-cli-v2.12.6/crates/tauri-bundler/src/bundle/windows/msi/main.wxs)，仅设置 `CompressionLevel="high"`。读取最终 CAB 证实 MSZIP 改为 LZX-21。保留原许可及声明。[模板回归](../../scripts/test-native-builds.mjs)撤去该属性后校验上游摘要与锁定的 CLI 版本。升级 CLI 时应重新对照上游安装行为。
- **检查实际 MSI**　只读核对 MSI 数据表并展开内嵌 CAB。四组的主程序均与对照组逐字节相同，匹配构建输出时仅需考虑 Tauri 填入的 MSI 类型标识。核对版本、架构、升级标识、注册表、快捷方式和 WebView2 动作。产品标识随构建生成。ARM64 仅取消额外 DLL 及其组件、功能引用、相关的建目录记录和自动目录动作，文件序号相应调整。未改安装范围和升级规则。

### 旧 ARM64 入口页异常

两份旧 ARM64 主程序对应的 `index.html` 和 `portal-runtime.html` 压缩缓存分别为 225 和 253 字节，内容全零。原 EXE 和从旧 MSI 提取的 EXE 都能复现。已定位到 Tauri 代码生成会复用已存在的缓存文件，未确定最初写成全零的原因。仅检查 PE 架构、版本和模块标记会漏过这种损坏。

隔离重建后，[封装前检查](../../scripts/windows-assets.mjs)从 Windows 主程序核对两个页面和本次构建的 JS、CSS。HTML 允许 Tauri 序列化差异。若链接布局不同，依赖文件指向的压缩流也必须实际存在于 EXE 内并可解压匹配。旧 ARM64 两份均被拦截，旧 x64 两份正常，新四份各通过 9 个文件。该验证覆盖项目打包入口，直接绕过入口运行上游 CLI 无法得到同样的保证。完整启动、安装和卸载仍须在实机验证。

## Linux 构成和修复

AppImage 随包携带桌面依赖。以定制包的 SquashFS 压缩数据块实测为例，WebKitGTK、JavaScriptCore、ICU 数据合计从 50.218 MiB 减为 46.539 MiB，单是 WebKitGTK 就超过 15 MiB。主程序从 12.070 MiB 减为 11.211 MiB。默认和定制的最终差距仅约 0.15 MiB。两个配置超支的共同原因在随包依赖和压缩块布局。DEB 和 RPM 则可使用系统提供的依赖。

[打包入口](../../scripts/run-tauri.mjs)仅对本次生成、可唯一辨认的未签名 x64 AppImage 执行[压缩与复验](../../scripts/compact-appimage.py)。对已验证的缓存插件校验 SHA-256，复用其 appimagetool 和原包 runtime，把 Zstd 的块从 128 KiB 提高到 512 KiB，压缩级别设为 19。没有移除运行库、换用新启动器或二次封装自解压程序。

- 已签名、有更新信息、伴随签名文件、来源不符、工具缺失、空间不足或结果没有变小的包保留原件。验证不一致会终止打包。只在内容相等、源文件状态未变化且输出更小时原子替换。签名和更新构建不能直接套用本次节省量。
- 两种配置各核对 398 项路径、权限、内容、扩展属性、符号链接及硬链接关系。944,632 字节 runtime 除由 appimagetool 重算的包内容摘要外一致。六份 Linux 包均核对权限、桌面入口、图标和协议。两份 AppImage 另做只读 FUSE 挂载、隔离 Secret Service 解锁和读写删除、D-Bus 单链接交付和重复拒绝。
- **读取成本**　在 WSL 对定制包轮换测试，挂载后分别读取 6 个文件起点和四分位点的小块。排除首轮，后三轮中位耗时从 95 ms 增至 228 ms。1 MiB 块的试验包约 80.1 MiB，同法为 459 ms。因此保留 512 KiB 折中。高压缩增加构建开销，较大的块也会放大随机读取量。此处没有测量桌面冷启动时间，仍需 Linux 真机对照。

## 预算建议

15 MiB 可继续作为 NSIS、默认 MSI、DEB、RPM 的目标。两份定制 MSI 的 CAB 本身均已超过 15 MiB，进一步减少 0.68 至 1.12 MiB 需要另行评估压缩或程序布局。AppImage 的目标应单独衡量自包含依赖。建议暂按双架构定制 MSI 18 MiB、Linux x64 AppImage 92 MiB 评估，另在同架构、同配置、同签名状态下较基线增长超过 5% 时复核。92 MiB 的建议参考了保留原包的路径，真实签名结果需再测。上述建议未生效，四份仍按旧目标列为超标。

## 门禁结果

每组按下列顺序执行九道门禁，构建后额外执行 `npx tsc --noEmit --strict --noUnusedLocals --noUnusedParameters`。Windows 使用 Edge，WSL 使用 Chrome 执行 DOM 测试。定制轨在运行前核对实际配置与关联资源。未使用示例配置替代。

```sh
npm run build
npm run test:privacy
npm run test:dom-edge
node --test scripts/test-antigravity-standalone-labels.mjs scripts/test-deep-clean-edge.mjs scripts/test-claude-runtime-mirror.mjs scripts/test-sidebar-status-pointer.mjs
cargo fmt --all -- --check
cargo check --workspace --all-targets --locked
cargo clippy --workspace --all-targets --locked --keep-going -- -D warnings
cargo test --workspace --locked --no-fail-fast
cargo test -p cca-app-manager --locked --test build_flavor --test connections_ipc --test ipc_contract
```

| 环境 | 九道门禁 | Node 通过 / 跳过 | Rust 通过 / 忽略 | IPC 通过 / 忽略 |
|---|---:|---:|---:|---:|
| Windows 默认 | 9/9 | 539 / 4 | 1,541 / 47 | 85 / 1 |
| Windows 实际定制 | 9/9 | 539 / 4 | 1,546 / 48 | 90 / 1 |
| WSL 默认 | 9/9 | 541 / 3 | 1,437 / 32 | 83 / 0 |
| WSL 实际定制 | 9/9 | 541 / 3 | 1,442 / 32 | 88 / 0 |

表内数字为通过数和已有跳过或忽略数。四组均通过构建、额外 TypeScript 检查、格式、全目标检查与 Clippy。前端各通过 942 项，真实浏览器各通过 12 组，四脚本命令每组通过 4 项。IPC 专项是工作区测试的子集，未累计。Linux 的 Node 结果已包含 [5 项 Python 测试](../../scripts/test-compact-appimage.py)的统一入口。详见[打包边界测试](../../scripts/test-bundle-layout.mjs)。未新增忽略项。

- Windows 在 `0203fa7` 的两种配置均先跑通一次。发现入口页损坏后增加校验，表内只计 `481a161` 复跑结果。Windows ARM64、Linux ARM64、macOS Intel 和 Apple Silicon 双配置共 8 次交叉检查通过。
- 单独用锁定测试夹具复验 Windows WebView2。[深度核验窗口](../../src-tauri/tests/deep_verification_webview.rs)和[隔离门户窗口](../../src-tauri/tests/local_portal_webview.rs)均通过，含四次独立门户子进程。此项单列，不计入实际外部配置结果。
- WSL 首次从 Windows 挂载盘读取 Codex 实包资源遇到 `ENOMEM`。用 `cmp` 及 SHA-256 对照后，在 WSL 原生文件系统使用同一份 `webview.asar`，摘要为 `e40eeadcdb710dd4539e6dba7d788191008dccb8251019291da2c30e8db407da`，从头复跑。另一次从 Git 归档导出源码时 `umask 077` 使图标变成 `0600`，原始 AppImage 工具拒绝打包。隔离源码恢复 Git 检出模式并确认内容后，仍由 `077` 外层启动项目脚本，用 `022` 打包和验证。未放宽权限检查。

## 交接与未结事项

- 复验按[构建命令](../TESTING.md#安装包体积与完整性)操作。Windows 默认与实际定制分别生成 x64、ARM64 的 NSIS 和 MSI。WSL 分步编译、封装，打包时使用对应平台的运行库，核对 DEB、RPM、AppImage。隔离输出中保留 14 份文件与相对路径 SHA-256 清单。没有发布安装包、签发兼容数据或变更外部配置。
- 本轮检查构建和封装边界。没有更改客户端适配、门户逻辑、凭据、网关、事务与还原、数据格式或兼容源，也没有删除旧业务分支。上次的[三端双轨实包回放](dual-replay-review-43784c4.md#双轨实包结果)单独保留，本次没有重跑 90 组。
- 仍需 Windows 两种架构的安装、运行、升级回滚和卸载，ARM64 原生及仿真宿主，Linux 桌面首次启动、读盘延迟与系统集成，以及 [macOS 双架构 DMG 和启动验收](macos-handoff-2026-12-18.md#当前验收入口)。更新渠道、签名、公证及其他[实机边界](dual-replay-review-43784c4.md#剩余验收清单)单独验收。原包预算还剩四项。
