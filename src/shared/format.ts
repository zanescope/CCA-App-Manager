/** Display normal drive and UNC paths even when Windows returns a verbatim path. */
export function cleanDisplayPath(raw: string): string;
export function cleanDisplayPath(raw: string | null): string | null;
export function cleanDisplayPath(raw: string | null): string | null {
  if (raw?.startsWith("\\\\?\\UNC\\")) return "\\\\" + raw.slice(8);
  if (raw?.startsWith("\\\\?\\")) return raw.slice(4);
  return raw;
}

export function formatBytes(bytes: number): string {
  if (bytes < 1024) return bytes + " B";
  if (bytes < 1024 ** 2) return (bytes / 1024).toFixed(1) + " KB";
  if (bytes < 1024 ** 3) return (bytes / 1024 ** 2).toFixed(2) + " MB";
  return (bytes / 1024 ** 3).toFixed(2) + " GB";
}

export function extractUrlHost(raw: string): string {
  try {
    return new URL(raw).host || raw;
  } catch {
    return raw;
  }
}
