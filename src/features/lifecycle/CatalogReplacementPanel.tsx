import { compareVersions } from "./clientUpdates";
import { useState } from "react";
import { BusyButton } from "../../shared/BusyButton";
import { formatBytes } from "../../shared/format";
import { ModalDialog } from "../../ui/ModalDialog";
import type { CatalogReplacement } from "./useCatalogReplacement";

function ReplacementDecision({ flow }: { flow: CatalogReplacement }) {
  const [acceptDataRisk, acceptRisk] = useState(false);
  const [confirmL1, acceptL1] = useState(false);
  const { decision, busy } = flow;
  if (!decision) return null;
  const { value } = decision;
  if (decision.kind === "delete") {
    const item = decision.value;
    return <ModalDialog role="alertdialog" title="删除回退快照" closable={!busy} onClose={flow.cancel}
      actions={<>
        <button className="btn" disabled={busy} onClick={flow.cancel}>取消</button>
        <BusyButton busyKey="catalog:replacement:delete" className="btn btn-primary" disabled={busy}
          onAction={() => flow.confirm(false, false)}>确认删除</BusyButton>
      </>}>
      <p>{item.app} · v{item.fromVersion} → v{item.toVersion} · {new Date(item.createdAt).toLocaleString()} · {formatBytes(item.totalBytes)}</p>
      <p>仅删除这份快照和专用密钥，操作不可撤销。当前客户端配置和其他快照保持不变。</p>
    </ModalDialog>;
  }
  const replace = decision.kind === "replace" ? decision.value : null;
  const versions = decision.kind === "replace" ? decision.versions : undefined;
  const snapshot = decision.kind === "restore" ? decision.value : replace?.snapshot;
  const revision = replace && !replace.downgrade && replace.fromPackageVersion && replace.toPackageVersion &&
    compareVersions(replace.fromPackageVersion, replace.toPackageVersion) === -1;
  const title = decision.kind === "abandon" ? "取消启动确认" : decision.kind === "restore" ? "恢复回退快照" :
    replace?.track === "separate" ? "并列安装" : replace?.downgrade ? "回退版本" : revision ? "安装包修订" : "同版重装";
  const button = decision.kind === "abandon" ? "确认取消" : decision.kind === "restore" ? "确认恢复快照" :
    replace?.track === "separate" ? "确认并列安装" : replace?.downgrade ? "确认回退" : revision ? "确认安装修订" : "确认重装";
  return (
    <ModalDialog role="alertdialog" title={title} onClose={flow.cancel} closable={!busy}
      className="catalog-replacement-dialog"
      actions={<>
        <button type="button" className="btn" disabled={busy} onClick={flow.cancel}>取消</button>
        <BusyButton busyKey="catalog:replacement:confirm" className="btn btn-primary"
          disabled={busy || Boolean(replace?.downgrade && !acceptDataRisk) || Boolean(replace?.requiresL1 && !confirmL1)}
          onAction={() => flow.confirm(acceptDataRisk, confirmL1)}>{button}</BusyButton>
      </>}>
      <div className="stack-sm">
        {versions ? <>
          <strong>客户端 v{versions.fromApp} → v{versions.toApp}</strong>
          <span>MSIX 包 v{versions.fromPackage} → v{versions.toPackage}</span>
        </> : <>
          <strong>{replace ? "应用版本" : "版本记录"} v{value.fromVersion} → v{value.toVersion}</strong>
          {replace?.toPackageVersion && <span>来源包 {replace.fromPackageVersion ? "v" + replace.fromPackageVersion : "未知"} → v{replace.toPackageVersion}</span>}
        </>}
        {revision && <p>应用版本不变，只更新安装包修订。完成后请核对启动结果。</p>}
        {replace && (
          <>
            <p>{replace.track === "separate" ? "安装到独立目录，保留现有便携副本。各版本仍可能共用用户数据。" :
              replace.track === "portable" ? "将替换当前选中的便携副本。" :
              replace.track === "store" ? "使用已核验的离线 MSIX 包替换商店版。" : "将启动官方安装程序。"}
              请先完全退出客户端和后台服务。</p>
            {replace.downgrade && (
              <p className="text-warn">旧版可能无法读取新版升级过的 Chromium 存储。快照不包含浏览器缓存和大型会话正文目录，无法撤销这些数据的格式变化。</p>
            )}
          </>
        )}
        {decision.kind === "restore" && (
          <p className="text-warn">请先完全退出客户端。恢复会覆盖对应的配置和会话索引，之后新增的设置可能丢失。客户端版本不会改变。</p>
        )}
        {decision.kind === "abandon" && (
          <p>将停止等待本次启动验证，并取消本次关联的汉化和插件恢复。如果系统已自行切换版本，仅结束这次交接。保留安装文件及已有快照。</p>
        )}
        {snapshot && (
          <div className="surface-muted">{replace ? "将备份" : "将恢复"}核心配置和会话索引，共 {snapshot.fileCount} 个文件、
            {snapshot.databaseCount} 个 SQLite 数据库，约 {formatBytes(snapshot.totalBytes)}。</div>
        )}
        {replace?.downgrade && (
          <label className="row-wrap"><input type="checkbox" checked={acceptDataRisk} disabled={busy}
            onChange={event => acceptRisk(event.target.checked)} />我了解并接受跨版本数据风险</label>
        )}
        {replace?.requiresL1 && (
          <label className="row-wrap"><input type="checkbox" checked={confirmL1} disabled={busy}
            onChange={event => acceptL1(event.target.checked)} />同意先执行 L1，仅卸载 Claude 程序本体，保留用户数据</label>
        )}
      </div>
    </ModalDialog>
  );
}

