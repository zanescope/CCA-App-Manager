import { activeInstallation, installRestriction, targetSlot } from "./activeInstallation";
import { useId, useState } from "react";
import { BusyButton } from "../../shared/BusyButton";
import { formatBytes } from "../../shared/format";
import type { CatalogArtifactSummary, FetchedCatalogManifest } from "../../shared/ipc";
import { CheckIcon, ChevronDownIcon, ClientBrandLogo } from "../../ui/Icons";
import { Select } from "../../ui/Select";
import { CLIENT_DISPLAY_NAMES, isMacOs, type ClientKey } from "../localization/clientMetadata";
import {
  catalogItemKey, isGitHubHostedUrl, type CatalogPlatform, type DownloadSourceProfile,
} from "./catalogSources";
import {
  catalogInstallActions, catalogVersions, clientKeyForAppId, clientInstallations, claudePortableDecision,
  defaultInstallMode, supportsInstallMode, type CatalogInstallMode, type InstallationChannel,
  evaluateCatalogEntry, findCachedCatalogArtifact, findCatalogEntry, isCodexStoreCatalogEntry, isCurrentHostPlatform,
  matchesCatalogDownload, mismatchedCodexVersion, selectClientCatalogEntry, catalogDelivery, verifiedActualCodexInstall,
  visibleCatalogReleases,
} from "./clientUpdates";
import type { LifecycleController } from "./useLifecycle";
import type { CatalogReplacement } from "./useCatalogReplacement";

interface Props {
  entries: CatalogArtifactSummary[];
  catalog: FetchedCatalogManifest;
  source: DownloadSourceProfile;
  lifecycle: LifecycleController;
  privacyMode: boolean;
  replacement?: CatalogReplacement;
  onChooseVersion?: (name: string) => void;
  onInstall?: () => void;
}

function packageLabel(entry: CatalogArtifactSummary) {
  if (entry.id === "claude-code-runtime") return "桌面内置组件";
  if (isCodexStoreCatalogEntry(entry)) return "MSIX";
  if (entry.installerKind === "portable-zip") return "便携包";
  return entry.installerKind === "cli-binary" ? "独立 CLI" : "官方安装程序";
}

function downloadFor(lifecycle: LifecycleController, entry: CatalogArtifactSummary) {
  const result = lifecycle.downloadedArtifacts?.[catalogItemKey(entry.id, entry.version, entry.platform)];
  return matchesCatalogDownload(entry, result) ? result : undefined;
}

function updateFor(lifecycle: LifecycleController, entry: CatalogArtifactSummary, mode: CatalogInstallMode) {
  const client = clientKeyForAppId(entry.id);
  const latest = client && lifecycle.clientUpdates?.byClient?.[client];
  const info = evaluateCatalogEntry(entry, lifecycle.scan, {
    cachedArtifacts: lifecycle.cachedArtifacts, managedInstalls: lifecycle.managedInstalls,
  }, downloadFor(lifecycle, entry), mode);
  // A verified installation can match this exact artifact despite a different catalog label.
  if (latest && latest.remoteEntry === entry && latest.status === "up-to-date" && info?.status === "update-available" &&
      (lifecycle.catalogTargets?.[client]?.installMode ?? defaultInstallMode(entry)) === mode) {
    return latest;
  }
  return info;
}

function restriction(lifecycle: LifecycleController, entry: CatalogArtifactSummary, mode: CatalogInstallMode) {
  const info = updateFor(lifecycle, entry, mode);
  const status = info?.status;
  switch (info?.decision?.kind) {
    case "package-revision": return "有安装包修订";
    case "repack": return "同版安装包已变化";
    case "conflict": return "版本方向冲突，仅可下载";
    case "unknown":
      if (status === "unknown-local-version" || (isCodexStoreCatalogEntry(entry) && !info.decision.targetAppVersion)) return "版本待核实";
  }
  if (status === "version-mismatch") {
    const download = downloadFor(lifecycle, entry);
    const versions = findCachedCatalogArtifact(entry, lifecycle.cachedArtifacts)?.codexStoreVersions;
    const actual = mismatchedCodexVersion(entry, download?.msixPackageVersion ?? versions?.cachedPackageVersion,
      download?.msixAppVersion ?? versions?.cachedAppVersion);
    return actual ? "版本不符，实际 v" + actual : "版本不符";
  }
  if (status === "ahead") return "低于当前版本";
  if (status === "up-to-date") return "当前版本";
  if (status === "no-newer-mirror-package") return "不高于当前版本";
  return null;
}

