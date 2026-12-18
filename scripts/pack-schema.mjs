// SPDX-License-Identifier: AGPL-3.0-only
export const apps = ["antigravity", "claude", "codex"];
export const locales = ["zh-CN", "zh-TW", "zh-HK"];

export function parseUniqueJson(raw, label) {
  const parsed = JSON.parse(raw);
  // JSON.parse silently discards duplicate keys, including escape-equivalent keys.
  const stack = [];
  for (const [token, key] of raw.matchAll(/"(?:[^"\\]+|\\.)*"(\s*:)?|[{}]/g)) {
    if (token === "{") stack.push(new Set());
    else if (token === "}") stack.pop();
    else if (key) {
      const name = JSON.parse(token.slice(0, -key.length));
      if (stack.at(-1).has(name)) throw new Error("Duplicate " + label + " key: " + name);
      stack.at(-1).add(name);
    }
  }
  return parsed;
}
