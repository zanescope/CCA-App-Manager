import { closeAppProcesses, invokeCommand } from "../shared/ipc";
import type { RunningProcessPrompt } from "../features/localization/RunningProcessDialog";

const reviewed = new WeakMap<object, string>();
export function markReviewed(prompt: RunningProcessPrompt, ticket: string) {
  reviewed.set(prompt, ticket);
}

// The backend signs a one-use ticket for the physical target. The caller must
// retain the original selection even when a newer scan changes the active copy.
export function closeConfirmedProcesses(prompt: Pick<RunningProcessPrompt, "client" | "installRoot">) {
  const ticket = reviewed.get(prompt);
  reviewed.delete(prompt);
  if (ticket && prompt.installRoot) {
    return invokeCommand("review_linux_process_exit", {app:prompt.client,installRoot:prompt.installRoot,ticket});
  }
  return closeAppProcesses(prompt.client, prompt.installRoot);
}
