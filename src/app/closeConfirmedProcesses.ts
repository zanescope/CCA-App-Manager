import { closeAppProcesses, invokeCommand } from "../shared/ipc";
import type { RunningProcessPrompt } from "../features/localization/RunningProcessDialog";

// Only the dialog's challenge lives here. The approved receipt returns
// directly to the matching retry and is never shared with another action.
const reviewed = new WeakMap<object, string>();
export function markReviewed(prompt: RunningProcessPrompt, ticket: string) {
  reviewed.set(prompt, ticket);
}

export function reviewRoot(prompt: RunningProcessPrompt) {
  if ((prompt.mode ?? "continue") !== "continue" || prompt.allowProcessReview === false) return null;
  if (prompt.connectionReview && !prompt.installRoot) return "";
  return prompt.installRoot || null;
}

// The backend signs a one-use ticket for the physical target. The caller must
// retain the original selection even when a newer scan changes the active copy.
export async function closeConfirmedProcesses(prompt: RunningProcessPrompt): Promise<string | undefined> {
  const ticket = reviewed.get(prompt);
  reviewed.delete(prompt);
  if (ticket) {
    const installRoot = reviewRoot(prompt);
    if (installRoot === null) throw new Error("进程确认范围已变化，请重新检查。");
    const receipt = await invokeCommand("review_linux_process_exit", { app: prompt.client, installRoot, ticket });
    return receipt || undefined;
  }
  await closeAppProcesses(prompt.client, prompt.installRoot);
  return undefined;
}
