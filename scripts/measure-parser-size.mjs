// Measure the linked oxc parser in the desktop executable, with identical Release options
// and frontend assets. Both copies live under target; never run or distribute the control.
import { spawnSync } from "node:child_process";
import { closeSync, cpSync, existsSync, mkdirSync, mkdtempSync, openSync, readdirSync, readFileSync, statSync, unlinkSync, writeFileSync } from "node:fs";
import { createHash } from "node:crypto";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../", import.meta.url));
mkdirSync(path.join(root, "target"), { recursive: true });
const scratch = mkdtempSync(path.join(root, "target", "parser-size-"));
const source = path.join(scratch, "source");
mkdirSync(source);
function run(program, args, options = {}) {
  const result = spawnSync(program, args, { cwd: source, stdio: "inherit", ...options });
  if (result.error) throw result.error;
  if (result.status !== 0) throw new Error(`${program} exited ${result.status}`);
  return result.stdout?.trim();
}

const git = args => run("git", args, {cwd: root, stdio: "pipe", encoding: "utf8"});
const sha256 = data => createHash("sha256").update(data).digest("hex");
const revision = git(["rev-parse", "HEAD"]);
const files = git(["ls-files", "-z", "--cached", "--others", "--exclude-standard"]).split("\0").filter(Boolean).sort();
const inputs = files.map(file => {
  const from = path.join(root, file), to = path.join(source, file);
  if (!existsSync(from)) return [file, null];
  const bytes = readFileSync(from);
  mkdirSync(path.dirname(to), {recursive: true});
  writeFileSync(to, bytes);
  return [file, sha256(bytes)];
});
const sourceSHA256 = sha256(JSON.stringify(inputs.filter(([file]) => !file.endsWith(".md"))));
if (!existsSync(path.join(root, "dist", "index.html"))) throw new Error("Run npm run build first");
cpSync(path.join(root, "dist"), path.join(source, "dist"), { recursive: true });

const frontendFiles = readdirSync(path.join(source, "dist"), {recursive: true})
  .map(String).sort().filter(file => statSync(path.join(source, "dist", file)).isFile());
const frontendSHA256 = sha256(JSON.stringify(frontendFiles.map(file =>
  [file.split(path.sep).join("/"), sha256(readFileSync(path.join(source, "dist", file))) ])));
// The reusable cache is separate from the normal desktop Release output.
const target = path.join(root, "target", "parser-size-build");
mkdirSync(target, {recursive: true});
const lockPath = path.join(target, "measurement.lock");
const lock = openSync(lockPath, "wx");
process.once("exit", () => { closeSync(lock); unlinkSync(lockPath); });
const binary = path.join(target, "release", process.platform === "win32" ? "cca-app-manager.exe" : "cca-app-manager");
function build() {
  run("cargo", ["build", "--release", "--locked", "--offline", "--target-dir", target,
    "-p", "cca-app-manager", "--bin", "cca-app-manager", "--features", "tauri/custom-protocol"]);
  return { bytes: statSync(binary).size, sha256: createHash("sha256").update(readFileSync(binary)).digest("hex") };
}

const linked = build();
// black_box(None) keeps downstream AST consumers reachable to the optimizer.
// Only the parse boundary and its lexer/parser dependencies lose their references.
for (const [file, count] of [
  ["crates/foundation/i18n-pack/src/js_patch.rs", 2],
  ["crates/adapters/antigravity/src/preload_resolver.rs", 1],
]) {
  const filePath = path.join(source, file);
  let replaced = 0;
  const original = readFileSync(filePath, "utf8");
  const control = original.replace(/(\nfn parse_js(?:_for_path)?<'a>\([\s\S]*?-> Option<Program<'a>> \{)\r?\n[\s\S]*?\r?\n\}/g, (_, signature) => {
    replaced++;
    return `${signature}\n    std::hint::black_box(None)\n}`;
  });
  if (replaced !== count || control.includes("Parser::new(")) throw new Error(`Review parser boundaries in ${file}`);
  writeFileSync(filePath, control);
}
const control = build();
const result = { revision, sourceSHA256, frontendSHA256, platform: process.platform, arch: process.arch,
  rustc: run("rustc", ["-Vv"], {stdio:"pipe", encoding:"utf8"}),
  linked, control, addedBytes: linked.bytes - control.bytes };
writeFileSync(path.join(scratch, "result.json"), JSON.stringify(result, null, 2) + "\n");
console.log(JSON.stringify(result));

