// IPC messages can include operating-system diagnostics. Only the stable error code
// participates in the UI. Raw errors, requests and confirmation tickets stay off screen.
export function operationError(cause: unknown): string {
  let data = cause;
  if (typeof data === "string") {
    try { data = JSON.parse(data); } catch { data = null; }
  }
  const code = data && typeof data === "object" && "code" in data ? data.code : null;
  switch (code) {
    case "process_running": return "请完全退出目标客户端及其命令行进程后重试。";
    case "operation_busy": return "客户端配置正被其他操作使用，请稍后重试。";
    case "operation_cancelled": return "操作已取消。";
    case "permission": return "无法访问本机配置或凭据库，请核对权限后重试。";
    case "unsafe_path": return "客户端配置位置未通过安全检查，请核对本机配置目录。";
    case "manual_review_required": return "客户端存在未决或冲突的配置，请核对状态后恢复。";
    case "precondition_failed": return "请核对服务商授权、配置和凭据，然后重新预览。";
    default: return "本次操作未完成，请核对客户端状态后重试。";
  }
}
