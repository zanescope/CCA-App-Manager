import { useEffect, useState } from "react";
import { invokeCommand } from "../../shared/ipc";
import { formatFailureBanner } from "../../shared/errorCopy";

export function LinuxVaultSettings() {
  const [mode, setMode] = useState("");
  const [pending, setPending] = useState(false);
  const [consent, setConsent] = useState(false);
  const [message, setMessage] = useState("");
  useEffect(() => {
    let live = true;
    void invokeCommand("configure_linux_vault", { action: "status" })
      .then(value => { if (live) setMode(value); }, error => {
        if (live) setMessage(formatFailureBanner("无法检查凭据库", error));
      });
    return () => { live = false; };
  }, []);
  async function run(action: "unlock" | "enableLocal") {
    if (pending || (action === "enableLocal" && !consent)) return;
    setPending(true);
    try {
      setMode(await invokeCommand("configure_linux_vault", { action }));
      setMessage("请回到连接管理重新检查状态。");
    } catch (error) {
      setMessage(formatFailureBanner("凭据库操作失败", error));
    } finally { setPending(false); }
  }
  return <section className="card card-compact stack-sm" aria-label="Linux 凭据库">
    <h3 className="card-title">Linux 凭据库</h3>
    {mode === "local" ? <p>已启用本机加密凭据库。仅限当前账户读取。</p> : <>
      <button type="button" className="btn" disabled={pending} onClick={() => void run("unlock")}>解锁系统钥匙串</button>
      <p>没有持久系统钥匙串时，可在当前账户的数据目录保存加密凭据。密钥和密文权限均为 0600。同一账户下的程序仍可能读取。不会自动迁移系统钥匙串里的记录。</p>
      <label><input type="checkbox" checked={consent} disabled={pending} onChange={e => setConsent(e.target.checked)} />我确认在本机启用加密凭据库</label>
      <button type="button" className="btn" disabled={!consent || pending} onClick={() => void run("enableLocal")}>启用本机加密凭据库</button>
    </>}
    {message && <p role="status">{message}</p>}
  </section>;
}