function versionLabel(lifecycle: LifecycleController, entry: CatalogArtifactSummary) {
  const cached = findCachedCatalogArtifact(entry, lifecycle.cachedArtifacts);
  const download = downloadFor(lifecycle, entry);
  const version = catalogVersions(entry, cached, download);
  if (!entry.appVersion && version.packageVersion && !download?.msixAppVersion &&
    !cached?.codexStoreVersions?.cachedAppVersion && isCodexStoreCatalogEntry(entry)) {
    version.appVersion = null;
  }
  const msix = isCodexStoreCatalogEntry(entry);
  return {
    ...version,
    label: version.appVersion ? "v" + version.appVersion : "应用版本待核实",
    note: version.packageVersion
      ? (msix || version.packageFormat === "msix" ? "MSIX 包 v" : "安装包 v") + version.packageVersion
      : msix ? "MSIX 版本待校验" : null,
  };
}

function PackageDetails({ entry, version, catalog, privacyMode }: {
  entry: CatalogArtifactSummary;
  version: ReturnType<typeof versionLabel>;
  catalog: FetchedCatalogManifest;
  privacyMode: boolean;
}) {
  const date = new Date(catalog.publishedAt);
  return <details className="catalog-package-details">
    <summary>安装包详情</summary>
    <dl>
      <dt>应用版本</dt><dd>{version.appVersion ?? "待核实"}</dd>
      {version.packageVersion && <><dt>包版本</dt><dd>{version.packageVersion}</dd></>}
      <dt>平台与格式</dt><dd>{entry.platform} · {version.packageFormat?.toUpperCase() ?? packageLabel(entry)}</dd>
      <dt>目录标签</dt><dd>{entry.version}</dd>
      {Number.isFinite(date.getTime()) && <><dt>目录发布时间</dt><dd>{date.toLocaleString()}</dd></>}
      <dt>下载来源</dt><dd>{Array.from(new Set(entry.sources.map(item => privacyMode
        ? item.kind === "official" ? "官方源" : "镜像源" : item.host))).join("、") || "未提供"}</dd>
      <dt>目录摘要</dt><dd>{catalog.pinned ? "已匹配独立固定摘要" : "未固定"}</dd>
      <dt>安装包签名</dt><dd>此处未验证发布者签名</dd>
      <dt>SHA-256</dt><dd className="mono">{entry.sha256}</dd>
    </dl>
  </details>;
}

const CHANNELS: Record<ClientKey, { key: InstallationChannel; label: string }[]> = {
  claude: [
    { key: "system", label: "官网安装版" },
    { key: "store", label: "微软商店版" },
    { key: "portable", label: "便携安装" },
  ],
  codex: [
    { key: "system", label: "官方离线安装" },
    { key: "portable", label: "便携安装" },
  ],
  antigravity: [
    { key: "system", label: "官网安装版" },
    { key: "portable", label: "便携安装" },
  ],
};

function InstallationChannels({ client, local, channel, onChange, busy, entries }: {
  client: ClientKey;
  local: ReturnType<typeof clientInstallations>;
  channel: InstallationChannel;
  onChange: (channel: InstallationChannel) => void;
  busy: boolean;
  entries: CatalogArtifactSummary[];
}) {
  const id = useId();
  const options = CHANNELS[client].filter(({ key }) =>
    key !== "portable" || client === "claude" || local.portable || entries.some(entry => supportsInstallMode(entry, key)));
  return (
    <div className="catalog-channels" role="group" aria-label={CLIENT_DISPLAY_NAMES[client] + " 安装方式"}>
      {options.map(({ key, label }) => {
        const copy = local[key];
        const selected = key === channel;
        const version = copy?.version ? "v" + copy.version : copy ? "应用版本待核实" : "未安装";
        const originPackage = copy?.sourcePackageVersion ?? (key === "portable" ? copy?.packageVersion : null);
        const packageText = originPackage ? "来源包 v" + originPackage :
          copy?.packageVersion ? (copy.kind === "msix-store" ? "MSIX 包 v" : "安装包 v") + copy.packageVersion : null;
        const versionId = id + "-" + key;
        const content = (
          <>
            <span className="catalog-channel-name">{label}</span>
            <span className="catalog-channel-version" id={versionId}>{version}</span>
            {packageText && <span className="catalog-channel-package">{packageText}</span>}
            {selected && <CheckIcon size={15} />}
          </>
        );
        const title = packageText ?? undefined;
        return options.length === 1 ? (
          <div key={key} className="catalog-channel" title={title}>{content}</div>
        ) : (
          <button type="button" className="catalog-channel" key={key} title={title}
            disabled={busy} aria-pressed={selected} aria-label={label} aria-describedby={versionId}
            onClick={() => onChange(key)}>{content}</button>
        );
      })}
    </div>
  );
}

