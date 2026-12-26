import { useEffect, useId, useRef } from "react";
import { ModalDialog } from "../../ui/ModalDialog";
import { usePackUpdateForm, type PackUpdateProps } from "./PackUpdateForm";
import { CLIENT_DISPLAY_NAMES, type ClientKey } from "./clientMetadata";
import { groupPackVersions, packSourceLabel } from "./packVersions";
import type { LocalizationController } from "./useLocalization";

export interface PackUpdaterDialogProps extends Omit<PackUpdateProps, "actions"> {
  open: boolean;
  client: ClientKey;
  isLocalized: boolean;
  actions: Pick<
    LocalizationController,
    "activePacks" | "handleRefreshActivePacks" | "handleSyncRemotePacks" | "handleClearOverridePacks"
    | "packLocales" | "selectPackLocale"
  >;
  onClose: () => void;
}

export function PackUpdaterDialog({
  open,
  client,
  isLocalized,
  privacyMode,
  activeSource,
  autoRoute,
  allSources,
  actions,
  onClose,
}: PackUpdaterDialogProps) {
  const descId = useId();
  const { activePacks, handleRefreshActivePacks } = actions;
  const form = usePackUpdateForm({ privacyMode, activeSource, autoRoute, allSources, actions }, "dialog");
  const refreshRef = useRef(handleRefreshActivePacks);
  refreshRef.current = handleRefreshActivePacks;

  useEffect(() => {
    if (open) void refreshRef.current();
  }, [open]);

  if (!open) return null;

  const clientName = CLIENT_DISPLAY_NAMES[client];
  const clientPacks = (activePacks ?? []).filter((p) => p.app.toLowerCase() === client);

  return (
    <ModalDialog title="更新中文词库" className="pack-updater-dialog"
      badge={form.badge} descriptionId={descId} bodyId={descId} splitActions onClose={onClose}
      actions={<>
        {form.clear}
        <div className="modal-actions-end">
          <button type="button" className="btn" onClick={onClose}>关闭</button>
          {form.sync}
        </div>
      </>}
    >
          <div className="modal-process-box">
            <span className="modal-process-label">{clientName} 当前词库</span>
            {clientPacks.length > 1 && (
              <label className="stack-sm">
                下次汉化语言（本次运行有效）
                <select
                  aria-label="下次汉化语言"
                  value={actions.packLocales[client]}
                  onChange={(event) => {
                    const pack = clientPacks.find((p) => p.locale === event.target.value);
                    if (pack) actions.selectPackLocale(client, pack.locale);
                  }}
                >
                  {clientPacks.map(({ locale }) => (
                    <option key={locale} value={locale}>
                      {{ "zh-CN": "简体中文", "zh-TW": "繁體中文（台灣）", "zh-HK": "繁體中文（香港）" }[locale]}
                    </option>
                  ))}
                </select>
              </label>
            )}
            {clientPacks.length > 0 ? (
              <div className="pack-dialog-summary">
                {groupPackVersions(clientPacks).map((p) => (
                  <span key={p.key}>
                    v{p.packVersion} · {p.locales} · {packSourceLabel(p.sourceKind, "内置离线")}
                  </span>
                ))}
              </div>
            ) : (
              <span>正在读取当前词库版本…</span>
            )}
          </div>

          {form.fields}
          <p className="inline-tip m-0">
            {isLocalized
              ? "下载校验完成后，点击「··· → 重新汉化」即可应用新词库。"
              : "默认同步本仓库远端最新词库并逐一校验 SHA-256，更新后直接点击「一键汉化」生效。"}
          </p>
    </ModalDialog>
  );
}