export function CatalogReplacementPanel({ flow }: { flow: CatalogReplacement }) {
  if (!flow.enabled) return null;
  const { pending, busy, snapshots } = flow;
  return (
    <div className="stack-sm catalog-replacement-panel">
      {pending && (
        <div className="surface-muted stack-sm" role="status">
          <strong>等待启动确认 · {pending.track === "store" && !pending.toPackageVersion && pending.fromVersion.split(".").length === 4 ? "MSIX 包 " : ""}v{pending.fromVersion} → v{pending.toVersion}</strong>
          {pending.toPackageVersion && <span>{pending.track === "store" ? "MSIX 包" : "来源包"} {pending.fromPackageVersion ? "v" + pending.fromPackageVersion : "未知"} → v{pending.toPackageVersion}</span>}
          <p>完成安装后，请{pending.track === "separate" ? "先选中新安装的便携副本，再" : ""}启动客户端，确认可正常使用后完全关闭。
            请重新扫描并确认。{flow.recoveryHint}</p>
          <div className="row-wrap">
            <BusyButton busyKey="catalog:replacement:refresh" className="btn btn-sm" disabled={busy}
              onAction={flow.refresh}>重新扫描</BusyButton>
            <BusyButton busyKey="catalog:replacement:health" className="btn btn-sm btn-primary"
              disabled={busy || !flow.root} onAction={flow.healthy}>已验证并关闭客户端</BusyButton>
            <button type="button" className="btn btn-text" disabled={busy} onClick={flow.abandon}>取消启动确认</button>
          </div>
        </div>
      )}
      {flow.notice && <div className="inline-tip" role="status">{flow.notice}</div>}
      {flow.error && <div className="inline-tip text-warn" role="alert">{flow.error}</div>}
      {flow.error && pending === undefined &&
        <BusyButton busyKey="catalog:replacement:read" className="btn btn-sm" disabled={busy}
          onAction={flow.retryPending}>重新读取安装状态</BusyButton>}
      <div className="row-wrap">
        <BusyButton busyKey="catalog:replacement:snapshots" className="btn btn-text"
          disabled={busy} onAction={flow.loadSnapshots}>{snapshots ? "刷新回退快照" : "查看回退快照"}</BusyButton>
        {snapshots?.length === 0 && <span className="inline-tip">暂无回退快照</span>}
      </div>
      {Boolean(snapshots?.[0]?.damagedCount) &&
        <div className="inline-tip text-warn" role="alert">{snapshots?.[0].damagedCount} 份快照无法读取，已保留原文件。仍可预览其他快照。</div>}
      {Boolean(snapshots?.length) && <span className="inline-tip">回退快照不会自动删除，合计 {formatBytes(snapshots!.reduce((sum, item) => sum + item.totalBytes, 0))}。</span>}
      {snapshots?.map(item => (
        <div className="row-between" key={item.id}>
          <span className="inline-tip">{item.restorePending && "恢复未完成 · "}{item.app === "codex" && item.fromVersion.split(".").length === 4 && item.toVersion.split(".").length === 4 ? "包版本记录 " : ""}v{item.fromVersion} → v{item.toVersion} ·
            {" "}{new Date(item.createdAt).toLocaleString()} · {formatBytes(item.totalBytes)}</span>
          <BusyButton busyKey="catalog:replacement:restore" className="btn btn-sm" disabled={busy}
            onAction={() => flow.previewRestore(item.id)}>预览恢复</BusyButton>
          <button type="button" className="btn btn-text" disabled={busy || item.restorePending ||
            pending === undefined || pending?.snapshotId === item.id} onClick={() => flow.askDelete(item)}>删除快照</button>
        </div>
      ))}
      {flow.decision && <ReplacementDecision flow={flow} />}
    </div>
  );
}
