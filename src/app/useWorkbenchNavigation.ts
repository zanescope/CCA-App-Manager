import { useCallback, useLayoutEffect, useRef, useState } from "react";
import type { AdvancedSectionKey } from "../features/advanced/AdvancedToolsPage";
import { availablePortalClients } from "../features/connections/ClientPortalPage";
import { toTargetApp } from "../features/connections/clientIdentity";
import type { ClientKey } from "../features/localization/clientMetadata";
import type { SidebarClientSubTab } from "../features/localization/SidebarAppManagementPage";
import type { clientPortalForBuild } from "../shared/buildFlavor";
import type { PendingConnectionImport, PortalClient } from "../shared/ipc";
import type { LayoutMode } from "../ui/usePreferences";
import { useConnectionImport } from "./useConnectionImport";
import type { SidebarTabKey, TabKey } from "./WorkbenchNavigation";

export function useWorkbenchNavigation(deps: {
  layout: LayoutMode;
  changeLayout: (next: LayoutMode) => void;
  deepCleanApp: ClientKey;
  portal: ReturnType<typeof clientPortalForBuild>;
  portalClients: PortalClient[];
  flavorReady: boolean;
}) {
  const { layout, changeLayout, deepCleanApp, portal, portalClients, flavorReady } = deps;
  const [tab, setTab] = useState<TabKey>("start");
  const [sidebarTab, setSidebarTab] = useState<SidebarTabKey>("localize");
  const [advancedMounted, setAdvancedMounted] = useState(false);
  const [sidebarVerifyMounted, setSidebarVerifyMounted] = useState(false);
  const [selectedClient, setSelectedClient] = useState<ClientKey | null>(null);
  const [focusCodexSetup, setFocusCodexSetup] = useState(false);
  const [requestedSidebarSubTab, setRequestedSidebarSubTab] =
    useState<SidebarClientSubTab | null>(null);
  const [activeSidebarSubTab, setActiveSidebarSubTab] = useState<SidebarClientSubTab | null>(null);
  const [advancedSection, setAdvancedSection] = useState<AdvancedSectionKey>("verify");
  const [portalEntry, setPortalEntry] = useState<{ id: string; client: PortalClient } | null>(null);
  const scrollRef = useRef<HTMLElement>(null);

  useLayoutEffect(() => {
    if (scrollRef.current) {
      scrollRef.current.scrollTop = 0;
    }
  }, [layout, tab, sidebarTab]);

  const handleFocusCodexHandled = useCallback(() => setFocusCodexSetup(false), []);
  const handleRequestedSubTabHandled = useCallback(() => setRequestedSidebarSubTab(null), []);

  const openConnections = useCallback((request?: PendingConnectionImport) => {
    setPortalEntry(null);
    setTab("start");
    setSidebarTab("connect");
    if (request?.client) setSelectedClient(toTargetApp(request.client));
  }, []);

  const openPortal = useCallback(
    (request: PendingConnectionImport) => {
      const client =
        request.client === "codex"
          ? "codex"
          : request.client === "claude-desktop"
            ? "claude"
            : null;
      if (client && portal?.statusEnabled && availablePortalClients(portal).includes(client)) {
        setPortalEntry({ id: request.id, client });
        setAdvancedMounted(true);
        setAdvancedSection("portal");
        setTab("advanced");
        setSidebarTab("portal");
      }
    },
    [portal],
  );

  const connectionImport = useConnectionImport(openConnections, flavorReady ? openPortal : null);

  const navigate = useCallback(
    (next: TabKey, focusCodex = false) => {
      if (
        connectionImport.pending &&
        (next !== "start" || connectionImport.pending.kind === "portalStatus")
      ) {
        connectionImport.dismiss(connectionImport.pending.id);
      }
      if (next !== "portal" && next !== "advanced") setPortalEntry(null);
      if (focusCodex) setSelectedClient("codex");
      setFocusCodexSetup(focusCodex);
      if (next === "portal") {
        setAdvancedMounted(true);
        setAdvancedSection("portal");
        setTab("advanced");
        return;
      }
      if (next === "advanced") setAdvancedMounted(true);
      setTab(next);
    },
    [connectionImport],
  );

  const navigateSidebar = useCallback(
    (next: SidebarTabKey, focusCodex = false) => {
      if (
        connectionImport.pending &&
        (next !== "connect" || connectionImport.pending.kind === "portalStatus")
      ) {
        connectionImport.dismiss(connectionImport.pending.id);
      }
      if (next !== "portal") setPortalEntry(null);
      if (next === "verify") setSidebarVerifyMounted(true);
      if (focusCodex) setSelectedClient("codex");
      setFocusCodexSetup(focusCodex);
      setSidebarTab(next);
    },
    [connectionImport],
  );

  const handleSelectSidebarTab = useCallback(
    (next: SidebarTabKey) => navigateSidebar(next),
    [navigateSidebar],
  );

  const handleToggleLayout = useCallback(() => {
    if (layout === "dock") {
      if (connectionImport.pending && connectionImport.pending.kind !== "portalStatus") {
        setSidebarTab("connect");
      } else if (tab === "advanced") {
        if (advancedSection === "portal" && portalClients.length > 0) {
          setSidebarTab("portal");
        } else if (advancedSection === "logs") {
          setSidebarTab("audit");
        } else if (advancedSection === "updates") {
          setSidebarTab("updates");
        } else if (advancedSection === "compatibility") {
          setRequestedSidebarSubTab("compatibility");
          setSidebarTab("localize");
        } else {
          setSidebarVerifyMounted(true);
          setSidebarTab("verify");
        }
      } else if (tab === "clean") {
        // The dock's cleanup target is independent of the start page selection.
        setSelectedClient(deepCleanApp);
        setRequestedSidebarSubTab("clean");
        setSidebarTab("localize");
      } else {
        setSidebarTab("localize");
      }
      changeLayout("sidebar");
      return;
    }

    if (sidebarTab === "portal" && portalClients.length > 0) {
      setAdvancedMounted(true);
      setAdvancedSection("portal");
      setTab("advanced");
    } else if (sidebarTab === "updates") {
      setAdvancedMounted(true);
      setAdvancedSection("updates");
      setTab("advanced");
    } else if (sidebarTab === "verify" || sidebarTab === "audit") {
      setAdvancedMounted(true);
      setAdvancedSection(sidebarTab === "audit" ? "logs" : "verify");
      setTab("advanced");
    } else if (sidebarTab === "localize" && activeSidebarSubTab === "compatibility") {
      setAdvancedMounted(true);
      setAdvancedSection("compatibility");
      setTab("advanced");
    } else if (sidebarTab === "localize" && activeSidebarSubTab === "clean") {
      setTab("clean");
    } else {
      setTab("start");
    }
    changeLayout("dock");
  }, [activeSidebarSubTab, advancedSection, changeLayout, connectionImport.pending,
    deepCleanApp, layout, portalClients.length, sidebarTab, tab]);

  const handleSelectClient = useCallback(
    (next: ClientKey) => {
      if (connectionImport.pending && connectionImport.pending.kind !== "portalStatus") {
        if (!connectionImport.pending.client || next !== toTargetApp(connectionImport.pending.client)) {
          connectionImport.dismiss(connectionImport.pending.id);
        }
      }
      setSelectedClient(next);
    },
    [connectionImport],
  );

  return {
    tab,
    sidebarTab,
    advancedMounted,
    sidebarVerifyMounted,
    selectedClient,
    setSelectedClient,
    focusCodexSetup,
    requestedSidebarSubTab,
    setActiveSidebarSubTab,
    advancedSection,
    setAdvancedSection,
    portalEntry,
    scrollRef,
    connectionImport,
    navigate,
    navigateSidebar,
    handleSelectSidebarTab,
    handleToggleLayout,
    handleSelectClient,
    handleFocusCodexHandled,
    handleRequestedSubTabHandled,
  };
}
