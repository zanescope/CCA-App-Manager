import { useEffect, useState } from "react";
import { useFlavor } from "../../app/FlavorContext";
import { BusyButton } from "../../shared/BusyButton";
import {
  getCcSwitchDefaultStatus, getCcSwitchImportEnabled, isTauriRuntime, openCcSwitchDefaultApps,
} from "../../shared/ipc";

import { errorCodeOf } from "./operationError";

export const candidateConflict = "已有其他程序或副本使用此候选。请先在原副本撤销接管，再在这里设置默认应用。";

export const ccSwitchImportDisabled = "cca:cc-switch-import-disabled";

export function useCcSwitchAppName() {
  return useFlavor().flavor?.branding?.appName?.trim() || "CCA-App-Manager";
}

export function CcSwitchImportWarning() {
  const appName = useCcSwitchAppName();
  const [status, setStatus] = useState<"checking" | "missing" | "done">("checking");
  const [openError, setOpenError] = useState<string | null>(null);

  useEffect(() => {
    if (status === "done" || !isTauriRuntime()) return;
    let request = 0;

    function dismiss() {
      ++request;
      setStatus("done");
    }

    async function check() {
      const current = ++request;
      try {
        const enabled = await getCcSwitchImportEnabled();
        if (current !== request) return;
        const missing = enabled === true && (await getCcSwitchDefaultStatus()) === false;
        if (current !== request) return;
        setStatus(missing ? "missing" : "done");
      } catch {
        // A failed read cannot establish that the association changed.
        if (current === request && status === "checking") dismiss();
      }
    }

    // Recheck only while the startup warning is active. Opening Settings does
    // not tell us whether the user actually changed the default application.
    function resume() {
      if (document.visibilityState !== "hidden") void check();
    }
    if (status === "checking") {
      // Skip a mount already disposed by React's development-mode checks.
      queueMicrotask(() => { if (request === 0) void check(); });
    } else {
      window.addEventListener("focus", resume);
    }
    window.addEventListener(ccSwitchImportDisabled, dismiss);
    return () => {
      ++request;
      window.removeEventListener("focus", resume);
      window.removeEventListener(ccSwitchImportDisabled, dismiss);
    };
  }, [status]);

  if (status !== "missing") return null;

  async function resetDefault() {
    setOpenError(null);
    try {
      await openCcSwitchDefaultApps();
    } catch (cause) {
      setOpenError(errorCodeOf(cause) === "operation_busy" ? candidateConflict : "无法打开设置。请手动前往 Windows「默认应用」。");
    }
  }

  return (
    <div className="banner toast-item" data-level="warning" role="status">
      <div className="toast-row">
        <div className="toast-body">
          <strong>CC Switch 导入 · 接管已失效</strong>
          <div className="mt-xxs">
            {openError}
            {openError !== candidateConflict && <>在「链接类型」中搜 <code>CCSWITCH</code>（无空格），选择「{appName}」。链接可能含密钥。</>}
          </div>
          <div className="toast-actions mt-xs">
            <BusyButton type="button" className="btn btn-sm" busyKey="connections:ccSwitchImport" onAction={resetDefault}>
              重新设置
            </BusyButton>
          </div>
        </div>
        <button type="button" className="notice-dismiss" aria-label="关闭本次接管提醒" onClick={() => setStatus("done")}>
          ×
        </button>
      </div>
    </div>
  );
}
