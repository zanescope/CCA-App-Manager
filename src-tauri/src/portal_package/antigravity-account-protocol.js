// SPDX-License-Identifier: AGPL-3.0-only

const accountMetaKey = "org.cca-app-manager/account";
const panelMimeType = "text/html;profile=mcp-app";

function accountDisplay(snapshot, showBalance) {
  const status = snapshot?.keyStatus;
  const keyStatus = status === "valid" || status === "invalid" ? status : "unverified";
  const display = { keyStatus };
  if (showBalance !== true || keyStatus !== "valid") return display;

  const { amount, currency } = snapshot.balance ?? {};
  if (typeof amount === "string" && /^-?\d+(?:\.\d+)?$/.test(amount) &&
      typeof currency === "string" && /^[A-Z]{3}$/.test(currency)) {
    display.balance = { amount, currency };
  }
  return display;
}

// Use the initialized client's capabilities and a provider-authorized account reader.
export async function antigravityAccountResult(args, clientCapabilities, readAuthorizedSnapshot) {
  const result = { content: [{ type: "text", text: "请在 Antigravity App 的账户面板查看状态。" }] };
  const extensions = clientCapabilities?.extensions;
  const mimeTypes = extensions?.["io.modelcontextprotocol/ui"]?.mimeTypes;
  const entrypoints = extensions?.["com.google.antigravity/ui"]?.entrypoints;
  const showBalance = args?.showBalance;
  if (!Array.isArray(mimeTypes) || !mimeTypes.includes(panelMimeType) ||
      !Array.isArray(entrypoints) || !entrypoints.some(type => type === "global" || type === "aux_pane") ||
      args?.action !== "snapshot" || typeof showBalance !== "boolean") {
    return result;
  }

  let display;
  try {
    const snapshot = await readAuthorizedSnapshot({ showBalance });
    display = accountDisplay(snapshot, showBalance);
  } catch {
    display = { keyStatus: "unverified" };
  }
  return { ...result, _meta: { [accountMetaKey]: display } };
}

export function readAntigravityAccountDisplay(result, showBalance = false) {
  const snapshot = result?.isError ? undefined : result?._meta?.[accountMetaKey];
  return accountDisplay(snapshot, showBalance);
}
