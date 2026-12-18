import { flavorId as defaultFlavorId } from "../../compatibility/policy.json";
import type { BuildFlavor } from "./ipc";

// Keep the signed channel identity separate from branding and UI labels.
export function isCustomBuild(flavor: BuildFlavor | null | undefined): boolean {
  const id = flavor?.flavorId?.toLowerCase();
  return Boolean(id && id !== defaultFlavorId.toLowerCase());
}

export function clientPortalForBuild(flavor: BuildFlavor | null | undefined) {
  return isCustomBuild(flavor) ? flavor?.clientPortal ?? null : null;
}
