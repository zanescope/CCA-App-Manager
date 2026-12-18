import { useEffect, useId, useRef } from "react";
import { ClientBrandLogo } from "../../ui/Icons";
import { handleTabListKeyDown } from "../../ui/tabNavigation";
import { CLIENT_DISPLAY_NAMES, CLIENT_ORDER, firstDetectedClient } from "../localization/clientMetadata";
import type { LocalizationPageProps } from "../localization/LocalizationPage";
import { ClientConnections } from "./ClientConnections";

type Props = LocalizationPageProps & Required<Pick<LocalizationPageProps, "onSelectClient">>;

export function SidebarConnectionsView({
  selectedClient, onSelectClient, focusCodex, onFocusCodexHandled, ...connections
}: Props) {
  const uid = useId();
  const codexPluginControl = useRef<HTMLSpanElement>(null);
  const codexTab = useRef<HTMLButtonElement>(null);
  const current = selectedClient ?? firstDetectedClient(connections.scan);

  useEffect(() => {
    if (!focusCodex || current !== "codex") return;
    const control = codexPluginControl.current;
    (control?.querySelector<HTMLInputElement>("input:enabled") ?? control ?? codexTab.current)?.focus();
    onFocusCodexHandled?.();
  }, [focusCodex, current, onFocusCodexHandled]);

  return (
    <section className="card card-compact sidebar-connections" aria-label="接口配置">
      <div
        className="segmented-well client-well"
        role="tablist"
        aria-label="选择客户端"
        onKeyDown={event => handleTabListKeyDown(event, CLIENT_ORDER, current, next => {
          onSelectClient(next);
          document.getElementById(`${uid}-${next}`)?.focus();
        })}
      >
        {CLIENT_ORDER.map(id => (
          <button
            key={id}
            ref={id === "codex" ? codexTab : undefined}
            id={`${uid}-${id}`}
            type="button"
            role="tab"
            data-client-switch={id}
            className={`seg-tab${current === id ? " active" : ""}`}
            aria-selected={current === id}
            aria-controls={`${uid}-panel`}
            tabIndex={current === id ? 0 : -1}
            onClick={() => onSelectClient(id)}
          >
            <span className="client-logo-glyph" aria-hidden="true"><ClientBrandLogo client={id} size={15} /></span>
            <span>{CLIENT_DISPLAY_NAMES[id]}</span>
          </button>
        ))}
      </div>
      <div role="tabpanel" id={`${uid}-panel`} aria-labelledby={`${uid}-${current}`}>
        <ClientConnections {...connections} client={current} codexPluginControl={codexPluginControl} />
      </div>
    </section>
  );
}
