// Checked by tsc: serde's omitted versus nullable properties and Tauri JSON numbers.
import type { ActiveOperationSnapshot, ErrorCode, IpcCommands, IpcError, OperationProgress, QuitPolicy } from "./generated";

type Assert<T extends true> = T;
type Equal<A, B> = (<T>() => T extends A ? 1 : 2) extends (<T>() => T extends B ? 1 : 2) ? true : false;
type OptionalKey<T, K extends keyof T> = {} extends Pick<T, K> ? true : false;
type Block = Extract<QuitPolicy, { decision: "block" }>;
type PlanInput = IpcCommands["execute_uninstall_plan"]["args"]["expectedPlan"];
type PlanOutput = IpcCommands["preview_uninstall_plan"]["result"];
type ReviewedCommand = {
  [K in keyof IpcCommands]: Extract<keyof IpcCommands[K]["args"], "processReview"> extends never ? never : K;
}[keyof IpcCommands];
type ReviewInput = { processReview?: string | null };
type ReviewShapes = { [K in ReviewedCommand]: Pick<IpcCommands[K]["args"], "processReview"> };

export type WireShape = [
  Assert<Equal<keyof NonNullable<IpcCommands["get_pending_connection_import"]["result"]>, "id" | "client" | "kind" | "providerHost" | "hasApiKey" | "previewOnOpen">>,
  Assert<OptionalKey<NonNullable<IpcCommands["get_pending_connection_import"]["result"]>, "hasApiKey">>,
  Assert<Equal<IpcCommands["save_pending_connection_profile"]["args"], { importId: string; keyName?: string | null }>>,
  Assert<Equal<IpcCommands["save_pending_connection_profile"]["result"], string>>,
  Assert<OptionalKey<NonNullable<IpcCommands["get_pending_connection_import"]["result"]>, "previewOnOpen">>,
  Assert<Equal<keyof IpcCommands["preview_connection_import"]["args"], "importId" | "apiKey">>,
  Assert<OptionalKey<IpcCommands["preview_connection_import"]["args"], "apiKey">>,
  Assert<Equal<IpcCommands["preview_connection_import"]["result"], IpcCommands["preview_connection_switch"]["result"]>>,
  Assert<Equal<keyof IpcCommands["discard_connection_import"]["args"], "importId">>,
  Assert<Equal<keyof IpcCommands["preview_connection_switch"]["args"], "client" | "selection">>,
  Assert<Equal<keyof IpcCommands["verify_connection_preview"]["args"], "client" | "confirmation">>,
  Assert<Equal<keyof IpcCommands["confirm_connection_switch"]["args"], "client" | "confirmation" | "processReview">>,
  Assert<Equal<ReviewedCommand, "create_asar_backup" | "accept_unverified_version" | "disable_client_language" |
    "localize_antigravity" | "restore_antigravity_localization" | "execute_uninstall_plan" | "execute_deep_clean" |
    "launch_verified_installer" | "confirm_connection_switch" | "recover_connection_switch">>,
  Assert<Equal<ReviewShapes, Record<ReviewedCommand, ReviewInput>>>,
  Assert<Equal<keyof IpcCommands["recover_connection_switch"]["args"], "client" | "processReview">>,
  Assert<Equal<IpcCommands["get_connection_status"]["result"]["canReturnOfficial"], boolean>>,
  Assert<OptionalKey<PlanInput, "filesAlreadyDeleted">>,
  Assert<OptionalKey<PlanInput, "effectiveSelection">>,
  Assert<OptionalKey<PlanInput, "resumingInterruptedTx">>,
  Assert<Equal<OptionalKey<PlanOutput, "filesAlreadyDeleted">, false>>,
  Assert<Equal<OptionalKey<PlanOutput, "effectiveSelection">, false>>,
  Assert<Equal<OptionalKey<PlanOutput, "resumingInterruptedTx">, false>>,
  Assert<Equal<OptionalKey<NonNullable<PlanInput["effectiveSelection"]>, "confirmL4DataLoss">, false>>,
  Assert<Equal<IpcError["code"], ErrorCode>>,
  Assert<Equal<ActiveOperationSnapshot["activeCount"], number>>,
  Assert<OptionalKey<ActiveOperationSnapshot, "progress">>,
  Assert<OptionalKey<ActiveOperationSnapshot, "operations">>,
  Assert<OptionalKey<Block, "operationKind">>,
  Assert<Equal<OperationProgress["completedBytes"], number | null>>,
  Assert<Equal<OptionalKey<OperationProgress, "completedBytes">, false>>,
  Assert<OptionalKey<IpcCommands["verify_endpoint_models"]["args"], "allowSameOriginRedirects">>,
  Assert<Equal<OptionalKey<IpcCommands["verify_endpoint_models"]["args"], "baseUrl">, false>>,
  Assert<OptionalKey<IpcCommands["launch_verified_installer"]["result"], "portableSyncNote">>,
];