function installationHint(client: ClientKey, channel: InstallationChannel) {
  if (channel === "portable") return "安装到独立目录，保留系统版";
  if (client === "codex") return "系统版（微软商店 / MSIX）使用官方离线包，不打开微软商店";
  return "使用官方安装程序，仅安装或更新官网版";
}

export function CatalogVersionCard(props: Props) {
  const { lifecycle, entries, catalog, onChooseVersion } = props;
  const { id, platform } = entries[0];
  const desktop = clientKeyForAppId(id);
  const client = desktop ?? (id === "codex-cli" ? "codex" : id === "claude-code" || id === "claude-code-runtime" ? "claude" : null);
  const name = desktop ? CLIENT_DISPLAY_NAMES[desktop] + " Desktop"
    : id === "codex-cli" ? "Codex CLI" : id === "claude-code" ? "Claude Code"
    : id === "claude-code-runtime" ? "Claude Code 桌面运行组件" : id;
  const busy = (client ? lifecycle.busyByClient?.[client] : undefined) ?? lifecycle.busyAction;
  const localDesktop = desktop && isCurrentHostPlatform(lifecycle.scan, platform);
  const target = desktop && localDesktop ? lifecycle.catalogTargets?.[desktop] : undefined;
  const [draftChannel, setDraftChannel] = useState<InstallationChannel>();
  const windows = localDesktop && platform.startsWith("windows-");
  const preferred = desktop && selectClientCatalogEntry(desktop, { apps: entries }, platform as CatalogPlatform);
  // Compact rows use the selected copy too, unless the channel has no downloadable
  // installer (e.g. Claude Store). In that case keep the guarded download fallback.
  const current = desktop && localDesktop ? activeInstallation(lifecycle.scan, desktop) : undefined;
  const active = !onChooseVersion || current?.channel === "system" ||
    (current?.channel === "portable" && entries.some(entry => supportsInstallMode(entry, "portable")))
    ? current : undefined;
  const defaultMode = active?.channel ?? target?.installMode ?? defaultInstallMode(preferred || entries[0]);
  const channel = windows && !onChooseVersion ? draftChannel ?? defaultMode : defaultMode;
  const mode = channel === "portable" ? "portable" : "system";
  const local = desktop && localDesktop ? clientInstallations(desktop, lifecycle.scan,
    entries.map(entry => findCachedCatalogArtifact(entry, lifecycle.cachedArtifacts)).find(item => item?.codexStoreVersions)) : {};
  // A native .exe can never install a Store or portable copy. Keep download-only
  // packages visible in their own channel, including unsupported host formats.
  const visible = visibleCatalogReleases(!windows ? entries : channel === "store" ? [] : entries.filter(entry =>
    supportsInstallMode(entry, mode) || (mode === "system" && !entry.actions?.portable)));
  // Browsing another installation must not carry over an unconfirmed release.
  const draft = lifecycle.catalogChoices?.[id + ":" + platform + ":" + mode + ":" + (desktop ? targetSlot(lifecycle.scan, desktop) : "")];
  const choice = onChooseVersion && localDesktop ? target : draft ?? (channel === defaultMode ? target : undefined);
  const selected = choice === null || (onChooseVersion && target?.invalid) ? undefined :
    choice ? findCatalogEntry({ ...catalog, apps: visible }, { id, platform, ...choice }) : visible[0];
  const summary = onChooseVersion && selected && versionLabel(lifecycle, selected);
  const downloadOnly = selected && !onChooseVersion && restriction(lifecycle, selected, mode);
  const showChannels = !onChooseVersion && windows && desktop;
  const allBlocked = !onChooseVersion && visible.length > 0 && visible.every(entry => restriction(lifecycle, entry, mode));
  const mismatch = visible.some(entry => updateFor(lifecycle, entry, mode)?.status === "version-mismatch");
  const replaceable = visible.some(entry => props.replacement?.choices(entry, mode).length);
  return (
    <section className={onChooseVersion ? "catalog-item-card catalog-item-card--compact" : "catalog-item-card"} aria-label={name}>
      <div className="row-between">
        <div className="row-wrap">
          {client && <span className="client-logo-glyph" aria-hidden="true"><ClientBrandLogo client={client} size={17} /></span>}
          <strong className="extension-title">{name}</strong>
          {onChooseVersion && (
            <button type="button" className="btn btn-sm catalog-version-trigger" aria-haspopup="dialog"
              title="版本选择" aria-label={"选择 " + name + " 安装版本"} disabled={busy}
              onClick={() => onChooseVersion(name)}>
              {summary?.label ?? "重新选择"}
              <ChevronDownIcon size={13} />
            </button>
          )}
          {summary && selected && (
            <>
              {lifecycle.isCatalogArtifactCached?.(selected) && <span className="status-badge status-ok">已下载</span>}
              <span className="inline-tip">{summary.note ?? packageLabel(selected)} · {formatBytes(selected.sizeBytes)}</span>
            </>
          )}
          {!onChooseVersion && !windows && local[mode]?.version && (
            <span className="inline-tip">本机 v{local[mode]?.version}</span>
          )}
        </div>
        {!onChooseVersion && (
          <span className="inline-tip" role="status">
            {visible.length ? visible.length + " 个版本" : channel === "store" ? "由微软商店管理" :
              desktop === "claude" && mode === "portable" ? "本机副本" : "暂无安装包"}
          </span>
        )}
      </div>
      {showChannels && (
        <InstallationChannels client={showChannels} channel={channel} onChange={setDraftChannel}
          local={local} busy={busy} entries={entries} />
      )}
      {showChannels && visible.length > 0 && (
        <div className="catalog-context inline-tip" role="status">
          {mismatch ? "清单标称版本与包内实测不一致，不能设为自动更新目标；高于本机的已下载包可按实测版本直接安装。" :
            allBlocked ? (replaceable ? "当前来源没有更高版本。可单独预览重装或回退。" :
              "当前来源没有更高版本，仅可下载") : installationHint(showChannels, channel)}
          {showChannels === "codex" && channel === "system" && local.system?.packageVersion &&
            " · 本机 MSIX v" + local.system.packageVersion}
        </div>
      )}
      {!onChooseVersion && visible.length === 0 && (
        <div className="catalog-channel-state" role="status">
          {channel === "store" ? (
            <span className="inline-tip">请在 Microsoft Store 中{local.store ? "检查更新" : "安装 Claude"}。官网安装程序仅适用于官网版。</span>
          ) : desktop === "claude" && mode === "portable" ? (
            <ClaudePortableSource lifecycle={lifecycle} busy={busy} onInstall={props.onInstall} />
          ) : (
            <span className="inline-tip">当前来源没有适用的{mode === "portable" ? "便携包" : "系统安装包"}，请切换来源或安装方式。</span>
          )}
        </div>
      )}
      {!onChooseVersion && visible.length > 0 && (
        <VersionList key={channel} {...props} entries={visible} name={name} selected={selected} busy={busy} mode={mode} />
      )}
      {selected && !downloadOnly && (
        <PackageActions {...props} key={[selected.version, selected.sha256, props.source.id, mode].join(":")}
          app={selected} name={name} busy={busy} installMode={mode} />
      )}
      {choice === null && <span role="alert" className="inline-tip text-warn">目标版本记录异常，请重新选择。</span>}
      {!selected && choice && visible.length > 0 && (
        <span role="alert" className="inline-tip text-warn">
          所选版本 {choice.version} 已不可用或安装包内容已变化，请重新选择。
        </span>
      )}
    </section>
  );
}

