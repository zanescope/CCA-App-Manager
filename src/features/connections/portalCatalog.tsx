import type { ReactNode } from "react";
import type { AllAppsScanReport, ClientPortal, PortalAction, PortalClient } from "../../shared/ipc";
import { isMacOs } from "../localization/clientMetadata";
import { PORTAL_CLIENT_NAMES } from "./clientIdentity";

export const CODEX_SETUP_OPTION = "codex-native-sidebar";

export const PORTAL_CLIENTS = {
  codex: {
    name: PORTAL_CLIENT_NAMES.codex,
    install: (
      <>
        解压后进入保留目录，运行 <code>codex plugin marketplace add .</code>，然后从 Codex 插件目录选择该本地市场中的插件并安装。
      </>
    ),
  },
  claude: {
    name: PORTAL_CLIENT_NAMES.claude,
    install:
      "在 Claude 的「设置 → 桌面应用 → 扩展旁的管理 → 高级设置 → 安装扩展」中选择下载的 .mcpb 文件。旧版从「设置 → 扩展」进入高级设置。安装后，可从聊天的提示词列表打开入口。",
  },
  antigravity: {
    name: PORTAL_CLIENT_NAMES.antigravity,
    install: (
      <>
        将解压后的插件文件夹放入 <code>~/.gemini/config/plugins/</code>，然后在 App 的「自定义 → 已安装」打开插件详情。Windows 可在资源管理器地址栏输入{" "}
        <code>%USERPROFILE%\.gemini\config\plugins</code>。
      </>
    ),
  },
} satisfies Record<PortalClient, { name: string; install: ReactNode }>;

export const HOST_ENTRIES: Record<PortalClient, { name: string; install: string }> = {
  codex: {
    name: "Codex 全局侧栏",
    install:
      "准备好 Node.js，解压并添加本地插件市场。安装侧栏插件后，在支持全局入口的 Codex 中打开。移除时卸载该插件并移除其本地市场。",
  },
  claude: {
    name: "Claude 侧栏连接器",
    install:
      "解压并按包内说明将连接器部署到自己的 HTTPS 服务。在已开通统一体验与侧栏入口的 Claude 账户中添加远程连接器，从 Artifacts 固定到侧栏。移除时取消固定并断开连接器。",
  },
  antigravity: {
    name: "Antigravity IDE 右侧状态栏",
    install:
      "在 Antigravity IDE 的扩展视图选择「从 VSIX 安装」。启用后在右侧状态栏打开入口，可在扩展视图禁用或卸载。",
  },
};

export const CLAUDE_ACCOUNT_ENTRY = {
  name: "Claude 账户面板",
  install:
    "使用 Claude Desktop 标准版时，从左侧打开「Plugins → Add → Add custom connector」，粘贴地址并按提示授权。之后可从 Artifacts 打开账户面板，支持固定的账户可将面板固定到侧栏。",
};

export function macServicesEntry(displayName: string) {
  return {
    name: "macOS「服务」菜单",
    install: `解压 ZIP，将 .workflow 放入 Mac 的 ~/Library/Services。在目标客户端的「服务」菜单中选择「${displayName} · 预览切回官方」。请在管理器核对预览，确认后才会切换。移除此工作流即可卸载。需要匹配发行版已注册 cca://。`,
  };
}

export function availableAction(action: PortalAction, client: PortalClient): boolean {
  return (
    action.id !== "homepage" &&
    (action.kind === "open_url" || (action.kind === "manager_deep_link" && client !== "antigravity"))
  );
}

export function availablePortalClients(portal?: ClientPortal | null): PortalClient[] {
  return (Object.keys(PORTAL_CLIENTS) as PortalClient[]).filter(
    (client) =>
      portal?.clients[client] &&
      ((client === "antigravity" && Boolean(portal.antigravityAppMcpUrl)) ||
        portal.actions.some((action) => availableAction(action, client))),
  );
}

export function computePortalNotices(
  portal: ClientPortal,
  activeClient: PortalClient,
  scan: AllAppsScanReport | null,
  menuAvailable: boolean,
): string[] {
  const notices: string[] = [];
  const requested = portal.requestedHostPlacements ?? [];
  const isWindowsHost = scan?.os === "windows";
  if (isMacOs(scan?.os)) {
    if (activeClient !== "antigravity") {
      notices.push("macOS 会在对应发行版的管理器主窗口打开账户状态或线路预览。切换前需要在管理器确认。");
      if (menuAvailable) notices.push("可导出 macOS 服务。");
    }
  } else if (!isWindowsHost) {
    if (menuAvailable) {
      notices.push("可导出 macOS 服务。");
      if (activeClient === "codex" && portal.codexInProcessSidebar) {
        notices.push("在受支持的 Windows 便携副本安装原侧栏后，可从「视图」打开账户与线路。");
      } else if (activeClient === "claude") {
        notices.push("Windows 原生应用菜单尚未接入。");
      }
    }
    if (activeClient === "claude" && requested.includes("claudeTray")) {
      notices.push("Claude 现有系统托盘尚未接入。");
    }
    if (activeClient === "antigravity" && requested.includes("antigravityDesktopStatusBar")) {
      notices.push("独立 Antigravity Desktop 的状态栏尚未接入。");
    }
  }
  return notices;
}
