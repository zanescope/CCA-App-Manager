import { useCallback, useEffect, useRef, useState } from "react";
import { CcSwitchImportWarning } from "../features/connections/CcSwitchImportWarning";
import type { DownloadTaskActions } from "./RestoredDownload";
import { OperationProgressBar } from "./OperationProgressBar";
import type { StatusNoticeOptions } from "./useWorkbench";
import { CLIENT_DISPLAY_NAMES, type ClientKey } from "../features/localization/clientMetadata";
import type { RunningProcessPrompt } from "../features/localization/RunningProcessDialog";
import { useOptionalBusyStore } from "../shared/BusyButton";
import {
  extractRunningProcessNames,
  formatFailureBanner,
  inferClientFromProcessError,
  isBackgroundOnlyProcessError,
  parseStatusBanner,
} from "../shared/errorCopy";
import type { AllAppsScanReport } from "../shared/ipc";
import { closeConfirmedProcesses } from "./closeConfirmedProcesses";
import { maskSensitive } from "../shared/privacy";

export interface ToastCloseRequest {
  client: ClientKey;
  processes: string[];
  backgroundOnly: boolean;
  source: string;
  message: string;
}

export interface WorkbenchNoticeItem {
  source: string;
  message: string;
  privacyMessage?: string;
  level: "error" | "warning" | "info";
  persist?: boolean;
  allowProcessClose?: boolean;
}

interface ToastNotificationProps extends WorkbenchNoticeItem {
  privacyMode: boolean;
  extraSecrets: string[];
  onDismiss: (source: string, message: string) => void;
  onRequestCloseClient?: (request: ToastCloseRequest) => void;
}

function ToastNotification({
  source,
  message,
  privacyMessage,
  level,
  persist = false,
  privacyMode,
  extraSecrets,
  onDismiss,
  onRequestCloseClient,
}: ToastNotificationProps) {
  const [hovered, setHovered] = useState(false);
  const dismissRef = useRef(onDismiss);
  dismissRef.current = onDismiss;

  useEffect(() => {
    if (level !== "info" || persist || hovered) return;
    const timer = setTimeout(() => dismissRef.current(source, message), 5000);
    return () => clearTimeout(timer);
  }, [level, persist, hovered, source, message]);

  // Keep the original message as the dismissal identity across privacy changes.
  const parsedBanner = parseStatusBanner(privacyMode && privacyMessage ? privacyMessage : message);
  const inferredClient =
    parsedBanner.code === "process_running" ? inferClientFromProcessError(message) : null;
  return (
    <div
      className="banner toast-item"
      data-level={level}
      role={level === "error" ? "alert" : "status"}
      onMouseEnter={() => setHovered(true)}
      onMouseLeave={() => setHovered(false)}
    >
      <div className="toast-row">
        <div className="toast-body">
          <div>{maskSensitive(parsedBanner.primary, privacyMode, extraSecrets)}</div>
          {inferredClient && onRequestCloseClient && (
            <div className="toast-actions mt-xs">
              <button
                type="button"
                className="btn btn-sm"
                onClick={() =>
                  onRequestCloseClient({
                    client: inferredClient,
                    processes: extractRunningProcessNames(message),
                    backgroundOnly: isBackgroundOnlyProcessError(message),
                    source,
                    message,
                  })
                }
              >
                关闭 {CLIENT_DISPLAY_NAMES[inferredClient]}
              </button>
            </div>
          )}
          {parsedBanner.detail && (
            <details className="mt-xs">
              <summary style={{ cursor: "pointer", fontSize: 12 }}>查看技术详情</summary>
              <div className="mono mt-xxs">
                {maskSensitive(parsedBanner.detail, privacyMode, extraSecrets)}
              </div>
            </details>
          )}
        </div>
        <button
          type="button"
          className="notice-dismiss"
          onClick={() => dismissRef.current(source, message)}
          aria-label="关闭通知"
        >
          ×
        </button>
      </div>
    </div>
  );
}

