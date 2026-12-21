import { useFlavor } from "../../app/FlavorContext";
import type { AllAppsScanReport, ClientCompatibility } from "../../shared/ipc";
import { maskSensitive, maskUrlOrPathField } from "../../shared/privacy";
import { useCopyFeedback } from "../../shared/useCopyFeedback";
import { ClientBrandLogo, RefreshIcon, ShieldIcon } from "../../ui/Icons";
import { resolveConfigPluginOption, useAutoInstallPlugin } from "../connections/configPlugin";
import { toConnectionClient } from "../connections/clientIdentity";
import { CLIENT_DISPLAY_NAMES, CLIENT_ORDER, currentCompatibility, type ClientKey } from "../localization/clientMetadata";
import type { CompatibilityController } from "./useClientCompatibility";

const recognition: Record<string, string> = {
  verified: "已验证版本", dynamic: "按结构识别", unknown: "版本待核实", blocked: "受规则限制",
};

const featureLabels: Record<string, string> = {
  installed: "已启用", available: "可用", unsupported: "暂不支持", blocked: "受限",
  outdated: "可更新", damaged: "需修复", deferred: "等待恢复", restored: "已恢复",
  failed: "恢复失败", unknown: "待核实", checkOnApply: "应用时校验",
};

function FeatureStatus({ name, status }: { name: string; status: string }) {
  const tone = ["damaged", "failed", "blocked"].includes(status)
    ? "status-danger"
    : ["deferred", "outdated"].includes(status)
      ? "status-warn"
      : ["installed", "restored"].includes(status) ? "status-ok" : "status-missing";
  return <span className={`status-badge ${tone}`}>{name} · {featureLabels[status] ?? featureLabels.unknown}</span>;
}

interface Props {
  controller: CompatibilityController;
  scan: AllAppsScanReport | null;
  privacyMode: boolean;
  embedded?: boolean;
}

function ClientRow({ app, scan, client, privacyMode }: {
  app: ClientKey;
  scan: AllAppsScanReport | null;
  client?: ClientCompatibility;
  privacyMode: boolean;
}) {
  const detected = scan?.[app]?.detected;
  const version = detected && (client?.version || scan?.[app]?.appVersion);
  const name = CLIENT_DISPLAY_NAMES[app];
  return (
    <li className="compatibility-row" aria-label={name}>
      <div className="compatibility-identity">
        <ClientBrandLogo client={app} size={17} />
        <strong>{name}</strong>
        {version && <span className="mono">v{version}</span>}
      </div>
      {client ? (
        <>
          <div className="compatibility-match">
            <span>{recognition[client.matchKind] ?? recognition.unknown}</span>
            {client.pluginRevision > 0 && <span className="inline-tip">插件规则 r{client.pluginRevision}</span>}
          </div>
          <div className="row-wrap">
            <FeatureStatus name="汉化" status={
              client.localization === "available" && client.matchKind !== "verified" ? "checkOnApply" : client.localization
            } />
            <FeatureStatus name="配置插件" status={client.plugin} />
          </div>
          {client.message && <p className="compatibility-diagnostic">{maskSensitive(client.message, privacyMode)}</p>}
        </>
      ) : (
        <span className="inline-tip">{!scan ? "等待扫描" : detected ? "等待核验" : "未检测到客户端"}</span>
      )}
    </li>
  );
}

function PluginSwitch({ app, reason, disabled }: { app: ClientKey; reason?: string; disabled: boolean }) {
  const [enabled, remember] = useAutoInstallPlugin(toConnectionClient(app));
  const name = CLIENT_DISPLAY_NAMES[app];
  return (
    <div>
      <label className="compatibility-plugin-label">
        <ClientBrandLogo client={app} size={15} />
        {name}
        <input
          type="checkbox"
          role="switch"
          aria-label={`${name} 插件自动更新`}
          checked={enabled}
          disabled={disabled || Boolean(reason)}
          onChange={event => remember(event.currentTarget.checked)}
        />
      </label>
      {reason && <span className="inline-tip">{reason}</span>}
    </div>
  );
}