function VersionList({ entries, lifecycle, catalog, source, name, selected, busy, mode, onInstall, replacement, privacyMode }: Props & {
  mode: CatalogInstallMode;
  name: string;
  selected?: CatalogArtifactSummary;
  busy: boolean;
}) {
  const radioGroup = useId();
  const [expanded, setExpanded] = useState(false);
  const visible = expanded ? entries : entries.filter((entry, index) => index < 5 || entry === selected);
  return (
    <>
      <div className="catalog-versions" role="radiogroup" aria-label={"选择 " + name + " 版本"}>
        {visible.map((entry, index) => {
          const version = versionLabel(lifecycle, entry);
          const { label, note } = version;
          const decision = updateFor(lifecycle, entry, mode)?.decision;
          const blocked = restriction(lifecycle, entry, mode);
          const client = clientKeyForAppId(entry.id);
          const target = client && lifecycle.catalogTargets?.[client];
          const isTarget = target && !target.invalid && target.installMode === mode &&
            target.platform === entry.platform && target.version === entry.version &&
            target.sha256.toLowerCase() === entry.sha256.toLowerCase();
          const itemKey = catalogItemKey(entry.id, entry.version, entry.platform);
          const delivery = catalogDelivery(entry, source.mirrorPrefix, lifecycle.preferDirectMsix);
          const downloaded = downloadFor(lifecycle, entry);
          const cached = findCachedCatalogArtifact(entry, lifecycle.cachedArtifacts);
          const actualCodex = blocked && !installRestriction(lifecycle.scan, "codex", mode)
            ? verifiedActualCodexInstall(entry, lifecycle.scan, mode, cached, downloaded)
            : null;
          const actualLabel = actualCodex
            ? `按实测 v${actualCodex.targetVersion} ${mode === "portable" ? "便携安装" : "安装"}`
            : null;
          return (
            <div className="catalog-version" key={entry.version + ":" + entry.sha256}>
              <label>
                <input type="radio" name={radioGroup} value={entry.version} disabled={busy || Boolean(blocked)}
                  checked={!blocked && entry === selected} onChange={() => lifecycle.chooseCatalogArtifact(entry, mode)} />
                <span className="mono catalog-version-number" title={note ?? undefined}>{label}</span>
                <span className="row-wrap">
                  {blocked ? <span className="inline-tip">{blocked}</span>
                    : index === 0 && entries.length > 1 && <span className="status-badge status-missing">最新</span>}
                  {isTarget && <span className="status-badge status-ok">目标</span>}
                  {lifecycle.isCatalogArtifactCached?.(entry) && <span className="status-badge status-ok">已下载</span>}
                  {note && (selected === entry || version.packageVersion) &&
                    <span className="inline-tip">{note}</span>}
                </span>
                <span className="inline-tip">{packageLabel(entry)} · {formatBytes(entry.sizeBytes)}</span>
              </label>
              {blocked && (
                <div className="row-wrap catalog-blocked-actions">
                  {replacement?.choices(entry, mode).map(track => (
                    <BusyButton key={track} busyKey={"catalog:Replace:" + itemKey + ":" + track}
                      className="btn btn-sm"
                      title="下载并核验安装包，预览后再确认"
                      disabled={busy || replacement.busy || !delivery.selectedSourceUrl}
                      onAction={() => replacement.start(entry, mode, track)}>
                      {track === "separate" ? "并列安装" :
                        decision?.kind === "package-revision" ? "应用包修订" :
                        decision?.kind === "repack" ? "重装新包" :
                        updateFor(lifecycle, entry, mode)?.status === "up-to-date" ? "同版重装" : "回退"}
                    </BusyButton>
                  ))}
                  {actualCodex && actualLabel && lifecycle.handleInstallActualCodexArtifact && (
                    <BusyButton busyKey={"catalog:InstallActual:" + itemKey} className="btn btn-primary btn-sm"
                      disabled={busy || !delivery.selectedSourceUrl}
                      onAction={() => {
                        onInstall?.();
                        return lifecycle.handleInstallActualCodexArtifact({
                          catalog: catalog.rawCatalog,
                          manifestSha256: catalog.manifestSha256,
                          entry,
                          actualVersion: actualCodex.targetVersion,
                          installMode: mode,
                          ...delivery,
                        });
                      }}>
                      {actualLabel}
                    </BusyButton>
                  )}
                  {downloaded?.exportedPath && lifecycle.handleRevealDownloadedArtifact ? (
                    <BusyButton busyKey={"catalog:Reveal:" + itemKey} className="btn btn-text" disabled={busy}
                      onAction={() => lifecycle.handleRevealDownloadedArtifact(downloaded.fileName, downloaded.sha256)}>
                      打开所在目录
                    </BusyButton>
                  ) : !actualCodex && (
                    <BusyButton busyKey={"catalog:Download:" + itemKey} className="btn btn-text"
                      title={`仅下载 ${name} ${label}`}
                      disabled={busy || !delivery.selectedSourceUrl || !lifecycle.handleDownloadCatalogArtifact}
                      onAction={() => lifecycle.handleDownloadCatalogArtifact({
                        catalog: catalog.rawCatalog, manifestSha256: catalog.manifestSha256, ...delivery,
                        appId: entry.id, version: entry.version, platform: entry.platform,
                      })}>仅下载</BusyButton>
                  )}
                </div>
              )}
              {entry.kind === "desktop" && <PackageDetails entry={entry} catalog={catalog} version={version} privacyMode={privacyMode} />}
            </div>
          );
        })}
      </div>
      {entries[0]?.kind === "desktop" && entries.length < 5 && (
        <div className="inline-tip">当前来源仅有 {entries.length} 个稳定版本，已列出此平台和安装方式的全部可用版本。</div>
      )}
      {entries.length > 5 && (
        <button type="button" className="btn btn-text catalog-expand" aria-expanded={expanded}
          onClick={() => setExpanded(!expanded)}>{expanded ? "收起历史版本" : "显示全部版本"}</button>
      )}
    </>
  );
}

