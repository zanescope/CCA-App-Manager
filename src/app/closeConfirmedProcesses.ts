import { closeAppProcesses } from "../shared/ipc";
import type { RunningProcessPrompt } from "../features/localization/RunningProcessDialog";

// The backend signs a one-use ticket for the physical target. The caller must
// retain the original selection even when a newer scan changes the active copy.
export function closeConfirmedProcesses(prompt: Pick<RunningProcessPrompt, "client" | "installRoot">) {
  return closeAppProcesses(prompt.client, prompt.installRoot);
}
