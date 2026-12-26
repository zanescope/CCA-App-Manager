import { expect, test } from "vitest";
import desktopConfig from "../../src-tauri/tauri.conf.json";
import { parseCcSwitchProvider } from "../../src/features/connections/ccSwitchProvider";

const [scheme] = desktopConfig.plugins["deep-link"].desktop.schemes;
const otherEdition = scheme === "cca" ? "other-edition" : "cca";
const route = "ccswitch://v1/import?";
const endpoint = "https://gateway.fixture.test:8443/v1";
const provider = { app: "claude-desktop", endpoint, model: "provider/fixture:latest" };
const link = (fields = {}, prefix = route) =>
  prefix + new URLSearchParams({ resource: "provider", ...provider, ...fields });

test("pasting a provider forwards only public fields, never embedded config, secrets or actions", () => {
  const extra = {
    apiKey: "fixture-secret",
    config: "fixture-invalid-base64",
    usageScript: "fixture-script",
    name: "测试账号",
    enabled: "true",
    confirm: "true",
    callback: "https://private.fixture.test/",
    constructor: "untrusted",
  };
  expect(parseCcSwitchProvider(link(extra))).toStrictEqual(provider);
});

test("resolves the Claude Code model from Sonnet and preserves role mappings", () => {
  const fields = {
    app: "claude",
    endpoint,
    sonnetModel: "fixture-sonnet[1m]",
    opusModel: "fixture-opus+1",
    haikuModel: "fixture-haiku",
    apiFormat: "anthropic",
  };
  const input = scheme + "://v1/import?" + new URLSearchParams({ resource: "provider", ...fields });
  expect(parseCcSwitchProvider(input)).toStrictEqual({ ...fields, model: fields.sonnetModel });
});

test("preserves the Codex native format with an explicit model", () => {
  const fields = { app: "codex", endpoint, model: "fixture-model", apiFormat: "openai_responses" };
  expect(parseCcSwitchProvider(link(fields))).toStrictEqual(fields);
});

test.each([
  "https://ccswitch.example/v1/import?",
  "ccswitch://user@v1/import?",
  "ccswitch://v1:123/import?",
  "ccswitch://v1/x/../import?",
  "ccswitch://v1/import/?",
  scheme + "://import?",
  otherEdition + "://v1/import?",
  " ccswitch://v1/import?",
])("rejects non-canonical routes (%s)", prefix => {
  expect(parseCcSwitchProvider(link({}, prefix))).toBeNull();
});

test.each([
  "&app=codex", "&%61pp=codex", "&name=one&name=two", "&apiKey=a&apiKey=b",
  "&name=", "&unknown", "&&", "#", "#ignored", "%ZZ", "%FE", "%00", "\n", "&name=%",
])("rejects duplicate, empty and malformed fields (%s)", suffix => {
  expect(parseCcSwitchProvider(link() + suffix)).toBeNull();
});

test("rejects oversized input and incomplete links", () => {
  expect(parseCcSwitchProvider("ccswitch://v1/import")).toBeNull();
  expect(parseCcSwitchProvider(link({ config: "x".repeat(32_768) }))).toBeNull();
  for (const key of ["resource", "app", "endpoint", "model"]) {
    const params = new URLSearchParams({ resource: "provider", ...provider });
    params.delete(key);
    expect(parseCcSwitchProvider(route + params)).toBeNull();
  }
});

test.each([
  { resource: "mcp" }, { app: "claude-code" }, { app: "unsupported" },
  { app: "codex", apiFormat: "anthropic" }, { app: "codex", sonnetModel: "any" },
  { apiFormat: "openai_chat" }, { model: "sk-fakefixture" }, { model: "a".repeat(257) },
  { model: "https://other.fixture.test" }, { model: "foo&bar" },
  { model: "bad\u202emodel" }, { opusModel: "bad\nmodel" }, { haikuModel: "  " },
])("rejects unsupported providers and unsafe models (#%#)", fields => {
  expect(parseCcSwitchProvider(link(fields))).toBeNull();
});

test.each([
  "http://localhost:80", "https://127.0.0.1", "https://[::1]", "https://[::ffff:127.0.0.1]",
  "https://192.168.0.1", "https://10.0.0.1", "https://169.254.169.254",
  "http://gateway.test", "https:///gateway.test", "https://user@host.test",
  "https://@host.test", "https://host.test?", "https://host.test/#", "https://host.test/?secret=x",
  "https://host.test/%2e%2e", "https://host.test/../api", "https://host.test/api/.",
  "https://host.test\\other", "https://host.test:0", "https://host.test:65536",
  "https://host.test:", "https://host.test.", "https://foo..example", "https://localhost",
  "https://127.1", "https://0x7F000001", "https://host.test/sk-fakefixture",
])("rejects malformed or ambiguous endpoints (#%#)", value => {
  expect(parseCcSwitchProvider(link({ endpoint: value }))).toBeNull();
});