function ClaudePortableSource({ lifecycle, busy, onInstall }: Pick<Props, "lifecycle" | "onInstall"> & { busy: boolean }) {
  const [review, setReview] = useState<string | null>(null);
  const { store, portable } = clientInstallations("claude", lifecycle.scan);
  const restriction = installRestriction(lifecycle.scan, "claude", "portable");
  if (restriction) return <span className="inline-tip">{restriction}</span>;
  const sync = claudePortableDecision(lifecycle.scan);
  const canSync = sync.canAutoInstall;
  if (!store?.root || !store.version) {
    return <span className="inline-tip">便携副本需要本机已安装的 Claude 微软商店版。官网安装程序不包含便携包。</span>;
  }
  const revision = sync.kind === "package-revision" && portable?.sourcePackageVersion &&
    store.packageVersion && portable.root && lifecycle.scan?.clientVersions?.length;
  const identity = JSON.stringify([portable?.root, store.root, store.version, portable?.sourcePackageVersion, store.packageVersion]);
  return (
    <div className="row-between">
      <span className="inline-tip">从本机微软商店版 v{store.version} 创建或更新便携副本
        {!canSync && (sync.note ? " · " + sync.note : portable?.version ? " · 没有更高版本" : " · 无法核对便携版版本")}
      </span>
      {revision && (review !== identity ? (
        <button type="button" className="btn btn-sm" disabled={busy}
          onClick={() => setReview(identity)}>核对安装包修订</button>
      ) : (
        <div className="row-wrap" role="group" aria-label="确认更新 Claude 便携来源包">
          <span className="inline-tip">应用仍为 v{store.version}。来源包 {portable.sourcePackageVersion} → {store.packageVersion}，只同步当前便携副本。</span>
          <button type="button" className="btn btn-sm" disabled={busy} onClick={() => setReview(null)}>取消</button>
          <BusyButton busyKey="claude:ClaudePortableClone" className="btn btn-sm btn-primary" disabled={busy}
            onAction={() => {
              setReview(null);
              onInstall?.();
              return lifecycle.handleClaudePortableUpdate(store.version!, true);
            }}>确认同步修订</BusyButton>
        </div>
      ))}
      {canSync && (
        <BusyButton busyKey="claude:ClaudePortableClone" className="btn btn-primary btn-sm" disabled={busy}
          onAction={() => {
            onInstall?.();
            return portable ? lifecycle.handleClaudePortableUpdate(store.version!) : lifecycle.handleClaudePortableClone(store.root!);
          }}>{portable ? "更新便携副本" : "创建便携副本"}</BusyButton>
      )}
    </div>
  );
}

