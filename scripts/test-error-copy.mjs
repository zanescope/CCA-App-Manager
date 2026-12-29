import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import ts from "typescript";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(__dirname, "..");

async function loadTsModule(relPath) {
  const fullPath = path.join(repoRoot, relPath);
  const src = readFileSync(fullPath, "utf8");
  const transpiled = ts.transpileModule(src, {
    compilerOptions: {
      module: ts.ModuleKind.ESNext,
      target: ts.ScriptTarget.ES2022,
    },
  }).outputText;
  const encoded = Buffer.from(transpiled, "utf8").toString("base64");
  return import(`data:text/javascript;base64,${encoded}`);
}

test("unrecognized Codex language switches explain the refusal without retrying", async () => {
  const { formatFailureBanner, parseStatusBanner, resolveFailure } = await loadTsModule("src/shared/errorCopy.ts");
  const raw = "ambiguous enable_i18n usage (1 unrecognized occurrences); refusing to patch";
  const cause = { code: "precondition_failed", message: raw };
  const notice = parseStatusBanner(formatFailureBanner("Codex 汉化失败", cause));
  assert.match(notice.primary, /无法确认.*语言开关/);
  assert.doesNotMatch(notice.primary, /enable_i18n/);
  assert.equal(notice.detail, raw);
  assert.equal(resolveFailure(cause).recoverable, false);
  assert.equal(resolveFailure(raw).code, "precondition_failed");
  assert.doesNotMatch(resolveFailure({ ...cause, message: "other failure" }).message, /语言开关/);
  assert.equal(resolveFailure({ ...cause, code: "permission" }).code, "permission");
});

test("shutdown feedback distinguishes a background hold, restart and unverified PID", async () => {
  const { parseStatusBanner, formatFailureBanner, inferClientFromProcessError } = await loadTsModule("src/shared/errorCopy.ts");
  for (const [raw, expected] of [
    ["窗口已关闭，后台进程仍在运行", /后台进程/],
    ["关闭期间出现了新的目标进程", /重新启动/],
    ["无法确认同名进程的安装位置", /同名进程/],
  ]) {
    const cause = {code:"process_running",message:raw+"（Claude.exe (PID 1240)）。"};
    const message = formatFailureBanner("关闭 Claude 失败", cause);
    const parsed = parseStatusBanner(message);
    assert.match(parsed.primary, expected);
    assert.match(parsed.primary, /^Claude /);
    assert.doesNotMatch(parsed.primary, /关闭 Claude 失败|目录权限/);
    assert.match(parsed.detail, /PID 1240/);
    assert.equal(inferClientFromProcessError(message), null);
    assert.equal(inferClientFromProcessError(formatFailureBanner("汉化 Claude 失败", cause)), "claude");
  }
});

test("closing a client is not a directory permission failure", async () => {
  const { parseStatusBanner, formatFailureBanner, resolveFailure } = await loadTsModule("src/shared/errorCopy.ts");
  const permission = message => ({code:"permission", message});
  const cause = permission("未能关闭目标进程（Claude.exe）：权限不足，请手动退出后重试。");
  const banner = parseStatusBanner(formatFailureBanner("关闭 Claude 失败", cause));
  assert.equal(banner.code, "permission");
  assert.match(banner.primary, /关闭进程/);
  assert.doesNotMatch(banner.primary, /读写|目录|管理员/);
  assert.match(banner.detail, /Claude.exe/);
  assert.match(resolveFailure(permission("检测到疑似目标进程正在运行（Codex.exe）")).message, /安装位置/);
  assert.match(resolveFailure(permission("写入备份被拒绝")).message, /读写目标目录/);
});

