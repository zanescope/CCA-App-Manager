import { expect, test } from "vitest";
import { parseProvidedProfiles, providedClient, providedClientName } from "../../src/features/connections/providedProfiles";

const endpoint = "https://provider.example.test/v1";
const provider = { app: "codex", endpoint, model: "demo", apiFormat: "openai_responses" };
const apiKey = 'fixture:+/=%?"\\';
const record = { ...provider, apiKey };
const link = fields => "ccswitch://v1/import?" + new URLSearchParams({ resource: "provider", ...fields });
const parse = value => parseProvidedProfiles(JSON.stringify(value));

test("flat exchange JSON keeps credentials separate from the public provider", () => {
  const claude = {
    app: "claude", endpoint, model: "main", sonnetModel: "sonnet[1m]",
    opusModel: "opus", haikuModel: "haiku", apiFormat: "anthropic",
  };
  expect(parseProvidedProfiles("\uFEFF" + JSON.stringify(record))).toStrictEqual([{ provider, apiKey }]);
  expect(parse([record, { ...claude, apiKey: "fixture-2" }])).toStrictEqual([
    { provider, apiKey }, { provider: claude, apiKey: "fixture-2" },
  ]);
  expect(providedClient("claude")).toBe("claude-code");
  expect(providedClient("claude-desktop")).toBe("claude-desktop");
  expect(providedClient("codex")).toBe("codex");
  expect(providedClient("unsupported")).toBeNull();
  expect(["claude", "claude-desktop", "codex", "unsupported"].map(providedClientName))
    .toEqual(["Claude Code", "Claude 桌面", "Codex", "对应客户端"]);
});

test("manual CC Switch paste decodes the explicit key once and discards unrelated parameters", () => {
  const text = link({
    config: "ignored", usageScript: "ignored", name: "label", enabled: "true",
    callback: "https://example.test/", ...record,
  });
  expect(parseProvidedProfiles(text)).toStrictEqual([{ provider, apiKey }]);
  expect(parseProvidedProfiles(link({ app: "claude-desktop", endpoint, sonnetModel: "demo", apiKey })))
    .toStrictEqual([{ provider: { app: "claude-desktop", endpoint, model: "demo", sonnetModel: "demo" }, apiKey }]);
  expect(parseProvidedProfiles(link({ ...record, apiKey: "%2B+===" }))?.[0].apiKey).toBe("%2B+===");
});

test("other schemes, embedded-only keys, malformed input and ambiguous duplicate keys fail closed", () => {
  for (const text of [
    link(record).replace("ccswitch:", "cca:"), link(record).replace("ccswitch:", "https:"),
    link({ ...provider, config: JSON.stringify({ apiKey }) }), link({ ...provider, token: apiKey }),
    link({ ...record, resource: "mcp" }), link(record) + "&apiKey=duplicate",
    link(record) + "%FF", link(record) + "%00", link(record) + "#fragment",
    link(record) + "\n" + link(record), JSON.stringify(link(record)),
    JSON.stringify(record).replace("{", '{"api\\u004Bey":"duplicate",'),
    JSON.stringify(record).replace("{", '{"endpoint":"https://different.example.test",'),
    "[]", "{", "", "null", "42",
  ]) expect(parseProvidedProfiles(text)).toBeNull();
});

test("invalid or unsupported entries reject an entire batch without extracting nested fields", () => {
  for (const input of [
    null, [], provider, { ...record, model: undefined }, { ...record, apiKey: " " },
    { ...record, apiKey: true }, { ...record, apiKey: "fake\ninput" },
    { ...record, apiKey: "fake\u0000input" }, { ...record, apiKey: "\ud800" },
    { ...record, auth: { apiKey } }, { ...record, config: {} }, { ...record, enabled: "true" },
    { ...record, app: "unknown" }, { ...record, endpoint: "http://host.test" },
    { ...record, endpoint: "https://user@host.test/" }, { ...record, apiFormat: "openai_chat" },
    { ...record, sonnetModel: "unexpected" }, { ...record, opusModel: 42 },
  ]) expect(parse([record, input])).toBeNull();
  expect(parse([{ ...record, apiKey: "private-fixture" }, { ...record, model: "private-fixture" }])).toBeNull();
});

test("limits count, UTF-8 input bytes and individual UTF-8 key bytes", () => {
  expect(parse(Array(32).fill(record))).toHaveLength(32);
  expect(parse(Array(33).fill(record))).toBeNull();
  expect(parse({ ...record, apiKey: "é".repeat(4096) })).toHaveLength(1);
  expect(parse({ ...record, apiKey: "é".repeat(4097) })).toBeNull();
  expect(parseProvidedProfiles(link({ ...record, apiKey: "a".repeat(8193) }))).toBeNull();
  const padded = JSON.stringify({ ...record, apiKey: "é" }).padEnd(1024 * 1024 - 1);
  expect(parseProvidedProfiles(padded)).toHaveLength(1);
  expect(parseProvidedProfiles(padded + " ")).toBeNull();
});
