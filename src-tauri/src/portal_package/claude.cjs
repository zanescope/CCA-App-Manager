// Claude Desktop's user-selected MCP prompt. Only the bundled public manifest
// and the stdio channel participate in serving it.
const { createInterface } = require("node:readline");
const manifest = require("../manifest.json");
const prompt = manifest.prompts[0];
const { error } = rpc;
const dispatch = rpc.session({
  serverInfo: {name:manifest.name,version:manifest.version},
  capabilities: {prompts:{}},
  cacheable: new Set(['server/discover','prompts/list']),
  prompt:true,
  serve:servePrompt,
});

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

const write = response => process.stdout.write(JSON.stringify(response) + "\n");
createInterface({ input: process.stdin, crlfDelay: Infinity }).on("line", line => {
  const request=rpc.parseLine(line,write);
  if (request===undefined) return;
  const response=dispatch(request);
  if (response!==undefined) write(response);
});