test("resolveFailure maps raw backend failures to localized primary copy and collapsible detail", async () => {
  const { resolveFailure, parseStatusBanner, formatFailureBanner } = await loadTsModule(
    "src/shared/errorCopy.ts",
  );

  const proc = resolveFailure("检测到 Codex.exe 正在运行，请先完全退出后再试", "Codex 汉化失败");
  assert.equal(proc.code, "process_running");
  assert.equal(proc.recoverable, true);
  assert.ok(proc.message.includes("目标客户端仍在运行"));
  assert.ok(proc.detail?.includes("Codex.exe"));

  const sig = resolveFailure("Windows Authenticode 签名未通过校验：HashMismatch");
  assert.equal(sig.code, "signature_failed");
  assert.equal(sig.recoverable, false);
  assert.ok(sig.message.includes("签名校验未通过"));
  assert.ok(sig.detail?.includes("HashMismatch"));

  // Real English tx-engine TargetLocked error must map to `operation_busy`!
  const locked = resolveFailure(
    "target directory is locked by another process (pid=4242, operation=localize)",
    "Codex 汉化失败",
  );
  assert.equal(locked.code, "operation_busy");
  assert.equal(locked.recoverable, true);
  assert.ok(locked.message.includes("另一个操作正在占用该安装目录"));
  const refreshing = resolveFailure(
    "target directory is locked by another process (PID 42, flavor=fixture, op=connection-library, tx=refresh)",
    "Codex 汉化失败",
  );
  assert.equal(refreshing.code, "operation_busy");
  assert.match(refreshing.message, /连接配置/);
  assert.match(refreshing.detail, /op=connection-library/);
  assert.ok(locked.detail?.includes("pid=4242"));

  // Structured Tauri IPC `{ code, message }` error must preserve exact code and NEVER produce `[object Object]`.
  const bannerStr = formatFailureBanner("Codex 汉化失败", {
    code: "operation_busy",
    message: "target directory is locked by another process (pid=999)",
  });
  assert.equal(bannerStr.includes("[object Object]"), false);
  const parsedStructured = parseStatusBanner(bannerStr);
  assert.equal(parsedStructured.isError, true);
  assert.equal(parsedStructured.code, "operation_busy");
  assert.ok(parsedStructured.primary.includes("另一个操作正在占用该安装目录"));
  assert.ok(parsedStructured.detail?.includes("pid=999"));

  const idConflict = parseStatusBanner(
    "安装包导入失败：安装标识 shared-id 已绑定到其他安装目录（C:\\apps\\a），拒绝在 C:\\apps\\b 复用同一标识。",
  );
  assert.equal(idConflict.isError, true);
  assert.equal(idConflict.code, "install_id_conflict");
  assert.ok(idConflict.primary.includes("安装标识已绑定到其他安装目录"));
  assert.ok(!idConflict.primary.includes("C:\\apps\\a"));
  assert.ok(idConflict.detail?.includes("C:\\apps\\a"));

  const okBanner = parseStatusBanner("Codex 汉化完成：菜单文案替换 3 处。");
  assert.equal(okBanner.isError, false);
  assert.equal(okBanner.detail, null);
  assert.equal(okBanner.code, null);
});

test("only structured cancellations produce a neutral notice without technical details", async () => {
  const { formatFailureBanner, parseStatusBanner } = await loadTsModule("src/shared/errorCopy.ts");
  const cancelled = { code: "operation_cancelled", message: "cancelled while waiting for the target" };
  for (const [prefix, primary] of [
    ["Claude 汉化失败", "Claude 汉化已取消。"],
    ["安装 Claude Desktop 配置插件失败", "安装 Claude Desktop 配置插件已取消。"],
    ["关闭 Codex 失败", "关闭 Codex 已取消。"],
    ["环境已就绪，请重试一键汉化", "操作已取消。"],
  ]) {
    assert.deepEqual(parseStatusBanner(formatFailureBanner(prefix, cancelled)), {
      isError: false, primary, detail: null, code: "operation_cancelled",
    });
  }
  for (const error of ["操作已取消。", { code: "permission", message: "failed while cancelling" }]) {
    assert.equal(parseStatusBanner(formatFailureBanner("Claude 汉化失败", error)).isError, true);
  }
});

test("credential storage errors keep private diagnostics out of banners and their details", async () => {
  const { resolveFailure, parseStatusBanner, formatFailureBanner } = await loadTsModule("src/shared/errorCopy.ts");
  for (const [code, expected] of [
    ["credential_store_full", /系统凭据库空间不足/],
    ["credential_store_unavailable", /系统凭据库不可用/],
  ]) {
    const failure = { code, message: "网络超时 private-diagnostics" };
    for (const cause of [failure, JSON.stringify(failure)]) {
      assert.equal(resolveFailure(cause).detail, null);
      const banner = formatFailureBanner("应用配置失败", cause);
      assert.doesNotMatch(banner, /private-diagnostics/);
      const parsed = parseStatusBanner(banner);
      assert.equal(parsed.code, code);
      assert.match(parsed.primary, expected);
      assert.equal(parsed.detail, null);
    }
  }
});

