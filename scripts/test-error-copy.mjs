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
  const { resolveFailure, parseStatusBanner } = await loadTsModule("src/shared/errorCopy.ts");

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
