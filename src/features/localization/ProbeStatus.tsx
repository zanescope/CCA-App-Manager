import type { ClientCompatibility } from "../../shared/ipc";
import { BusyButton } from "../../shared/BusyButton";
import type { ClientKey, localizationAction } from "./clientMetadata";

const levels: Record<string, string> = {
  L0: "L0 · 已验证构建",
  L1: "L1 · 结构检查通过",
  L2: "L2 · 部分增强可用",
  unsupported: "未通过预探测",
  blocked: "受兼容规则限制",
  unavailable: "词库待确认",
  legacy: "旧版侧栏待核验",
};

export function ProbeStatus({ result, restore }: {
  result?: ClientCompatibility;
  restore?: { client: ClientKey; language: ReturnType<typeof localizationAction>; busy: boolean };
}) {
  const level = result?.probeLevel;
  if (!level || !levels[level]) return null;
  const skipped = result?.skippedEnhancements?.join("、");
  const limited = level !== "L0" && level !== "L1";
  const needsFullRestore = restore?.language.canRestore && (restore.language.canKeepPlugin || !restore.language.isLocalized);
  return (
    <span className="client-probe" data-probe-level={level}>
      <span className={`status-badge ${limited ? "status-warn" : "status-ok"}`}>{levels[level]}</span>
      {skipped && <span className="inline-tip">已跳过{skipped}</span>}
      {limited && restore && needsFullRestore && (
        <BusyButton className="btn btn-sm" busyKey={`${restore.client}:Restore`} disabled={restore.busy}
          title="还原原版并移除配置插件" onAction={restore.language.restoreAll}>一键完整还原</BusyButton>
      )}
    </span>
  );
}