test("explicit IPC codes control direct and serialized banners despite misleading diagnostic words", async () => {
  const { resolveFailure, parseStatusBanner, formatFailureBanner } = await loadTsModule("src/shared/errorCopy.ts");
  const message = "签名 / 网络 / SHA-256 / 正在运行";
  for (const [source, expected] of [["unknown", "unknown"], ["precondition_failed", "precondition_failed"], ["future_error", "unknown"]]) {
    for (const cause of [{ code: source, message }, Object.assign(new Error(message), { code: source })]) {
      assert.equal(resolveFailure(cause).code, expected);
      const banner = parseStatusBanner(formatFailureBanner("安装失败", cause));
      assert.equal(banner.code, expected);
      assert.equal(banner.detail, message);
    }
  }
  assert.equal(resolveFailure("签名未通过").code, "signature_failed");
});

test("extractRunningProcessNames parses Chinese process guard guidance", async () => {
  const { extractRunningProcessNames } = await loadTsModule("src/shared/errorCopy.ts");
  assert.deepEqual(
    extractRunningProcessNames({
      code: "process_running",
      message: "检测到目标进程正在运行（Antigravity.exe），为防止文件锁冲突与补丁损坏，请先完全退出应用后再执行操作。",
    }),
    ["Antigravity.exe"],
  );
  assert.deepEqual(
    extractRunningProcessNames({
      code: "process_running",
      message: "检测到目标进程正在运行（Claude.exe、cowork-svc.exe），请先完全退出。",
    }),
    ["Claude.exe", "cowork-svc.exe"],
  );
  assert.deepEqual(extractRunningProcessNames({ code: "process_running", message: "client busy" }), []);
});

test("isBackgroundOnlyProcessError and inferClientFromProcessError detect background-only and client identity", async () => {
  const { isBackgroundOnlyProcessError, inferClientFromProcessError } = await loadTsModule(
    "src/shared/errorCopy.ts",
  );
  const bgErr = {
    code: "process_running",
    message:
      "检测到目标进程正在运行（Antigravity.exe），当前均为后台无窗口进程（可能驻留在系统托盘或后台服务），为防止文件锁冲突与补丁损坏，请先完全退出应用后再执行操作。",
  };
  assert.equal(isBackgroundOnlyProcessError(bgErr), true);
  assert.equal(inferClientFromProcessError(bgErr), "antigravity");

  assert.equal(
    isBackgroundOnlyProcessError({
      code: "process_running",
      message: "检测到目标进程正在运行（Claude.exe、cowork-svc.exe），请先完全退出。",
    }),
    false,
  );
  assert.equal(
    inferClientFromProcessError({
      code: "process_running",
      message: "检测到目标进程正在运行（cowork-svc.exe），请先完全退出。",
    }),
    "claude",
  );
  assert.equal(
    inferClientFromProcessError({
      code: "process_running",
      message: "检测到目标进程正在运行（ChatGPT.exe），请先完全退出。",
    }),
    "codex",
  );
  assert.equal(inferClientFromProcessError({ code: "process_running", message: "unknown busy" }), null);
});

test("isUnverifiedVersionChangeError and isSignatureFailedError detect baseline version-change refusals", async () => {
  const { isUnverifiedVersionChangeError, isSignatureFailedError } = await loadTsModule(
    "src/shared/errorCopy.ts",
  );
  const unsignedUpgrade = {
    code: "precondition_failed",
    message:
      "baseline state 'UnverifiedVersionChange' refuses operation: 检测到新版本且内部结构自洽，但未通过官方来源验签；已保留旧基线并默认阻断自动升级，仅在显式接纳后可建档为本机基线。",
  };
  assert.equal(isUnverifiedVersionChangeError(unsignedUpgrade), true);
  assert.equal(isSignatureFailedError(unsignedUpgrade), false);

  const sigMismatchUpgrade = {
    code: "signature_failed",
    message:
      "baseline state 'UnverifiedVersionChange' refuses operation: 检测到新版本且内部结构自洽，但未通过官方来源验签；已保留旧基线并默认阻断自动升级，仅在显式接纳后可建档为本机基线。",
  };
  assert.equal(isUnverifiedVersionChangeError(sigMismatchUpgrade), true);
  assert.equal(isSignatureFailedError(sigMismatchUpgrade), true);

  assert.equal(
    isUnverifiedVersionChangeError({
      code: "precondition_failed",
      message: "baseline state 'UnknownModified' refuses operation: 文件与已有原版基线不匹配",
    }),
    false,
  );
});
test("all clients separate shutdown, residual processes and ordinary file permissions", async () => {
  const { formatFailureBanner, parseStatusBanner, resolveFailure, inferClientFromProcessError } =
    await loadTsModule("src/shared/errorCopy.ts");
  for (const name of ["Claude", "Codex", "Antigravity", "Codex Desktop / CLI"]) {
    const prefix = "关闭 " + name + " 失败";
    for (const [code, message, expected] of [
      ["process_running", "窗口已关闭，后台进程仍在运行", /后台进程/],
      ["process_running", "关闭期间出现了新的目标进程", /重新启动/],
      ["process_running", "无法确认同名进程的安装位置", /同名进程/],
      ["process_running", "目标窗口尚未退出", /待确认/],
      ["permission", "未能关闭目标进程：系统拒绝了关闭请求，复查时进程仍在运行。", /关闭进程/],
      ["permission", "Access is denied", /访问限制/],
    ]) {
      const raw = message + " (PID 1400) private-data";
      for (const cause of [raw, { code, message: raw }]) {
        const banner = formatFailureBanner(prefix, cause);
        const parsed = parseStatusBanner(banner);
        assert.equal(parsed.code, code);
        assert.match(parsed.primary, expected);
        assert.doesNotMatch(parsed.primary, /凭据库|目录|private-data/);
        assert.equal(inferClientFromProcessError(banner), null);
        assert.equal(parsed.primary, resolveFailure(cause, prefix).message);
      }
    }
    assert.match(resolveFailure({code:"permission",message:"写入被拒绝"}, "汉化 " + name + " 失败").message, /读写目标目录/);
  }
});