export function ClientCompatibilityPanel({ controller, scan, privacyMode, embedded }: Props) {
  const { flavor } = useFlavor();
  const { copy, copiedKey } = useCopyFeedback();
  const { report, pending, error, check, disabled } = controller;
  const warning = error || report?.warning;
  const expiry = report?.expiresAt && new Date(report.expiresAt);
  const managerUrl = report?.managerUrl;
  const card = embedded ? "compatibility-embedded" : "card card-compact";
  const pluginControls = CLIENT_ORDER.flatMap(app => {
    const plugin = resolveConfigPluginOption(toConnectionClient(app), scan, flavor, {});
    if (!plugin?.available) return [];
    const status = currentCompatibility(app, scan, report)?.plugin;
    const reason = !plugin.supported ? plugin.unsupportedReason ?? "当前安装方式暂不支持"
      : status === "blocked" || status === "unsupported" ? "当前版本暂不支持自动更新" : undefined;
    return [<PluginSwitch key={app} app={app} reason={reason} disabled={disabled} />];
  });
  return (
    <div className="compatibility-panel stack-sm" role="region" aria-label="客户端兼容性" aria-busy={pending}>
      <section className={card}>
        <div className="row-between">
          <h3 className="card-title"><ShieldIcon size={16} />客户端兼容性</h3>
          <button className="btn btn-sm" type="button" disabled={disabled} onClick={() => void check()}>
            <RefreshIcon size={13} />{pending ? "检查中…" : "重新检查"}
          </button>
        </div>
        <ul className="compatibility-list">
          {CLIENT_ORDER.map(app => (
            <ClientRow
              key={app}
              app={app}
              scan={scan}
              client={currentCompatibility(app, scan, report)}
              privacyMode={privacyMode}
            />
          ))}
        </ul>
        {warning && <p className="compatibility-warning" role="status">{maskSensitive(warning, privacyMode)}</p>}
        {!report && !pending && !error && disabled && (
          <p className="inline-tip m-0">请在桌面管理器完成扫描后检查版本兼容性。</p>
        )}
        {managerUrl && (
          <div className="row-wrap inline-tip">
            管理器更新地址 <span className="mono">{maskUrlOrPathField(managerUrl, privacyMode)}</span>
            {!privacyMode && (
              <button className="btn btn-sm" type="button" onClick={() => void copy(managerUrl, managerUrl)}>
                {copiedKey === managerUrl ? "已复制" : "复制更新地址"}
              </button>
            )}
          </div>
        )}
      </section>

      {pluginControls.length > 0 && (
        <section className={`${card} stack-xs`} aria-label="插件自动更新">
          <h3 className="card-title">插件自动更新</h3>
          <p className="inline-tip m-0">保存配置时安装缺少的插件，应用配置时检查并按需安装或更新。关闭后仍可手动更新。</p>
          <div className="compatibility-plugins">{pluginControls}</div>
        </section>
      )}

      {report && (
        <section className={`${card} stack-sm`}>
          <h3 className="card-title">恢复与同步</h3>
          <div className="stack-xs">
            <label className="checkbox-row">
              <input
                type="checkbox"
                disabled={disabled}
                checked={report.autoRestore}
                onChange={e => void check({ autoRestore: e.target.checked })}
              />
              客户端升级后自动恢复汉化和配置插件
            </label>
            <span className="inline-tip compatibility-setting-hint">
              对三个客户端生效。仅恢复先前启用的功能，客户端运行时会等待退出。
            </span>
          </div>
          <div className="row-between divider-top-tight">
            {report.configured ? (
              <>
                <div className="stack-xs">
                  <label className="checkbox-row">
                    <input
                      type="checkbox"
                      disabled={disabled}
                      checked={report.syncEnabled}
                      onChange={e => void check({ syncEnabled: e.target.checked })}
                    />
                    自动同步兼容规则、词库和安装包目录
                  </label>
                  <div className="row-wrap inline-tip compatibility-setting-hint">
                    <span>{report.revision ? `规则 r${report.revision}` : "使用内置规则"}</span>
                    {expiry && Number.isFinite(expiry.valueOf()) && (
                      <span>有效期至 {expiry.toLocaleString("zh-CN")}</span>
                    )}
                  </div>
                </div>
                <button className="btn btn-sm" type="button" disabled={disabled} onClick={() => void check({ forceSync: true })}>
                  立即同步
                </button>
              </>
            ) : <span className="inline-tip">当前发行版未配置远端同步，使用内置规则。</span>}
          </div>
        </section>
      )}
    </div>
  );
}
