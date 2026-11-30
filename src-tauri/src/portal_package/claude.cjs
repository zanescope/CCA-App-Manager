// Claude Desktop's user-selected MCP prompt. Only the bundled public manifest
// and the stdio channel participate in serving it.
const { createInterface } = require("node:readline");
const manifest = require("../manifest.json");
const prompt = manifest.prompts[0];
const modern = "2026-07-28";
const legacy = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
const supported = [modern, ...legacy];
const serverInfo = { name: manifest.name, version: manifest.version };
const capabilities = { prompts: {} };
let phase = "new";

function error(code, message) {
  return { error: { code, message } };
}

function dispatch(method, params = {}) {
  if (!params || typeof params !== "object" || Array.isArray(params)) {
    return error(-32602, "Invalid parameters");
  }
  const meta = params._meta;
  const requested = meta?.["io.modelcontextprotocol/protocolVersion"];
  const clientCapabilities = meta?.["io.modelcontextprotocol/clientCapabilities"];
  if (method === "server/discover" || requested !== undefined || clientCapabilities !== undefined) {
    if (typeof requested !== "string") return error(-32602, "Invalid protocol version");
    if (requested !== modern) {
      return { error: { code: -32022, message: "Unsupported protocol version", data: { supported, requested } } };
    }
    if (!clientCapabilities || typeof clientCapabilities !== "object" || Array.isArray(clientCapabilities)) {
      return error(-32602, "Invalid client capabilities");
    }
    const response = method === "server/discover"
      ? { result: { supportedVersions: supported, capabilities } }
      : servePrompt(method, params);
    if (response.result) {
      response.result.resultType = "complete";
      response.result._meta = { "io.modelcontextprotocol/serverInfo": serverInfo };
      if (method === "server/discover" || method === "prompts/list") {
        // These directories are fixed by the public metadata in this installed bundle.
        response.result.ttlMs = 60000;
        response.result.cacheScope = "public";
      }
    }
    return response;
  }
  if (method === "ping") return { result: {} };
  if (method === "initialize") {
    if (phase !== "new" || typeof params?.protocolVersion !== "string") {
      return error(-32602, "Invalid initialization");
    }
    phase = "negotiated";
    return { result: {
      protocolVersion: legacy.includes(params.protocolVersion) ? params.protocolVersion : legacy[0],
      capabilities, serverInfo,
    } };
  }
  if (phase !== "ready") return error(-32600, "Not initialized");
  return servePrompt(method, params);
}

function servePrompt(method, params) {
  if (method === "prompts/list") {
    if (params?.cursor != null) return error(-32602, "Unknown cursor");
    return { result: { prompts: [{ name: prompt.name, description: prompt.description }] } };
  }
  if (method === "prompts/get") {
    if (params?.name !== prompt.name ||
        (params.arguments !== undefined && (params.arguments === null ||
          typeof params.arguments !== "object" || Array.isArray(params.arguments) ||
          Object.keys(params.arguments).length !== 0))) {
      return error(-32602, "Unknown prompt or arguments");
    }
    return { result: { messages: [{ role: "user", content: { type: "text", text: prompt.text } }] } };
  }
  return error(-32601, "Method not found");
}

function reply(id, body) {
  process.stdout.write(JSON.stringify({ jsonrpc: "2.0", id, ...body }) + "\n");
}

const input = createInterface({ input: process.stdin, crlfDelay: Infinity });
input.on("line", (line) => {
  let request;
  try { request = JSON.parse(line); }
  catch { return reply(null, error(-32700, "Parse error")); }
  if (!request || request.jsonrpc !== "2.0" || typeof request.method !== "string") {
    return reply(null, error(-32600, "Invalid request"));
  }
  if (!Object.hasOwn(request, "id")) {
    if (phase === "negotiated" && request.method === "notifications/initialized") phase = "ready";
    return;
  }
  if (typeof request.id !== "string" && !Number.isSafeInteger(request.id)) {
    return reply(null, error(-32600, "Invalid request ID"));
  }
  reply(request.id, dispatch(request.method, request.params));
});
