// SPDX-License-Identifier: AGPL-3.0-only
// A completed link can still contain a truncated tauri-codegen cache entry.
// Inspect the built file itself, without running the target architecture.
import {readFileSync, readdirSync, existsSync} from "node:fs";
import {resolve, join} from "node:path";
import {brotliDecompressSync} from "node:zlib";
import {fileURLToPath} from "node:url";

function html(bytes) {
  // Tauri serializes HTML before embedding it. Only normalize the syntactic
  // changes it makes to the generated Vite documents.
  return bytes.toString("utf8").trim().replace(/^<!doctype html>\s*/i, "<!DOCTYPE html>")
    .replace(/ crossorigin=""/g, " crossorigin")
    .replace(/(<(?:meta|link)\b[^>]*?)\s*\/>/g, "$1>")
    .replace(/>\s+</g, "><");
}

function matches(stream, source, isHtml) {
  try {
    const bytes = brotliDecompressSync(stream, {maxOutputLength: source.length + 4096});
    return isHtml ? html(bytes) === html(source) : bytes.equals(source);
  } catch {
    return false;
  }
}

function* linkedAssets(dir, exe) {
  // Do not rely on a particular linker's placement of keys relative to data.
  // Only accept a cached stream when it also occurs verbatim in the EXE.
  const deps = join(dir, "cca-app-manager.d");
  if (!existsSync(deps)) return;
  for (const path of readFileSync(deps, "utf8").split(/(?<!\\)\s+/)) {
    if (!/[\\/]tauri-codegen-assets[\\/][0-9a-f]{64}\.(html|css|m?js)$/.test(path)) continue;
    const file = path.replaceAll("\\ ", " ");
    if (!existsSync(file)) continue;
    const bytes = readFileSync(file);
    if (bytes.length && exe.includes(bytes)) yield bytes;
  }
}

export function verifyWindowsAssets(dir, dist = fileURLToPath(new URL("../dist", import.meta.url))) {
  const exe = readFileSync(resolve(dir, "cca-app-manager.exe"));
  const names = ["index.html", "portal-runtime.html"];
  for (const name of readdirSync(join(dist, "assets"))) {
    if (/\.(css|m?js)$/.test(name)) names.push("assets/" + name);
  }
  let streams;
  for (const name of names) {
    const source = readFileSync(join(dist, name));
    const key = Buffer.from("/" + name);
    const isHtml = name.endsWith(".html");
    let found = false;
    for (let i = exe.indexOf(key); i >= 0; i = exe.indexOf(key, i + key.length)) {
      const start = i + key.length;
      if (matches(exe.subarray(start, start + source.length + 4096), source, isHtml)) {
        found = true;
        break;
      }
    }
    if (!found) {
      streams ??= [...linkedAssets(dir, exe)];
      found = exe.includes(key) && streams.some(bytes => matches(bytes, source, isHtml));
    }
    if (!source.length || !found) {
      throw new Error("Missing or damaged embedded asset " + name +
        ". Rebuild the frontend and Windows application with a fresh CARGO_TARGET_DIR.");
    }
  }
  return names.length;
}
