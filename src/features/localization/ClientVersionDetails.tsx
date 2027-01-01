import type { AllAppsScanReport, ClientVersionInfo } from "../../shared/ipc";
import type { ClientUpdateInfo } from "../lifecycle/clientUpdates";
import { catalogIsMsix } from "../lifecycle/versionDecision";
import { clientVersionEvidence } from "../lifecycle/activeInstallation";
import { CLIENT_DISPLAY_NAMES, type ClientKey } from "./clientMetadata";

const origin = (row: ClientVersionInfo) => row.channel === "portable" ? "便携副本" :
  row.channel === "store" ? "微软商店 / MSIX" :
    row.installKind === "windows-system" ? "系统安装" :
    row.installKind === "windows-user" ? "当前用户" : "本机安装";

function packageLabel(row: ClientVersionInfo) {
  if (row.channel === "portable") return row.sourcePackageVersion ? "来源包 v" + row.sourcePackageVersion : "";
  if (!row.packageVersion) return "";
  if (row.packageSource === "bundle") return "构建号 " + row.packageVersion;
  return (row.channel === "store" || row.packageFormat === "msix" ? "MSIX 包 v" : "安装包 v") + row.packageVersion;
}

function evidenceText(row: ClientVersionInfo) {
  if (row.evidence === "conflict") return "信息冲突，请重新扫描";
  if (row.evidence === "inferred") return "仅有目录线索" + (row.inferredVersion ? " " + row.inferredVersion : "");
  if (row.evidence !== "known") return "应用版本待核实";
  return row.appSource === "bundle" ? "应用包信息" : "应用内版本";
}

export function availableVersion(update?: ClientUpdateInfo | null) {
  if (update?.inAppVersion && !update.remoteEntry?.appVersion) {
    return update.latestVersion ? "MSIX 包 v" + update.latestVersion : null;
  }
  const release = update?.decision ? update.decision.targetAppVersion : update?.latestVersion;
  return release ? "v" + release : null;
}

export function versionNotice(update?: ClientUpdateInfo | null) {
  const decision = update?.decision;
  switch (decision?.kind) {
    case "package-revision": return "有安装包修订";
    case "repack": return "同版安装包已变化";
    case "conflict": return update?.status === "no-newer-mirror-package" && update.inAppVersion
      ? null : "版本方向冲突，仅可下载";
    case "unknown": return update?.status === "unknown-local-version" ? "版本待核实" : null;
    default: return null;
  }
}

export function ClientVersionDetails({ client, scan, update }: {
  client: ClientKey; scan: AllAppsScanReport | null; update?: ClientUpdateInfo | null;
}) {
  if (!scan?.[client]?.detected) return null;
  const active = clientVersionEvidence(scan, client);
  const rows = scan.clientVersions?.filter(row => row.app === client) ?? [];
  const note = versionNotice(update);
  const entry = update?.remoteEntry;
  const remote = client === "codex" && entry && catalogIsMsix(entry) &&
    entry.appVersion && entry.packageVersion && update?.status !== "version-mismatch"
    ? `镜像应用 v${entry.appVersion} · MSIX 包 v${entry.packageVersion}` : null;
  if (!rows.length) {
    const pkg = scan[client].installKind === "msix-store"
      ? client === "codex" ? scan.codexMsixPackageVersion : scan.claudeMsixPackageVersion : null;
    if (!pkg && !note && !remote) return null;
    return <div className="inline-tip">{pkg && <>MSIX 包已安装 v{pkg}
      {update?.status === "no-newer-mirror-package" && !note && " · 暂无更新"}</>}
      {remote && <span className="mono">{pkg && " · "}{remote}</span>}
      {note && <span> {note}</span>}</div>;
  }
  if (!active) return <div className="inline-tip text-warn">所选安装已变化，请重新扫描。</div>;
  const selectedPackage = packageLabel(active);
  const options = scan[`${client}InstallOptions`] ?? [];
  return (
    <details className="client-version-details" key={active.instanceId ?? active.track}>
      <summary>
        {selectedPackage && <span className="mono">{selectedPackage} · </span>}
        {rows.length > 1 ? "对照 " + rows.length + " 个安装实例" : "查看版本来源"}
        {remote && <span className="mono"> · {remote}</span>}
        {note && <span className="text-warn"> · {note}</span>}
      </summary>
      <div className="client-version-scroll">
        <table aria-label={CLIENT_DISPLAY_NAMES[client] + " 安装版本对照"}>
          <thead><tr><th>安装实例</th><th>应用版本</th><th>包版本</th><th>版本依据</th></tr></thead>
          <tbody>{rows.map((row, index) => {
            const label = options.find(option => option.track === row.track && option.installRoot === row.installRoot)?.label;
            return <tr key={row.instanceId ?? row.track + index} aria-current={row.active || undefined}>
              <th scope="row">{label || origin(row)}{row.active && <span className="status-badge status-ok">当前</span>}</th>
              <td className="mono">{row.evidence === "known" && row.appVersion ? "v" + row.appVersion : "待核实"}</td>
              <td className="mono">{packageLabel(row) || "—"}</td>
              <td>{evidenceText(row)}{row.architecture && " · " + row.architecture}
                {row.packageArchitecture && row.packageArchitecture !== row.architecture && " · 包 " + row.packageArchitecture}</td>
            </tr>;
          })}</tbody>
        </table>
      </div>
      {active.channel === "portable" && <p>来源包记录创建或同步此副本时使用的安装包。本机商店版可独立更新。</p>}
      {active.channel === "store" && <p>包版本来自本机注册信息。商店线上可用版本需另行检查。</p>}
    </details>
  );
}
