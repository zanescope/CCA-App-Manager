"use strict";

const fs = require("node:fs");
const path = require("node:path");
const { EventEmitter } = require("node:events");
const { setTimeout: delay } = require("node:timers/promises");

const SHARED_HELPERS_PATH = path.join(
  __dirname,
  "../crates/adapters/shared/portal-main-helpers.cjs",
);

/**
 * Concatenates the shared main-process helpers ahead of an adapter's main.cjs,
 * matching the exact bundle layout embedded into target Electron app.asar files.
 */
function loadPortalMainSource(relPathFromScripts) {
  const helpers = fs.readFileSync(SHARED_HELPERS_PATH, "utf8");
  const main = fs.readFileSync(path.join(__dirname, relPathFromScripts), "utf8");
  const extra = relPathFromScripts.endsWith('codex/src/account_portal/main.cjs')
    ? fs.readFileSync(path.join(__dirname,relPathFromScripts,'../delegation.cjs'),'utf8')+'\n'
    : relPathFromScripts.endsWith('antigravity/src/portal/main.cjs')
    ? fs.readFileSync(path.join(__dirname,relPathFromScripts,'../model-gateway.cjs'),'utf8')+'\n' : '';
  return `${helpers}\n${extra}${main}`;
}

// Exercise actual fs.watch handles, including shared windows and teardown.
function routeWindow(t) {
  const messages = [];
  const senderFrame = { url: "app://-/index.html" };
  const sender = Object.assign(new EventEmitter(), {
    mainFrame: senderFrame, getType: () => "window", isDestroyed: () => false,
    send: (...args) => messages.push(args),
  });
  t.after(() => sender.emit("destroyed"));
  async function next() {
    const until = Date.now() + 4000;
    while (!messages.length && Date.now() < until) await delay(20);
    if (!messages.length) throw new Error("No route notification");
    return messages.shift();
  }
  return { event: { senderFrame, sender }, messages, next };
}

module.exports = { loadPortalMainSource, routeWindow };
