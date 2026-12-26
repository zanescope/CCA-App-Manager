import React, { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { AdvancedToolsPage } from "../../src/features/advanced/AdvancedToolsPage";
import { AuditLogPanel } from "../../src/features/audit/AuditLogPanel";
import { BusyProvider } from "../../src/shared/BusyButton";

globalThis.IS_REACT_ACT_ENVIRONMENT = true;

const auditLogs = Array.from({ length: 125 }, (_, index) => {
  const app = index % 2 ? "codex" : "claude";
  return {
    timestamp: new Date(Date.UTC(2026, 0, 1, 0, 0, index)).toISOString(),
    app,
    action: "localize_" + app,
    targetPath: "/test/" + app,
    note: "记录 " + index,
  };
});

let container, root;
beforeEach(() => {
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
});

test("only an explicit action writes the latest scan summary", async () => {
  const save = vi.fn().mockResolvedValue(undefined);
  await act(async () => root.render(<BusyProvider>
    <AuditLogPanel auditLogs={[]} privacyMode={true} onSaveScanSummary={save} />
  </BusyProvider>));
  expect(save).not.toHaveBeenCalled();
  const button = [...container.querySelectorAll("button")].find((item) => item.textContent === "记录最近扫描");
  expect(button).toBeTruthy();
  await act(async () => button.click());
  expect(save).toHaveBeenCalledOnce();
});

test("audit records keep their position on load more and scroll back to the header on filter or search", async () => {
  await act(async () => root.render(
    <BusyProvider>
      <AuditLogPanel
        auditLogs={auditLogs}
        privacyMode={false}
        onExportAuditLogs={vi.fn()}
        onCollectDiagnostics={vi.fn()}
      />
    </BusyProvider>,
  ));
  const records = container.querySelector('[role="region"][aria-label="操作记录列表"]');
  const header = records.querySelector("thead");
  expect(records.tabIndex).toBe(0);
  expect(header.querySelectorAll('th[scope="col"]')).toHaveLength(5);
  expect(records.querySelectorAll("tbody tr")).toHaveLength(100);
  for (const selector of [".card-header", ".audit-filter-bar", ".card-actions"]) {
    const control = container.querySelector(selector);
    expect(control).toBeTruthy();
    expect(records.contains(control)).toBe(false);
  }

  records.scrollTop = 320;
  await act(async () => container.querySelector(".card-actions button").click());
  expect(records.querySelectorAll("tbody tr")).toHaveLength(125);
  expect(records.scrollTop).toBe(320);

  const claude = Array.from(container.querySelectorAll(".audit-filter-bar button"))
    .find((button) => button.textContent === "Claude");
  await act(async () => claude.click());
  expect(records.scrollTop).toBe(0);
  expect(records.querySelectorAll("tbody tr")).toHaveLength(63);

  records.scrollTop = 130;
  const input = container.querySelector('input[type="search"]');
  await act(async () => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set.call(input, "无匹配项");
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
  expect(records.scrollTop).toBe(0);
  expect(records.querySelector("thead")).toBe(header);
  expect(records.querySelector("tbody").textContent).toContain("当前筛选条件下无匹配记录");
});

test("the dock only constrains the workspace while the mounted logs tab is active", async () => {
  const render = (active) => act(async () => root.render(
    <AdvancedToolsPage
      section="logs"
      onSectionChange={vi.fn()}
      active={active}
      privacy={{ hidden: false, disabled: false, label: "开启隐私遮罩", onClick: vi.fn() }}
      privacyMode={false}
      audit={{ auditLogs: auditLogs.slice(0, 3) }}
    />,
  ));
  await render(true);
  const records = container.querySelector(".advanced-logs .audit-records");
  expect(records).toBeTruthy();
  expect(records.querySelector(".subtab-bar, .privacy-inline-card")).toBeNull();
  await render(false);
  expect(container.querySelector(".advanced-logs")).toBeNull();
  expect(container.querySelector(".audit-records")).toBe(records);
  await render(true);
  expect(container.querySelector(".advanced-logs .audit-records")).toBe(records);
});

test("audit log panel supports two-step clear confirmation and disables clear when empty", async () => {
  const onClearAuditLogs = vi.fn().mockResolvedValue(undefined);
  const renderPanel = (rows) =>
    act(async () =>
      root.render(
        <BusyProvider>
          <AuditLogPanel
            auditLogs={rows}
            privacyMode={false}
            onExportAuditLogs={vi.fn()}
            onCollectDiagnostics={vi.fn()}
            onClearAuditLogs={onClearAuditLogs}
          />
        </BusyProvider>,
      ),
    );

  await renderPanel(auditLogs.slice(0, 2));
  const findBtn = (label) =>
    [...container.querySelectorAll("button")].find((b) => b.textContent.trim() === label);

  expect(findBtn("清理记录").disabled).toBe(false);
  await act(async () => findBtn("清理记录").click());
  expect(findBtn("确认清理")).toBeTruthy();
  expect(findBtn("取消")).toBeTruthy();
  await act(async () => findBtn("取消").click());
  expect(onClearAuditLogs).not.toHaveBeenCalled();

  await act(async () => findBtn("清理记录").click());
  await act(async () => findBtn("确认清理").click());
  expect(onClearAuditLogs).toHaveBeenCalledTimes(1);

  await renderPanel([]);
  expect(findBtn("清理记录").disabled).toBe(true);
});
