// SPDX-License-Identifier: AGPL-3.0-only
// Keep small integer counts exact. Promote a rounded 1000K or 1000M.
function ccaClaudeTokenCount(count) {
  if (count < 10000) return count.toLocaleString("en-US");
  const [scale, unit] = count < 999950 ? [1e3, "K"] :
    count < 999950000 ? [1e6, "M"] : [1e9, "B"];
  return Math.round(count * 10 / scale) / 10 + unit;
}
