import { expect, test } from "vitest";
import { balanceText } from "../../src/shared/BalanceReadout";

test("USD has its own unit, including zero, negative, masked and retained readings", () => {
  for (const kind of ["window", "portal"]) {
    for (const balanceUsd of [-2.5, 0, 100]) {
      const status = { mode: "live", balanceUsd, balanceCny: null, lowBalance: true };
      const text = balanceText({ kind, status }, false, false);
      expect(text).toContain("USD");
      expect(text).toContain(balanceUsd.toFixed(2));
      expect(text).not.toMatch(/[¥￥]|余额较低/);
      expect(balanceText({ kind, status }, true, false)).toBe("余额已隐藏");
      expect(balanceText({ kind, status: { ...status, balanceCny: 1 } }, false, false)).toBe("余额查询失败");
    }
  }
  const profile = { kind: "profile", amount: { amountUsd: -3.75 }, failed: true };
  expect(balanceText(profile, false, false)).toBe("上次 USD -3.75");
  expect(balanceText(profile, true, false)).toBe("余额已隐藏");
  expect(balanceText({ ...profile, amount: 0 }, false, false)).toBe("上次 ¥0.00");
});