test("MSIX deployment permission failures surface UAC, built-in Administrator, and portable fallback guidance", async () => {
  const { formatFailureBanner, parseStatusBanner } = await loadTsModule("src/shared/errorCopy.ts");

  const uac = parseStatusBanner(
    formatFailureBanner("离线安装 Codex 失败", {
      code: "permission",
      message: "已取消管理员权限授权（UAC）。Codex 官方 MSIX 包含系统级沙盒服务，部署需要管理员权限。",
    }),
  );
  assert.equal(uac.code, "permission");
  assert.match(uac.primary, /已取消管理员权限授权/);
  assert.match(uac.primary, /便携安装/);

  const builtinAdmin = parseStatusBanner(
    formatFailureBanner("离线安装 Codex 失败", {
      code: "permission",
      message: "Windows 拒绝在内置 Administrator 账户下部署 MSIX 系统包：0x80073CF9。",
    }),
  );
  assert.equal(builtinAdmin.code, "permission");
  assert.match(builtinAdmin.primary, /内置 Administrator/);
  assert.match(builtinAdmin.primary, /便携安装/);

  const appxPerm = parseStatusBanner(
    formatFailureBanner("离线安装 Codex 失败", {
      code: "permission",
      message: "Add-AppxPackage 安装失败（权限不足）：0x80070005。",
    }),
  );
  assert.equal(appxPerm.code, "permission");
  assert.match(appxPerm.primary, /安装 MSIX 系统包需要管理员权限/);
  assert.match(appxPerm.primary, /便携安装/);
});


test("an unfinished official signature check stays retryable without exposing process output", async () => {
  const { formatFailureBanner, parseStatusBanner, resolveFailure } = await loadTsModule("src/shared/errorCopy.ts");
  const raw = "官方签名检查暂未完成（系统验证器超时），请稍后重试。";
  for (const cause of [raw, { code: "precondition_failed", message: raw }]) {
    const result = resolveFailure(cause);
    assert.equal(result.code, "precondition_failed");
    assert.equal(result.recoverable, true);
    assert.match(result.message, /签名检查暂未完成.*重试/);
    const notice = parseStatusBanner(formatFailureBanner("验证失败", cause));
    assert.match(notice.primary, /签名检查暂未完成.*重试/);
  }
  assert.equal(resolveFailure({code: "signature_failed", message: raw}).recoverable, false);
});

test("portable setup and language removal show a retryable signature interruption", async () => {
  const { parseStatusBanner, formatFailureBanner, resolveFailure, isUnverifiedVersionChangeError } =
    await loadTsModule("src/shared/errorCopy.ts");
  const raw = "关闭汉化前核对原版: 官方签名检查暂未完成（系统验证器超时），请稍后重试。";
  for (const cause of [raw, { code: "precondition_failed", message: raw }]) {
    const notice = parseStatusBanner(formatFailureBanner("环境已就绪，请重试一键汉化", cause));
    assert.equal(notice.isError, true);
    assert.match(notice.primary, /签名检查暂未完成.*重试/);
    assert.doesNotMatch(notice.primary, /precondition_failed|系统验证器超时/);
    assert.equal(resolveFailure(cause).recoverable, true);
    assert.equal(isUnverifiedVersionChangeError(cause),false);
  }
});
