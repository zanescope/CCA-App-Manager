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
