// SPDX-License-Identifier: AGPL-3.0-only

// Keep the two deliberately distributive expressions tied to their reviewed
// message and wording. A second repetition in the same message still fails.
const intentional = new Map([
  ["8rUmxzZqsP", /^一[个個]一[个個]地/],
  ["Yo7+NWe6A3", /一步一步指[导導]/],
]);

// Bounded to avoid quadratic work on a long unbroken Han input. A single
// repeated character can be part of a name or word such as 謝謝 or 星星.
export function repeatedPhrases(pack) {
  const findings = [];
  function inspect(key, text, reviewed) {
    if (typeof text !== "string") return;
    let visible = text.replace(/<\/?(?:b|strong|em|i|link|span)>/gu, "");
    if (reviewed) visible = visible.replace(reviewed, " ");
    // A one-character counter attached twice to a credit amount escapes
    // the multi-character check below. Keep ordinary words like 點點頭.
    for (const match of visible.matchAll(/([點点])\s*\1[數数]/gu)) {
      findings.push(key + " (" + match[0] + ")");
    }
    for (const match of visible.matchAll(/(\p{Script=Han}{2,16})\s*\1/gu)) {
      findings.push(key + " (" + match[1] + ")");
    }
  }
  inspect("description", pack.description);
  for (const entry of pack.entries ?? []) inspect("entries." + entry.key, entry.target);
  for (const [id, text] of Object.entries(pack.jsonCatalog ?? {})) {
    inspect("jsonCatalog." + id, text, pack.app === "claude" && intentional.get(id));
  }
  for (const rule of pack.dynamicPatterns ?? []) {
    inspect("dynamicPatterns." + rule.key, rule.replacement);
  }
  for (const [id, plugin] of Object.entries(pack.pluginMetadata ?? {})) {
    for (const [field, value] of Object.entries(plugin)) {
      const key = "pluginMetadata." + id + "." + field;
      if (Array.isArray(value)) value.forEach((text, i) => inspect(key + "[" + i + "]", text));
      else inspect(key, value);
    }
  }
  return findings;
}

export function checkRepeatedPhrases(filename, pack) {
  const repetitions = repeatedPhrases(pack);
  if (repetitions.length) {
    throw new Error(filename + " repeated Chinese phrases: " + repetitions.slice(0, 20).join(", "));
  }
}
