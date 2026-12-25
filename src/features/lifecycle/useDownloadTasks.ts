import { useEffect, useRef, useState } from "react";
import { catalogPartialBytes, type CatalogArtifactSummary } from "../../shared/ipc";
import { resolveFailure } from "../../shared/errorCopy";
import { SHA256_RE } from "./catalogSources";
import { clientKeyForAppId, type CatalogInstallMode } from "./clientUpdates";
import { downloadWithRoutes } from "./downloadWithRoutes";

export const TASKS_KEY = "cca.catalog.downloads.v1";
export type DownloadTask = Pick<CatalogArtifactSummary, "id" | "version" | "platform" | "sha256" | "sizeBytes"> & {
  mode?: CatalogInstallMode;
  installation?: string;
  node?: string;
  sourceId: string;
};
export type PausedTask = DownloadTask & { bytes?: number; unavailable?: boolean };

// A file can be shared, but each requested installation has its own lifecycle.
export function taskKey(task: Pick<DownloadTask, "id" | "platform" | "version" | "sha256">) {
  return JSON.stringify([task.id, task.platform, task.version, task.sha256.toLowerCase()]);
}

function valid(task: DownloadTask) {
  return task && typeof task === "object" && typeof task.sha256 === "string" && SHA256_RE.test(task.sha256) &&
    typeof task.id === "string" && clientKeyForAppId(task.id) &&
    typeof task.sourceId === "string" && typeof task.platform === "string" && typeof task.version === "string" &&
    Number.isSafeInteger(task.sizeBytes) && task.sizeBytes > 0 &&
    (!task.mode || ((task.mode === "portable" || task.mode === "system") && typeof task.installation === "string")) &&
    (task.node === undefined || typeof task.node === "string");
}

function readTasks(): DownloadTask[] {
  try {
    const data = JSON.parse(localStorage.getItem(TASKS_KEY) ?? "[]");
    if (!Array.isArray(data)) return [];
    const tasks = new Map<string, DownloadTask>();
    for (const task of data) {
      if (!valid(task)) continue;
      const { id, version, platform, sizeBytes, mode, installation, node, sourceId } = task;
      const sha256 = task.sha256.toLowerCase();
      tasks.set(taskKey(task), { id, version, platform, sha256, sizeBytes, mode, installation, node, sourceId });
    }
    return [...tasks.values()];
  } catch { return []; }
}

// Store only a fingerprint for a manually selected node. Never re-use a saved URL as an IPC argument.
export async function nodeKey(url: string) {
  const bytes = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(url));
  return Array.from(new Uint8Array(bytes), byte => byte.toString(16).padStart(2, "0")).join("");
}

export function useDownloadTasks(notify: (message: string) => void) {
  const [paused, setPaused] = useState<PausedTask[]>(readTasks);
  const running = useRef(new Set<string>());
  const records = useRef<DownloadTask[]>(paused);
  const files = useRef(new Map<string, Promise<void>>());
  function save(key: string, next?: DownloadTask) {
    const tasks = records.current.filter(task => taskKey(task) !== key);
    if (next) tasks.push(next);
    records.current = tasks;
    try {
      if (tasks.length) localStorage.setItem(TASKS_KEY, JSON.stringify(tasks));
      else localStorage.removeItem(TASKS_KEY);
    } catch { notify("无法保存下载任务，重启后可能需要重新选择版本。"); }
  }

  async function inspect(sha256: string) {
    const affected = records.current.filter(task => task.sha256 === sha256);
    if (!affected.length) return;
    let bytes: number | undefined;
    try { bytes = await catalogPartialBytes(sha256); } catch { /* locked or unavailable */ }
    const rows = affected.filter(task => records.current.includes(task) && !running.current.has(taskKey(task)));
    if (!rows.length) return;
    const keys = new Set(rows.map(taskKey));
    setPaused(previous => [...previous.filter(row => !keys.has(taskKey(row))),
      ...rows.map(task => ({ ...task, bytes, unavailable: bytes == null || bytes > task.sizeBytes }))]);
  }
  const initialized = useRef(false);
  useEffect(() => {
    if (initialized.current) return;
    initialized.current = true;
    new Set(records.current.map(task => task.sha256)).forEach(sha => void inspect(sha));
  }, []);

  async function discard(task: PausedTask) {
    const key = taskKey(task);
    if (running.current.has(key) || task.bytes == null) return;
    try {
      // Never delete another task's shared bytes.
      if (!records.current.some(row => row.sha256 === task.sha256 && taskKey(row) !== key)) {
        await catalogPartialBytes(task.sha256, task.bytes);
      }
      save(key);
      setPaused(previous => previous.filter(row => taskKey(row) !== key));
    } catch {
      notify("清除失败，已保留任务。请重新核对下载进度。");
      await refresh(task);
    }
  }

  async function refresh(task: DownloadTask) {
    await inspect(task.sha256);
  }

  async function track(
    intent: Pick<DownloadTask, "mode" | "installation" | "sourceId"> & { manualNode?: boolean },
    ...args: Parameters<typeof downloadWithRoutes>
  ) {
    const [entry, request, , , current] = args;
    const { id, version, platform, sizeBytes } = entry;
    if (!clientKeyForAppId(id)) return downloadWithRoutes(...args);
    const sha256 = entry.sha256.toLowerCase();
    const key = taskKey(entry);
    if (running.current.has(key)) return;
    const { manualNode, ...target } = intent;
    running.current.add(key);
    const previous = files.current.get(sha256);
    let release!: () => void;
    const slot = new Promise<void>(resolve => { release = resolve; });
    files.current.set(sha256, slot);
    try {
      if (previous) await previous;
      const node = manualNode && request.selectedSourceUrl ? await nodeKey(request.selectedSourceUrl) : undefined;
      if (!current()) return;
      save(key, { id, version, platform, sha256, sizeBytes, ...target, node });
      setPaused(rows => rows.filter(row => taskKey(row) !== key));
      const result = await downloadWithRoutes(...args);
      if (result) save(key);
      return result;
    } catch (error) {
      if (resolveFailure(error).code === "operation_cancelled") save(key);
      throw error;
    } finally {
      running.current.delete(key);
      if (files.current.get(sha256) === slot) {
        files.current.delete(sha256);
        await inspect(sha256);
      }
      release();
    }
  }

  return { paused, discard, refresh, track };
}
