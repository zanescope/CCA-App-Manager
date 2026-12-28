import { useState } from "react";
import { ClientConfirmation } from "./ClientConfirmation";

export function CodexLocaleRecovery({ installRoot, privacyMode, resolve }: {
  installRoot: string | null | undefined;
  privacyMode: boolean;
  resolve: (root: string) => Promise<void>;
}) {
  const [target, setTarget] = useState<string>();
  const [busy, setBusy] = useState(false);
  if (target && target !== installRoot) setTarget(undefined);
  if (!installRoot) return null;
  return <>
    <button type="button" className="btn btn-sm" disabled={busy}
      onClick={() => setTarget(installRoot)}>处理 Codex 语言设置冲突</button>
    {target && target === installRoot && <ClientConfirmation client="codex" busy={busy}
      title="保留当前语言设置？" lead="仅在手动核对语言设置后使用。"
      tip="将清除上次汉化保留的语言还原记录。当前配置与其他选项保持不变。"
      confirmLabel="已核对，保留当前设置" pendingLabel="正在处理…"
      onCancel={() => setTarget(undefined)} onConfirm={async () => {
        setBusy(true);
        try { await resolve(target); }
        finally { setTarget(undefined); setBusy(false); }
      }}>
      <p className="mono">{privacyMode ? "当前选中的 Codex 安装目录（已隐藏）" : target}</p>
    </ClientConfirmation>}
  </>;
}
