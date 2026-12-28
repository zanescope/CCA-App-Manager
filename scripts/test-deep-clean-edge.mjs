// Windows UI acceptance with an isolated Edge profile and no Tauri or network access.
import { build } from "esbuild";
import { mkdirSync, mkdtempSync, realpathSync, writeFileSync } from "node:fs";
import { resolve, join, dirname } from "node:path";
import { pathToFileURL } from "node:url";
import { execFileSync } from "node:child_process";
import assert from "node:assert/strict";

const target = resolve("target");
mkdirSync(target, { recursive: true });
assert.equal(realpathSync.native(target), target);
const isolated = mkdtempSync(join(target, "clean-edge-"));
assert.equal(dirname(realpathSync.native(isolated)), target);
const result = await build({
  entryPoints: ["scripts/test-deep-clean-edge.jsx"], bundle: true, minify: true,
  platform: "browser", format: "iife", jsx: "automatic", target: "es2022",
  define: { "process.env.NODE_ENV": '"production"' },
  loader: {".woff2": "dataurl", ".svg": "dataurl", ".png": "dataurl"},
  outdir: isolated, write: false, metafile: true,
  plugins: [{ name: "mock-ipc", setup(builder) {
    builder.onResolve({filter: /shared\/ipc$/}, () => ({path: "no-ipc", namespace: "stub"}));
    builder.onLoad({filter: /.*/, namespace: "stub"}, () => ({
      contents: `export function closeAppProcesses() {window.__ipcCalled=true; throw new Error("No process access");}
        export function invokeCommand() {window.__ipcCalled=true; throw new Error("No IPC access");}
        export function isTauriRuntime() {return false;}`,
    }));
  }}],
});
assert(!Object.keys(result.metafile.inputs).some((p) => /@tauri-apps|shared\/ipc\/index/.test(p)));
const script = result.outputFiles.find((file) => file.path.endsWith(".js")).text;
const style = result.outputFiles.find((file) => file.path.endsWith(".css")).text;
const file = join(isolated, "test.html");
writeFileSync(file, '<!doctype html><html><head><meta charset="utf-8">' +
  '<meta http-equiv="Content-Security-Policy" content="default-src \'none\'; img-src data:; font-src data:; style-src \'unsafe-inline\'; script-src \'unsafe-inline\'; connect-src \'none\'">' +
  '<style>' + style + '</style></head><body><div id="root"></div><script>' +
  script.replace(/<\/script/gi, "<\\/script") + '</script></body></html>');
const binary = process.env.EDGE_PATH || "C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe";
const output = execFileSync(binary, [
  "--headless=new", "--disable-background-networking", "--disable-gpu", "--disable-extensions",
  "--no-first-run", "--no-default-browser-check", "--disable-sync", "--disable-component-update",
  "--host-resolver-rules=MAP * ~NOTFOUND", "--user-data-dir=" + join(isolated, "profile"),
  "--virtual-time-budget=10000", "--window-size=1280,1200", "--dump-dom", pathToFileURL(file).href,
], {windowsHide: true, encoding: "utf8", timeout: 90000, maxBuffer: 8*1024*1024,
    env: {...process.env, TMP: isolated, TEMP: isolated}, stdio: ["ignore","pipe","pipe"]});
const match = output.match(/<pre id="edge-clean-report">([^<]+)<\/pre>/);
assert(match, "No report from isolated Edge");
const report = JSON.parse(match[1]);
writeFileSync(join(isolated,"result.json"), JSON.stringify(report, null, 2));
console.log(JSON.stringify({folder:isolated,report}));
assert.equal(report.result,"PASS");