function PackageActions({
  app, name, lifecycle, catalog, privacyMode, source, busy, onInstall, onChooseVersion, installMode,
}: Props & { app: CatalogArtifactSummary; name: string; busy: boolean; installMode: CatalogInstallMode }) {
  const { scan } = lifecycle;
  const [node, setNode] = useState<string>();
  const itemKey = catalogItemKey(app.id, app.version, app.platform);
  const { selectedSourceUrl, mirrorPrefix } = catalogDelivery(app, source.mirrorPrefix, lifecycle.preferDirectMsix, node);
  const downloaded = downloadFor(lifecycle, app);
  const hostMatches = isCurrentHostPlatform(scan, app.platform);
  const client = clientKeyForAppId(app.id);
  const update = updateFor(lifecycle, app, installMode);
  const msix = hostMatches && client === "codex" && app.platform.startsWith("windows-") && app.actions?.store;
  const status = update?.status;
  const actions = catalogInstallActions(app, status, downloaded);
  const active = client && activeInstallation(scan, client);
  const restriction = client && installRestriction(scan, client, installMode);
  const reviewOnly = update?.decision && !update.decision.canAutoInstall &&
    (app.appVersion || app.packageVersion || app.packageFormat || scan?.clientVersions?.length ||
      (isCodexStoreCatalogEntry(app) && !update.decision.targetAppVersion));
  const installable = !restriction && !reviewOnly && (installMode === "portable" ? actions.portable : msix ? actions.store : actions.native);
  const cached = findCachedCatalogArtifact(app, lifecycle.cachedArtifacts);
  const actualCodex = !installable && !restriction
    ? verifiedActualCodexInstall(app, scan, installMode, cached, downloaded)
    : null;
  const actualLabel = actualCodex
    ? `按实测 v${actualCodex.targetVersion} ${installMode === "portable" ? "便携安装" : "安装"}`
    : null;
  const payload = { catalog: catalog.rawCatalog, manifestSha256: catalog.manifestSha256, selectedSourceUrl, mirrorPrefix, ...(node ? { manualNode: true } : {}) };
  const label = downloaded && actions.native ? (isMacOs(scan?.os) ? "打开安装包" : "直接运行安装程序")
    : downloaded && installMode === "portable" ? "安装便携副本"
    : downloaded ? "安装已下载版本"
    : status === "update-available" ? "下载并更新" : "下载并安装";
  return (
    <>
      {hostMatches && app.id === "claude-code-runtime" && (
        <span className="inline-tip" role="status">
          用于 Claude 桌面版内置组件；下载后可在「开始使用 → Claude → ⋯ → Claude Code 组件」离线部署。
        </span>
      )}
      {hostMatches && update && !installable && (
        <span className="inline-tip" role="status">
          {status === "version-mismatch"
            ? (actualCodex ? `${update.versionNote}（包内实测 v${actualCodex.targetVersion}，可按实测版本安装）` : update.versionNote)
            : restriction || update.decision?.note || (status === "ahead" ? "已安装更高版本。请在版本选择中查看可用操作。" : status === "up-to-date" ? "当前版本已安装。" :
              status === "no-newer-mirror-package" ? "该安装包未高于已安装版本。" : "此版本仅支持下载。")}
        </span>
      )}
      <div className="catalog-version-actions">
        {app.sources.length > 1 && (
          <Select
            ariaLabel={"选择 " + name + " 节点"}
            size="sm"
            className="catalog-node-select"
            disabled={busy}
            value={String(app.sources.findIndex(src => src.url === selectedSourceUrl))}
            options={app.sources.map((src, index) => ({
              value: String(index), priority: src.priority,
              label: (src.regionHint?.toLowerCase() === "cn" ? "CN 镜像" :
                isGitHubHostedUrl(src.url) ? "GitHub 镜像" : src.kind === "mirror" ? "镜像源" : "官方源") +
                (privacyMode ? "" : " · " + src.host),
            })).sort((a, b) => a.priority - b.priority)}
            onChange={next => setNode(app.sources[Number(next)].url)}
          />
        )}
        <div className="card-actions mt-0">
          {installable && client && (!active || active.channel === installMode) && !onChooseVersion && lifecycle.confirmCatalogTarget && (
            <button type="button" className="btn btn-sm" disabled={busy || !selectedSourceUrl}
              title={`将 ${versionLabel(lifecycle, app).label} 用于${status === "update-available" ? "一键更新" : "一键安装"}`}
              onClick={() => {
                if (lifecycle.confirmCatalogTarget(app, installMode)) onInstall?.();
              }}>设为目标版本</button>
          )}
          <BusyButton busyKey={"catalog:Download:" + itemKey}
            className={installable || actualCodex ? "btn btn-sm" : "btn btn-primary btn-sm"}
            disabled={busy || !selectedSourceUrl || !lifecycle.handleDownloadCatalogArtifact}
            onAction={() => lifecycle.handleDownloadCatalogArtifact({
              ...payload, appId: app.id, version: app.version, platform: app.platform,
            })}>
            {downloaded ? "重新下载" : installable ? "仅下载" : "下载安装包"}
          </BusyButton>
          {!installable && actualCodex && actualLabel && lifecycle.handleInstallActualCodexArtifact && (
            <BusyButton busyKey={"catalog:InstallActual:" + itemKey} className="btn btn-primary btn-sm"
              disabled={busy || !selectedSourceUrl}
              title={actualLabel + " " + name}
              onAction={() => {
                onInstall?.();
                return lifecycle.handleInstallActualCodexArtifact({
                  ...payload,
                  entry: app,
                  actualVersion: actualCodex.targetVersion,
                  installMode,
                });
              }}>
              {actualLabel}
            </BusyButton>
          )}
          {installable && (
            <BusyButton busyKey={"catalog:InstallOrUpdate:" + itemKey} className="btn btn-primary btn-sm"
              disabled={busy || !selectedSourceUrl}
              title={label + " " + name + " " + versionLabel(lifecycle, app).label}
              onAction={() => {
                onInstall?.();
                return downloaded && actions.native
                  ? lifecycle.handleLaunchVerifiedInstaller({
                      appId: app.id, version: app.version, fileName: downloaded.fileName, expectedSha256: downloaded.sha256,
                    })
                  : lifecycle.handleInstallOrUpdateCatalogArtifact({ ...payload, entry: app, installMode });
              }}>
              {label}
            </BusyButton>
          )}
        </div>
      </div>
      {source.mirrorPrefix && selectedSourceUrl && !isGitHubHostedUrl(selectedSourceUrl) && !lifecycle.autoRoute && (
        <div className="inline-tip text-warn">当前节点非 GitHub 域名，将直连此节点，GitHub 代理仅用于 GitHub 地址。</div>
      )}
      {downloaded && (
        <div className="catalog-download-result" role="status">
          <div className="flex-1-min">
            <strong className="text-ok">已下载并校验</strong>{" "}
            <span className="mono">{privacyMode ? "文件名已隐藏" : downloaded.fileName}</span>
            {!hostMatches && <div className="inline-tip">该安装包属于其他操作系统或架构，可打开所在目录复制到目标设备。</div>}
            {hostMatches && !downloaded.actions?.native && !downloaded.actions?.portable && !downloaded.actions?.store && (
              <div className="inline-tip">
                {app.id === "claude-code-runtime"
                  ? "已下载到本地缓存。请前往「开始使用 → Claude → ⋯ → Claude Code 组件」完成部署。"
                  : isMacOs(scan?.os) && app.kind === "desktop" && /\.zip$/i.test(downloaded.fileName)
                    ? "请核对发布者，在访达中解压并将 .app 拖入「应用程序」手动安装，然后重新扫描。"
                    : /\.msix(?:bundle)?$/i.test(downloaded.fileName)
                      ? "请核对发布者；Windows 下若双击提示权限不足，请在管理员 PowerShell 运行 Add-AppxPackage 安装，或改为便携安装。"
                      : "当前平台或来源仅支持下载，请核对发布者后再手动安装。"}
              </div>
            )}
          </div>
          {downloaded.exportedPath && lifecycle.handleRevealDownloadedArtifact && (
            <BusyButton busyKey={"catalog:Reveal:" + itemKey} className="btn btn-sm" disabled={busy}
              onAction={() => lifecycle.handleRevealDownloadedArtifact(downloaded.fileName, downloaded.sha256)}>
              打开所在目录
            </BusyButton>
          )}
        </div>
      )}
    </>
  );
}
