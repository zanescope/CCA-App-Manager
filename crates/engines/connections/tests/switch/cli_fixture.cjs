"use strict";
const fs = require("node:fs");
const http = require("node:http");
const path = require("node:path");
const assert = require("node:assert/strict");
const {execFile} = require("node:child_process");
const {promisify} = require("node:util");
const [, , binary, cfg, number] = process.argv;
const round = Number(number);
// On a key-only edit the same loopback backend still owns the last turn.
// Check both sides of the boundary without changing unrelated user history.
const retained = prior => rotate && round === 3 && prior === 2;
const id = "20715f21-3072-4a2f-a568-d0b68beccfda";
const prompt = "synthetic-round-" + round;
const answer = "REPLY_" + round;
const settings = JSON.parse(fs.readFileSync(path.join(cfg, "settings.json"), "utf8"));
const token = settings.env.ANTHROPIC_AUTH_TOKEN;
const rotate = process.argv[5] === "rotate";
assert.equal(Boolean(token), rotate ? [2,3,5].includes(round) : round === 2);
let observed = false;
const server = http.createServer((req, res) => {
  let raw = "";
  req.on("data", b => raw += b).on("end", () => {
    if (!req.url.startsWith("/v1/messages") || req.url.includes("count_tokens")) {
      res.writeHead(404).end();
      return;
    }
    const data = JSON.parse(raw);
    const history = JSON.stringify(data.messages);
    if (!history.includes(prompt)) {
      res.writeHead(400).end();
      return;
    }
    assert.equal(data.stream, true);
    if (token) assert.ok(req.headers.authorization === "Bearer " + token);
    else assert.ok(req.headers["x-api-key"] === "local-only");
    for (let prior = 1; prior < round; prior++) {
      assert.ok(history.includes("REPLY_" + prior));
      assert.equal(history.includes("signature_" + prior), retained(prior));
    }
    observed = true;
    res.writeHead(200, {"Content-Type": "text/event-stream"});
    const emit = (type, fields = {}) => res.write("event: " + type + "\ndata: " +
      JSON.stringify({type, ...fields}) + "\n\n");
    emit("message_start", {message: {id:"msg_test_" + round, type:"message", role:"assistant",
      model:data.model, content:[], stop_reason:null, stop_sequence:null, usage:{input_tokens:10, output_tokens:1}}});
    emit("content_block_start", {index:0, content_block:{type:"thinking",thinking:"",signature:""}});
    emit("content_block_delta", {index:0, delta:{type:"thinking_delta",thinking:"synthetic"}});
    emit("content_block_delta", {index:0, delta:{type:"signature_delta",signature:"signature_" + round}});
    emit("content_block_stop", {index:0});
    emit("content_block_start", {index:1,content_block:{type:"text",text:""}});
    emit("content_block_delta", {index:1,delta:{type:"text_delta",text:answer}});
    emit("content_block_stop", {index:1});
    emit("message_delta", {delta:{stop_reason:"end_turn",stop_sequence:null},usage:{output_tokens:4}});
    emit("message_stop");
    res.end();
  });
});
async function run() {
  const portFile = path.join(cfg, "loopback-port");
  const port = rotate && round > 1 ? Number(fs.readFileSync(portFile, "utf8")) : 0;
  await new Promise(resolve => server.listen(port,"127.0.0.1",resolve));
  if (rotate && round === 1) fs.writeFileSync(portFile, String(server.address().port), {flag:"wx"});
  const env = Object.fromEntries(Object.entries(process.env).filter(([key]) =>
    /^(PATH|SystemRoot|ComSpec|PATHEXT|TEMP|TMP|WINDIR|ProgramFiles|ProgramFiles\(x86\))$/i.test(key)));
  const home = path.dirname(cfg);
  Object.assign(env, {HOME:home, USERPROFILE:home, APPDATA:home, LOCALAPPDATA:home,
    CLAUDE_CONFIG_DIR:cfg, ANTHROPIC_BASE_URL:"http://127.0.0.1:" + server.address().port,
    CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC:"1", DISABLE_TELEMETRY:"1", DISABLE_AUTOUPDATER:"1", CLAUDE_CODE_MAX_RETRIES:"0",
    NO_PROXY:"127.0.0.1", HTTP_PROXY:"http://127.0.0.1:1", HTTPS_PROXY:"http://127.0.0.1:1"});
  if (token && !rotate) env.ANTHROPIC_AUTH_TOKEN = token;
  if (!token) env.ANTHROPIC_API_KEY = "local-only";
  // Claude gives settings.env precedence over inherited environment.
  // Override just the synthetic endpoint in the per-invocation settings.
  const settingsArg = JSON.stringify({env:{ANTHROPIC_BASE_URL:env.ANTHROPIC_BASE_URL}});
  const args = ["--bare","--settings",settingsArg,"--print","--tools","","--system-prompt","isolated fixture",
    "--model","claude-sonnet-4-5","--output-format","text",round === 1 ? "--session-id" : "--resume",id,prompt];
  const {stdout} = await promisify(execFile)(binary,args,{env,windowsHide:true,timeout:90000});
  assert.ok(observed && stdout.includes(answer));
  const file = fs.readdirSync(cfg,{recursive:true}).find(name => name.endsWith(id + ".jsonl"));
  assert.ok(file);
  const transcript = fs.readFileSync(path.join(cfg,file),"utf8");
  assert.ok(transcript.includes("signature_" + round));
  for (let prior = 1; prior < round; prior++) assert.equal(transcript.includes("signature_" + prior), retained(prior));
  console.log("CLI round " + round + " verified");
}
run().catch(e => {
  console.error("CLI fixture failed", e.code, "request received",observed, e.stack?.split("\n").find(line=>line.includes("cli_fixture.cjs")));
  process.exitCode = 1;
}).finally(()=>server.close());
