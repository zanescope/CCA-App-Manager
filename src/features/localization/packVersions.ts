import type { PackLocale, PackSummary } from "../../shared/ipc";

const LOCALE_LABELS: Record<PackLocale, string> = {
  "zh-CN": "简中",
  "zh-TW": "台繁",
  "zh-HK": "港繁",
};

export function describePackSources(packs: readonly PackSummary[] | null) {
  const remoteCount = new Set(packs?.filter(p => p.sourceKind !== "builtin").map(p => p.app)).size;
  const canClear = Boolean(packs?.some(p => p.sourceKind === "verified-override"));
  return {
    canClear,
    clearHint: canClear ? "清除手动覆盖后，优先使用有效的签名渠道词库，否则使用内置词库。" : "当前没有手动覆盖的词库",
    remoteCount,
    label: remoteCount > 0 ? `${remoteCount} 个应用已启用远程词库`
      : packs?.length ? "当前使用内置词库" : "待检查词库状态",
  };
}

export function packSourceLabel(sourceKind: string, builtin = "内置词库") {
  switch (sourceKind) {
    case "signed-channel": return "签名渠道词库";
    case "verified-override": return "远程已校验覆盖";
    case "builtin": return builtin;
    default: return "未知来源";
  }
}

export function groupPackVersions(packs: readonly PackSummary[]) {
  const groups = new Map<string, PackSummary[]>();
  for (const pack of packs) {
    const key = JSON.stringify([pack.app, pack.packVersion, pack.sourceKind]);
    const group = groups.get(key);
    if (group) group.push(pack);
    else groups.set(key, [pack]);
  }
  return Array.from(groups, ([key, group]) => {
    const { app, packVersion, sourceKind, entryCount } = group[0];
    const locales = group.length > 1 && group.every(p => p.entryCount === entryCount)
      ? `${group.map(p => LOCALE_LABELS[p.locale]).join("、")}各 ${entryCount} 条`
      : group.map(p => `${LOCALE_LABELS[p.locale]} ${p.entryCount} 条`).join("、");
    return { key, app, packVersion, sourceKind, locales };
  });
}