export function ToastStack({
  downloads,
  notifications,
  privacyMode,
  extraSecrets,
  onDismiss,
  onRequestCloseClient,
}: {
  downloads?: DownloadTaskActions;
  notifications: WorkbenchNoticeItem[];
  privacyMode: boolean;
  extraSecrets: string[];
  onDismiss: (source: string, message: string) => void;
  onRequestCloseClient: (request: ToastCloseRequest) => void;
}) {
  return (
    <div className="toast-stack" aria-label="系统通知" aria-live="polite">
      <CcSwitchImportWarning />
      <OperationProgressBar downloads={downloads} />
      {notifications.length > 2 && (
        <div className="toast-clear-row">
          <button
            type="button"
            className="btn btn-sm"
            onClick={() => {
              for (const item of notifications) {
                onDismiss(item.source, item.message);
              }
            }}
          >
            清除全部通知（{notifications.length}）
          </button>
        </div>
      )}
      {notifications.map(({ source, message, level, persist, privacyMessage, allowProcessClose }) => (
        <ToastNotification
          key={`${source}:${message}`}
          source={source}
          message={message}
          privacyMessage={privacyMessage}
          level={level}
          persist={persist}
          privacyMode={privacyMode}
          extraSecrets={extraSecrets}
          onDismiss={onDismiss}
          onRequestCloseClient={allowProcessClose === false ? undefined : onRequestCloseClient}
        />
      ))}
    </div>
  );
}

export function useToastProcessClose(deps: {
  scan: AllAppsScanReport | null;
  dismissNotice: (source: string, message: string) => void;
  publishNotice: (source: string, message: string, options?: StatusNoticeOptions) => void;
  refreshAuditLogs?: () => Promise<void>;
}) {
  const { scan, dismissNotice, publishNotice, refreshAuditLogs } = deps;
  const busyStore = useOptionalBusyStore();
  const [toastCloseState, setToastCloseState] = useState<{
    prompt: RunningProcessPrompt;
    source: string;
    message: string;
  } | null>(null);
  const toastCloseRef = useRef(toastCloseState);
  toastCloseRef.current = toastCloseState;

  const handleRequestToastClose = useCallback(
    (req: ToastCloseRequest) => {
      const installRoot = scan?.[req.client]?.installRoot ?? null;
      setToastCloseState({
        source: req.source,
        message: req.message,
        prompt: {
          client: req.client,
          clientName: CLIENT_DISPLAY_NAMES[req.client],
          installRoot,
          processes: req.processes,
          backgroundOnly: req.backgroundOnly,
          mode: "close-only",
          closing: false,
        },
      });
    },
    [scan],
  );

  const handleCancelToastClose = useCallback(() => {
    if (toastCloseRef.current?.prompt.closing) return;
    setToastCloseState(null);
  }, []);

  const handleConfirmToastClose = useCallback(async () => {
    const current = toastCloseRef.current;
    if (!current || current.prompt.closing) return;
    // Close the modal immediately so the user can operate other tabs/clients
    // while the target client exits in the background.
    toastCloseRef.current = null;
    setToastCloseState(null);
    dismissNotice(current.source, current.message);
    const runClose = async () => {
      try {
        await closeConfirmedProcesses(current.prompt);
        publishNotice(
          "process-close",
          `已关闭 ${current.prompt.clientName}，现在可以重试刚才的操作。`,
          { scope: current.prompt.client },
        );
        if (refreshAuditLogs) {
          void refreshAuditLogs();
        }
      } catch (err) {
        publishNotice(
          "process-close",
          formatFailureBanner(`关闭 ${current.prompt.clientName} 失败`, err),
          { scope: current.prompt.client },
        );
      }
    };
    if (busyStore) {
      await busyStore.run(`close-app:${current.prompt.client}`, runClose);
    } else {
      await runClose();
    }
  }, [busyStore, dismissNotice, publishNotice, refreshAuditLogs]);

  return {
    toastClosePrompt: toastCloseState?.prompt ?? null,
    handleRequestToastClose,
    handleCancelToastClose,
    handleConfirmToastClose,
  };
}
