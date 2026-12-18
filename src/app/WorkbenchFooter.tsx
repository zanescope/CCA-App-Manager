import { useState } from "react";
import { BusyButton } from "../shared/BusyButton";
import { openBrandSupportLink, type Branding } from "../shared/ipc";

export function WorkbenchFooter({ branding }: { branding: Branding }) {
  const [failed, setFailed] = useState(false);
  if (!branding.footerText && !branding.supportLinks.length) return null;

  async function open(id: string) {
    setFailed(false);
    try { await openBrandSupportLink(id); }
    catch { setFailed(true); }
  }
  return (
    <footer className="brand-footer">
      <div className="brand-footer-inner">
        {branding.footerText && <p>{branding.footerText}</p>}
        {branding.supportLinks.length > 0 && (
          <nav className="brand-support" aria-label="支持链接">
            {branding.supportLinks.map((link) => (
              <BusyButton
                key={link.id}
                className="brand-footer-link"
                busyKey="support-link"
                onAction={() => open(link.id)}
              >
                {link.label}
              </BusyButton>
            ))}
          </nav>
        )}
      </div>
      {failed && (
        <div className="brand-footer-inner">
          <p role="alert">未能打开支持链接，请重试。</p>
        </div>
      )}
    </footer>
  );
}
