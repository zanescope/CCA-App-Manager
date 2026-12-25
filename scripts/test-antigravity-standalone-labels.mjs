// SPDX-License-Identifier: AGPL-3.0-only
// Production preload in an isolated world, with the separate React text nodes
// and UI/content boundaries used by Antigravity Desktop 2.40 and 2.43.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";

// Optional installed-client regression. Extract main.js from the standalone
// language server's embedded ZIP; never run its entry point or network code.
async function mountClientTokenPanels(run) {
  const source = readFileSync(process.env.CCA_ANTIGRAVITY_RENDERER_JS);
  assert.equal(createHash("sha256").update(source).digest("hex"),
    "a6b3efbc4b393dcf85219a31d66e27cedc233cfc83312e1e9765db76b4fb37e8",
    "Only the reviewed Antigravity 2.40.0 renderer is supported");
  const js = source.toString();
  function component(start, end) {
    const from = js.indexOf(start), to = js.indexOf(end, from);
    assert.ok(from >= 0 && to > from);
    return js.slice(from, to);
  }
  const { buildSync } = await import("esbuild");
  const app = buildSync({
    write:false, bundle:true, define:{"process.env.NODE_ENV":'"production"'},
    stdin:{resolveDir:process.cwd(), contents:`
      import * as F from "react";
      import { createRoot } from "react-dom/client";
      import { flushSync } from "react-dom";
      const Px = () => null, lk = (...names) => names.join(" ");
      const L = {TokenType:{RULES:1,MCP_TOOLS:2},TokenSource:{SYSTEM:0}};
      ${component("function bNd(a)", ";function dNd(")}
      ${component("function iNd({summary:", ";function kNd(")}
      ${component("var MCc=", ";var SCc=")};
      ${component("var SCc=", ",TCc=({workspaceUris:")};
      ${component("var gId=({tokenCount:", ";var hId=")};
      const host=document.createElement("div");
      host.id="ag-renderer";
      document.querySelector(".agy-shell").append(host);
      const root=createRoot(host), h=F.createElement;
      // Both project settings and workspace settings omit the global
      // customizations-token-usage ID. Exercise their real SCc > RCc rows.
      const projectBudget = (project, rules, skills, limit) => h("div",
        {"data-testid": project ? "project-customizations-content" : "settings-main-scroller"},
        h(SCc,{tokenBase:{groups:[
          {source:1,type:1,name:"Rules",numTokens:rules,children:[]},
          {source:1,type:3,name:"Skills",numTokens:skills,children:[]},
        ]},rulesBudget:limit,customizationBudget:limit}),
        h("span",{className:"tabular-nums text-muted-foreground"},"20,000"));
      window.renderUsage = (usedTokens,maxTokens) => flushSync(()=>root.render(h(F.Fragment,null,
        h(iNd,{summary:{usedTokens,maxTokens,instructionTokens:1000,
          conversationTokens:usedTokens-1000,freeTokens:maxTokens-usedTokens},percent:6}),
        h("section",{"aria-label":"Context usage"},h(RCc,{
          tokenBase:{groups:[{source:1,type:1,name:"Rules",numTokens:59000,children:[]}]},
          rulesBudget:1000000, customizationBudget:1000000,
        })),
        h("div",{"data-step-index":2},h(gId,{tokenCount:12345})),
        projectBudget(true,811,6648,20000),
        projectBudget(false,usedTokens,6648,maxTokens))));
      window.renderUsage(59000,1000000);`},
  });
  await run(app.outputFiles[0].text);
  assert.match(await run('labelById("ag-renderer").textContent'), /59K of 1M tokens/);
}

// Run the reviewed component with the Electron bridge callback in its
// own page. The isolated-world suite also covers hosts without this API.
async function checkExactContext({send, ev, runtime}) {
  const {targetId} = await send("Target.createTarget", {url:"about:blank"});
  try {
    const {sessionId} = await send("Target.attachToTarget", {targetId,flatten:true});
    const run = src => ev(src, undefined, sessionId);
    await run("document.body.className='theme-standalone';document.body.innerHTML='<div id=\"root\"><main class=\"agy-shell\"></main></div>';window.labelById=id=>document.getElementById(id)");
    await mountClientTokenPanels(run);
    await run("window.require=name=>name==='electron'?{contextBridge:{executeInMainWorld:({func})=>func()}}:{}");
    await run(runtime);
    const panel = () => run('document.querySelector("[data-testid=context-usage-panel]").textContent');
    await run("renderUsage(6648,20000)");
    assert.match(await panel(), /6,648 \/ 20K Token/);
    assert.match(await panel(), /5,648/);
    await run("renderUsage(6649,20000)");
    assert.match(await panel(), /6,649 \/ 20K Token/);
    await run("renderUsage(9999,10000)");
    assert.match(await panel(), /9,999 \/ 10K Token/);
  } finally {
    await send("Target.closeTarget", {targetId}).catch(()=>{});
  }
}

function mountLabels() {
  document.body.className = "theme-standalone";
  document.body.innerHTML = `
    <div id="root"><main class="agy-shell">
      <section id="reused"><button id="caption" title="Settings" aria-label="Settings">Settings</button></section>
      <span id="fileTitle" data-testid="file-title-name">Settings</span>
      <span id="docTitle" data-testid="doc-row-title">Settings</span>
      <div id="quote" data-testid="inline-artifact-comment-quote" title="Settings">Settings</div>
      <div data-testid="inline-artifact-comment-body"><span id="comment">Settings</span></div>
      <nav role="navigation">
        <div data-testid="section-header" data-title="Projects"><h2><button aria-expanded="true"><span id="projects">Projects</span></button></h2></div>
        <button id="userTitle">Projects</button>
        <div data-testid="conversation-row-sidebar">
          <span id="row">Review</span><span id="time" class="tabular-nums" data-screenshot-volatile>8m</span>
          <button id="archive" aria-label="Archive conversation"></button>
        </div>
      </nav>
      <div data-testid="settings-main-scroller">
        <h2 id="price">Plan</h2>
        <textarea id="feedback" placeholder="Describe the bug you encountered...">Review</textarea>
        <input id="api" type="password" data-testid="gemini-api-key-input" placeholder="Enter API key" value="Projects">
        <input id="shortcut" aria-label="Search shortcuts" placeholder="Search shortcuts...">
        <button id="keys" aria-label="Add shortcut for Review"></button>
        <span id="identity">Send feedback as test@example.invalid</span>
      </div>
      <div data-testid="agent-response" id="agent">
        <button data-testid="worked-for-collapsible"><span id="work">Worked for 17s</span></button>
        <button data-testid="step-plan-chip" id="plan" aria-label="5/5 steps. Show plan">5/5 steps</button>
        <div data-testid="step-plan"><ol id="planList" aria-label="Plan, 5 of 5 steps done"><li>Review</li></ol></div>
        <div data-testid="changed-files-card-header">
          <span id="fileCount">2 files changed</span>
          <button data-testid="changed-files-card-review"><span id="review">Review</span></button>
        </div>
        <div data-step-index="0">
          <div class="group select-none min-h-8"><span class="text-muted-foreground" id="op">Created</span><span id="filename">Created</span></div>
          <div><div class="border-b"><span id="questions"></span></div><div data-testid="ask-question-entry-readonly">
            <div class="prose" id="questionText">(Recommended) Review</div>
            <div class="prose"><p id="answer">(Recommended) Review</p></div><template></template>
          </div></div>
          <div class="group select-none min-h-8"><span id="task" class="truncate">Checked task $&amp; Project</span></div>
          <div class="group select-none min-h-8">
            <span id="exit" class="truncate"> · Exited with code 1</span>
            <span id="code" class="font-mono">Exited with code 1</span>
            <span id="status" title="Scan $&amp; finished">Scan $&amp; finished</span>
          </div>
        </div>
        <button data-testid="tool-group-collapsible" id="tools">Explored file, ran commands, edited file</button>
        <div data-markdown-root id="body"><button data-testid="worked-for-collapsible">Worked for 17s</button></div>
        <div id="prose">Review</div>
      </div>
      <div data-cca-no-i18n><input id="blocked" data-testid="fastpick-input" placeholder="Search Projects"></div>
      <div data-testid="project-selector-search"><input id="project" placeholder="Search Projects" value="Find"></div>
      <input id="fast" data-testid="fastpick-input" placeholder="Search for conversations...">
      <div data-testid="fastpick-item-example" role="option"><span id="resultTime" data-screenshot-volatile class="tabular-nums">3d</span></div>
      <div class="browser-hole-opaque" tabindex="0" id="panel" aria-label="Side Question header"></div>
      <div role="textbox" contenteditable="true" aria-label="Ask a side question" id="side">Review</div>
      <input data-testid="browser-url-input" id="address" aria-label="Address bar"
        placeholder="Enter a URL (e.g. http://localhost:8080)" value="https://example.invalid/Review">
      <div id="more" role="option" class="text-muted-foreground cursor-pointer"></div>
      <div data-testid="plugin-detail">
        <section aria-label="Readme"><div class="prose">
          <h2 id="swarm">Swarm Plugin</h2><p id="pluginText">Review</p>
          <p id="drive"></p>
        </div></section>
      </div>
      <div data-testid="customizations-marketplace"><button id="add" aria-label="Add Firebase"></button></div>
      <button id="diff" class="group relative overflow-hidden rounded-md"></button>
      <span id="quota">You have used some of your weekly limit, it will fully refresh in 6 days, 21 hours.</span>
      <span id="count">2 active conversations and 4 archived conversations</span>
      <button id="details">Show 3 breakdowns</button>
      <span id="upload">Upload all local (3)</span>
      <span id="folders">Work locally on a/$&amp;/, b/</span>
      <span id="model" data-testid="model-selector-orchestrator-model">Gemini 4 Neon High</span>
      <div data-testid="context-usage-panel">
        <span id="tokenPct">6% used</span><span id="tokenSummary" class="text-muted-foreground"></span>
        <dl><dt id="freeContext">Free</dt><dd id="tokenFree" class="tabular-nums">1000M</dd></dl>
      </div>
      <div id="customizations-token-usage">
        <span class="tabular-nums" id="tokenBudget"></span>
        <span class="tabular-nums" id="tokenSmall">9322</span>
        <span class="truncate" id="tokenName">12345</span>
        <div title="Rules: 1,230,000,000 tokens" id="tokenRules"></div>
        <div title="Skills: 12.5k tokens" id="tokenSkills"></div>
      </div>
      <section aria-label="Context usage">
        <h2><span id="tokenDetail" class="text-muted-foreground"></span></h2>
        <span class="tabular-nums" id="tokenTool">10,000</span>
      </section>
      <div data-testid="agent-response"><div data-step-index="1">
        <span class="ml-1 flex items-center text-sm text-gray-500" id="toolOutput"><svg></svg></span>
      </div></div>
      <span id="tokenRate">/ 1M tokens</span>
      <span id="otherFree">Free</span><span class="tabular-nums" id="priceValue">12345</span>
      <div data-testid="user-message"><span id="userRate">/ 1M tokens</span>
        <div data-testid="context-usage-panel"><dd class="tabular-nums" id="userCount">1000M</dd></div>
      </div>
      <div data-testid="project-selector-item" data-project-name="Projects"><span id="personal">Projects</span>
        <button id="configure" data-testid="project-selector-item-settings" aria-label="Project Settings"></button>
      </div>
      <span id="reset">Resets in 6d 21h</span>
      <span role="option" id="command">plan</span>
      <span role="option" id="compact">compact</span>
      <span id="alias">Orchestrator (Neon)</span>
      <span id="group">Models within this group: Gemini 4 Neon, Orchestrator (Carbon)</span>
      <div role="textbox" contenteditable="true" aria-label="Message input" id="draft">Review</div>
      <div data-testid="automation-schedule-editor"><span data-testid="schedule-time" id="clock">9:00 AM</span></div>
    </main></div>
    <div id="layer"><button id="overlayLabel">Settings</button></div>`;
  window.labelById = id => document.getElementById(id);
  // React uses separate numeric nodes in the renderer's context panel, budgets and output counts.
  labelById("tokenSummary").append("59K", " of", " ", "1M", " tokens");
  labelById("tokenBudget").append("59,000", " / ", "1,000,000", " tokens (", "5.9", "%)");
  labelById("tokenDetail").append("(", "999,950", " tokens)");
  labelById("toolOutput").append("12345", " tokens");
  labelById("questions").append("2", " question", "s");
  labelById("more").append("Show ", "8", " more...");
  labelById("drive").append("Find and organize your Google Drive.\n", "Search across your files, tidy up folders, ",
    "share them with the right people, and download or export them as PDF, CSV, or Markdown.");
  labelById("diff").append("+", "27", " more", " ", "lines");
}

// The 48 groups recorded during the 2.40 UI review contain 61 variants.
// Dynamic examples use fictitious project, task and account identifiers.
function mountReviewSamples() {
  const groups = [
    ["Projects"],
    ["Conversations"],
    ["Search for conversations..."],
    ["Search for commands..."],
    ["Search for files in the project..."],
    ["Search projects..."],
    ["Search settings..."],
    ["Search Projects"],
    ["Work locally on docs/, lib/"],
    ["Worktree from docs/, lib/"],
    ["Select Environment (Ctrl+.)"],
    ["Worked for 17s", "Worked for 17m"],
    ["5/5 steps"],
    ["Explored"],
    ["Explored files, ran commands", "Explored file, ran commands, edited file", "Explored files, ran commands, edited files"],
    ["Analyzed", "Created", "Ran", "Searched", "Edited"],
    ["Checked task Verify-A"],
    ["Verify-A finished"],
    ["Notification timeout reached"],
    ["Exited with code 1"],
    ["2 questions"],
    ["(Recommended)"],
    ["2 files changed"],
    ["Review"],
    ["Find"],
    ["Search or enter a URL"],
    ["Untitled"],
    ["What should the agent do on each run? For example: summarize new bugs assigned to me and anything that changed overnight."],
    ["at 9:00 AM"],
    ["High", "XHigh", "Medium", "Low", "Max", "Extra high", "Extra High", "Extra", "Minimal"],
    ["Search customizations..."],
    ["Upload all local (3)"],
    ["Customizations"],
    ["Search shortcuts..."],
    ["You can upgrade to a higher Google AI Ultra plan to receive the highest rate limits."],
    ["Enter API key"],
    ["You have used some of your weekly limit, it will fully refresh in 6 days, 21 hours."],
    ["You have used some of your 5-hour limit, it will fully refresh in 4 hours, 8 minutes."],
    ["Models within this group: Gemini 4 Neon, Orchestrator (Argon)"],
    ["Show 3 breakdowns", "Show 36 breakdowns"],
    ["1 active conversation", "3 active conversations", "2 active conversations and 4 archived conversations"],
    ["Describe the bug you encountered..."],
    ["Please list the steps to reproduce the issue"],
    ["Describe the feature you would like to see..."],
    ["Describe your auth or billing issue..."],
    ["Describe your Remote Control issue..."],
    ["Enter your feedback here..."],
    ["Send feedback as demo@example.invalid"],
  ];
  const root = document.querySelector(".agy-shell");
  window.reviewSamples = [];
  groups.forEach((variants, index) => {
    const n = index + 1;
    for (const source of variants) {
      const wrapper = document.createElement("div");
      const attr = [3,4,5,6,7,8,25,26,27,28,31,34,36,42,43,44,45,46,47].includes(n);
      const inputs = {
        8:"project-selector-search", 26:"new-tab-search", 27:"new-sidecar-name",
        28:"new-sidecar-prompt", 31:"customizations-search", 36:"gemini-api-key-input",
      };
      if (n <= 2) {
        wrapper.innerHTML = '<nav role="navigation"><div data-testid="section-header"><h2><button><span></span></button></h2></div></nav>';
        wrapper.querySelector("[data-testid]").dataset.title = source;
      } else if (attr) {
        const field = document.createElement(n === 28 || n >= 42 ? "textarea" : "input");
        if (n >= 42) wrapper.dataset.testid = "settings-main-scroller";
        else if (n === 25 || n === 34) field.setAttribute("aria-label", n === 25 ? "Find" : "Search shortcuts");
        else field.dataset.testid = inputs[n] || "fastpick-input";
        wrapper.append(field);
      } else if (n >= 12 && n <= 24) {
        wrapper.dataset.testid = "agent-response";
        if (n <= 15 || n >= 23) {
          const testId = {12:"worked-for-collapsible",13:"step-plan-chip",23:"changed-files-card-header",24:"changed-files-card-review"};
          wrapper.innerHTML = '<button data-testid="' + (testId[n] || "tool-group-collapsible") + '"><span></span></button>';
        } else if (n === 21) {
          wrapper.innerHTML = '<div data-step-index="1"><div class="border-b"><span></span></div><div data-testid="ask-question-entry-readonly"></div></div>';
        } else if (n === 22) {
          wrapper.innerHTML = '<div data-testid="ask-question-entry-readonly"><p></p><span class="prose"></span></div>';
        } else {
          wrapper.innerHTML = '<div data-step-index="1"><div class="group select-none min-h-8"><span class="text-muted-foreground"></span></div></div>';
        }
      } else {
        if (n === 29) wrapper.dataset.testid = "automation-schedule-editor";
        if (n === 30) wrapper.dataset.testid = "sidecar-model-option";
        if (n === 33) wrapper.dataset.testid = "breadcrumb-segment";
        wrapper.append(document.createElement("span"));
      }
      const el = wrapper.querySelector("input,textarea,span");
      if (attr) el.placeholder = source;
      else if (n === 21) el.append("2", " question", "s");
      else if (n === 29) el.append("at", " ", "9:00 AM");
      else el.textContent = n === 30 ? "Neon (" + source + ")" : source;
      root.append(wrapper);
      window.reviewSamples.push({ n, source, el, attr });
    }
  });
}

export async function checkStandaloneLabels({ send, ev, runtime, locale }) {
  const traditional = locale !== "zh-CN";
  const hk = locale === "zh-HK";
  const { targetId } = await send("Target.createTarget", { url: "about:blank" });
  try {
    const { sessionId } = await send("Target.attachToTarget", { targetId, flatten: true });
    const run = (src, world) => ev(src, world, sessionId);
    const { frameTree } = await send("Page.getFrameTree", {}, sessionId);
    await run(`(${mountLabels})()`);
    await run(`(${mountReviewSamples})()`);
    if (process.env.CCA_ANTIGRAVITY_RENDERER_JS) {
      await checkExactContext({send, ev, runtime});
      await mountClientTokenPanels(run);
    }
    const { executionContextId } = await send("Page.createIsolatedWorld", {
      frameId: frameTree.frame.id, worldName: "standalone-labels",
    }, sessionId);
    await run(runtime, executionContextId);
    if (process.env.CCA_ANTIGRAVITY_RENDERER_JS) {
      const read = () => run('labelById("ag-renderer").textContent');
      const initial = await read();
      assert.match(initial, /59K \/ 1M Token/);
      assert.match(initial, /59K \/ 1M Token \(5\.9%\)/);
      assert.match(initial, /12\.3K Token/);
      const readBudgets = () => run(`Array.from(document.querySelectorAll(
        "#ag-renderer [data-testid='project-customizations-content'], #ag-renderer [data-testid='settings-main-scroller']"
      ), box => [box.querySelector(":scope > div").textContent, box.querySelector(":scope > span.tabular-nums").textContent])`);
      const [[project, sibling], [workspace, other]] = await readBudgets();
      assert.match(project, /811 \/ 20K Token \(4\.1%\)/);
      assert.match(project, /6,648 \/ 20K Token \(33\.2%\)/);
      assert.match(project, /\(6,648 Token\) 33\.2%/);
      assert.match(workspace, /59K \/ 1M Token \(5\.9%\)/);
      assert.deepEqual([sibling, other], ["20,000", "20,000"]);
      // The client rounds the popover to 6.6K before it reaches the DOM.
      // The budget table still has the exact 6,648 and must keep it.
      await run("renderUsage(6648,20000)");
      assert.match(await read(), /6\.6K \/ 20K Token/);
      assert.match((await readBudgets())[1][0], /6,648 \/ 20K Token \(33\.2%\)/);
      await run("renderUsage(9999,10000)");
      assert.match((await readBudgets())[1][0], /9,999 \/ 10K Token/);
      await run("renderUsage(20000,2000000)");
      assert.match((await readBudgets())[1][0], /20K \/ 2M Token \(1\.0%\)/);
      await run("renderUsage(999999,1000000000)");
      assert.match(await read(), /1M \/ 1B Token/);
      assert.match((await readBudgets())[1][0], /1M \/ 1B Token/);
      console.log("PASS installed 2.40.0 context, budget and tool components", locale);
    }
    const samples = await run(`window.reviewSamples.map(({n,source,el,attr}) =>
      [n,source,attr ? el.placeholder : el.textContent])`);
    assert.equal(samples.length, 66);
    for (const [n, source, translated] of samples) {
      const hint = locale + " group " + n + " " + source;
      if (n === 30) {
        const label = {
          Minimal: traditional ? "極低" : "极低", Low: "低", Medium: "中", High: "高",
          Extra: "超高", "Extra high": "超高", "Extra High": "超高", XHigh: "超高",
          Max: traditional ? "極致" : "极致",
        }[source];
        assert.equal(translated, "Neon (" + label + ")", hint);
      }
      assert.match(translated, /[\u3400-\u9fff]/, hint);
      assert.doesNotMatch(translated, /\b(?:High|Medium|Low|XHigh|AM|Orchestrator|hours?|days?|minutes?|questions?|breakdowns?)\b/, hint);
      for (const id of ["docs/", "lib/", "Verify-A", "demo@example.invalid", "Gemini 4 Neon"]) {
        if (source.includes(id)) assert.ok(translated.includes(id), hint);
      }
    }
    console.log("Verified 66 UI samples in 48 groups", locale);
    const snapshot = async (spec) => run(`Object.fromEntries(${JSON.stringify(Object.keys(spec))}.map(key=>{
      const [id,attr]=key.split("@"), el=labelById(id);
      return [key,attr ? el.getAttribute(attr) : el.textContent];
    }))`);
    const expected = {
      tokenPct:"已使用 6%", tokenSummary:"59K / 1M Token", tokenFree:"1B", freeContext:traditional?"剩餘":"剩余",
      tokenBudget:"59K / 1M Token (5.9%)",
      tokenSmall:"9,322", tokenName:"12345", tokenDetail:"(1M Token)",
      tokenTool:"10K", toolOutput:"12.3K Token", tokenRate:"/ 1M Token",
      "tokenRules@title":traditional?"規則占用 1.2B Token":"规则占用 1.2B Token",
      "tokenSkills@title":"技能占用 12.5K Token", userRate:"/ 1M tokens", userCount:"1000M",
      otherFree:traditional?"免費":"免费", priceValue:"12345",
      projects:hk?"項目清單":traditional?"專案清單":"项目列表", userTitle:"Projects", row:"Review", time:traditional?"8分鐘":"8分钟",
      "archive@aria-label":traditional?"封存對話":"归档会话", personal:"Projects", "configure@aria-label":hk?"項目設定":traditional?"專案設定":"项目配置",
      "keys@aria-label":hk?"為審查新增快捷鍵":traditional?"為審查新增快速鍵":"为审查添加快捷键",
      identity:hk?"以 test@example.invalid 的身份提交意見":traditional?"以 test@example.invalid 的身分傳送意見回饋":"以 test@example.invalid 的身份发送反馈",
      questionText:"(Recommended) Review",answer:traditional?"（建議） Review":"（推荐） Review",
      task:traditional?"已檢查工作 $& Project":"已检查任务 $& Project",
      "planList@aria-label":hk?"計劃，共 5 步，已完成 5 步":traditional?"計畫，共 5 步，已完成 5 步":"计划，共 5 步，已完成 5 步",
      code:"Exited with code 1",exit:traditional?" · 結束代碼 1":" · 退出代码 1",
      status:"Scan $& 已完成","status@title":"Scan $& 已完成",
      more:traditional?"再顯示 8 項":"再显示 8 项", compact:traditional?"壓縮對話":"压缩对话",
      alias:traditional?"協調器（Neon）":"编排器（Neon）",
      group:traditional?"此群組的模型：Gemini 4 Neon、協調器（Carbon）":"本组模型：Gemini 4 Neon、编排器（Carbon）",
      swarm:hk?"Swarm 插件":traditional?"Swarm 外掛":"Swarm 插件",pluginText:"Review",
      "add@aria-label":traditional?"新增 Firebase":"添加 Firebase",
      drive:traditional?"尋找並整理 Google 雲端硬碟中的檔案。可搜尋檔案、整理資料夾、與指定人員共用，以及下載或匯出為 PDF、CSV 或 Markdown。":"查找并整理 Google 云端硬盘中的文件。可搜索文件、整理文件夹、与指定人员共享，以及下载或导出为 PDF、CSV 或 Markdown。",
      quota:traditional?"已使用部分每週額度，將於 6 天 21 小時後全部重設。":"已使用部分每周额度，6 天 21 小时后将全部重置。",
      reset:traditional?"將於 6 天 21 小時後重設":"将在 6 天 21 小时后重置",
      tools:hk?"已查看檔案、執行命令並編輯檔案":traditional?"已檢視檔案、執行命令並編輯檔案":"已查看文件、执行命令并编辑文件",
      price:traditional?"方案":"套餐方案", command:traditional?"任務規劃":"任务规划", "api@placeholder":hk?"輸入 API 密鑰":traditional?"輸入 API 金鑰":"输入 API 密钥",
      "shortcut@placeholder":hk?"搜尋快捷鍵...":traditional?"搜尋快速鍵...":"搜索快捷键...", "project@placeholder":hk?"搜尋項目":traditional?"搜尋專案":"搜索项目",
      "fast@placeholder":traditional?"搜尋對話...":"搜索会话...", "blocked@placeholder":"Search Projects",
      resultTime:"3天", side:"Review", "side@aria-label":traditional?"發起側邊提問":"发起侧边提问",
      "panel@aria-label":traditional?"側邊提問標題列":"侧边提问标题栏",
      "address@aria-label":traditional?"網址列":"地址栏",
      "address@placeholder":traditional?"輸入網址（例如 http://localhost:8080）":"输入 URL（例如 http://localhost:8080）",
      "address@value":"https://example.invalid/Review",
      details:traditional?"顯示 3 項明細":"显示 3 项明细",
      "feedback@placeholder":traditional?"描述您遇到的缺陷...":"请详细描述您遇到的问题或缺陷…",
      "feedback@aria-label":traditional?"描述您遇到的缺陷...":"请详细描述您遇到的问题或缺陷…",
      work:traditional?"耗時 17 秒":"耗时 17 秒", plan:"已完成 5/5 步",
      "plan@aria-label":hk?"已完成 5/5 步，顯示計劃":traditional?"已完成 5/5 步，顯示計畫":"已完成 5/5 步，显示计划",
      review:traditional?"審查":"审查", fileCount:traditional?"已變更 2 個檔案":"已更改 2 个文件", op:traditional?"已建立":"已创建",
      filename:"Created", prose:"Review", body:"Worked for 17s", questions:traditional?"2 個問題":"2 个问题",
      diff:traditional?"再顯示 27 行":"再显示 27 行", model:"Gemini 4 Neon 高", clock:"09:00",
      count:traditional?"2 個使用中的對話和 4 個已封存的對話":"2 个活跃对话和 4 个已归档对话",
      upload:hk?"上載全部本機項目（3 項）":traditional?"上傳全部本機項目（3 項）":"上传全部本地项（3 项）",folders:traditional?"在本機處理 a/$&/, b/":"在本地处理 a/$&/, b/",
      draft:"Review","draft@aria-label":traditional?"訊息輸入框":"消息输入",
    };
    assert.deepEqual(await snapshot(expected), expected);
    // Antigravity 2.43 can render user titles and inline comments outside a message.
    // Also exercise changes of scope on existing nodes, without a childList mutation.
    const localized = traditional ? "設定" : "设置";
    const caption = (text, overlayLabel) => ({ caption:text, "caption@title":text, "caption@aria-label":text, overlayLabel });
    const before = caption(localized, "Settings");
    assert.deepEqual(await snapshot(before), before);
    await run(`labelById("reused").setAttribute("data-markdown-root", "");
      labelById("layer").setAttribute("data-slot", "dialog-overlay")`);
    assert.deepEqual(await snapshot(before), caption("Settings", localized));
    await run(`labelById("reused").removeAttribute("data-markdown-root");
      labelById("layer").removeAttribute("data-slot")`);
    assert.deepEqual(await snapshot(before), before);
    await run(`labelById("reused").setAttribute("data-uri", "fixture");
      labelById("reused").setAttribute("data-quotable-inline", "")`);
    assert.deepEqual(await snapshot(before), caption("Settings", "Settings"));
    await run(`labelById("caption").textContent = "User text";
      labelById("reused").removeAttribute("data-quotable-inline")`);
    assert.deepEqual(await snapshot(before), { ...before, caption:"User text" });
    const content = {fileTitle:"Settings", docTitle:"Settings", quote:"Settings", "quote@title":"Settings", comment:"Settings"};
    assert.deepEqual(await snapshot(content), content);
    assert.deepEqual(await run('["api","feedback","project"].map(id=>labelById(id).value)'), ["Projects","Review","Find"]);
    assert.doesNotMatch(await run('labelById("quota").textContent'), /hours?|days?|weekly/);
    assert.doesNotMatch(await run('labelById("reset").textContent'), /\d[dh]/);
    await run(`labelById("feedback").placeholder="Describe the feature you would like to see...";
      labelById("more").childNodes[1].nodeValue="12";
      labelById("diff").childNodes[1].nodeValue="1";
      labelById("diff").childNodes[4].nodeValue="line";
      labelById("body").append(labelById("review"), labelById("fast"));
      labelById("work").setAttribute("data-cca-no-i18n","");`);
    const after = {
      more:traditional?"再顯示 12 項":"再显示 12 项",
      "feedback@placeholder":traditional?"請描述您希望看到的功能...":"请描述您希望获得的新功能...",
      "feedback@aria-label":traditional?"請描述您希望看到的功能...":"请描述您希望获得的新功能...",
      diff:traditional?"再顯示 1 行":"再显示 1 行",review:"Review","fast@placeholder":"Search for conversations...",work:"Worked for 17s",
    };
    assert.deepEqual(await snapshot(after),after);
    await run('labelById("body").append(labelById("feedback"))');
    assert.deepEqual(await snapshot({"feedback@placeholder":true,"feedback@aria-label":true}), {
      "feedback@placeholder":"Describe the feature you would like to see...", "feedback@aria-label":null,
    });
    const announcement = "Antigravity is now available to Google Workspace accounts. Upgrade to 2.41.1 today to get all of the capabilities!";
    const translated = traditional
      ? "Google Workspace " + (hk ? "帳戶" : "帳號") + "現已可使用 Antigravity。立即升級至 2.41.1，即可使用所有功能！"
      : "Google Workspace 账号现已可以使用 Antigravity。立即升级到 2.41.1，即可使用全部功能！";
    for (const markdown of [false, true, false]) {
      const notice = `<div data-testid="toast-notification" data-notification-tag="upgrade">
        <div class="${markdown ? "prose" : ""}">
          <span id="releaseTitle">Upgrade to Antigravity 2.41.1</span>
          <p id="releaseText">${markdown ? announcement.replace("2.41.1", "<strong>2.41.1</strong>") : announcement}</p>
          <code id="releaseCode">${announcement}</code>
        </div>
        <button data-testid="toast-notification-dismiss" aria-label="Dismiss notification"></button>
        <button id="releaseAction" data-testid="toast-notification-action">Update now</button>
        <span id="releasePath" class="font-mono">C:/repo/2.41.1</span>
      </div>`;
      await run(`document.body.insertAdjacentHTML("beforeend", ${JSON.stringify(notice)})`);
      const title = traditional ? "升級至 Antigravity " : "升级到 Antigravity ";
      assert.deepEqual(await snapshot({releaseTitle:1, releaseText:1, releaseCode:1, releaseAction:1, releasePath:1}), {
        releaseTitle: title + "2.41.1", releaseText: translated, releaseCode: announcement,
        releaseAction: "立即更新", releasePath: "C:/repo/2.41.1",
      });
      await run(`labelById("releaseTitle").firstChild.data = "Upgrade to Antigravity 3.0.0-rc.2+9";
        labelById("releaseText").querySelector("strong") ?
          labelById("releaseText").querySelector("strong").firstChild.data = "3.0.0-rc.2+9" :
          labelById("releaseText").firstChild.data = ${JSON.stringify(announcement.replace("2.41.1","3.0.0-rc.2+9"))}`);
      assert.deepEqual(await snapshot({releaseTitle:1,releaseText:1}), {
        releaseTitle:title + "3.0.0-rc.2+9",releaseText:translated.replace("2.41.1","3.0.0-rc.2+9"),
      });
      await run('labelById("releaseTitle").closest("[data-testid=toast-notification]").remove()');
    }
    await run('labelById("tokenSmall").firstChild.data = "20000"; labelById("tokenTool").firstChild.data = "2000000"');
    assert.deepEqual(await snapshot({tokenSmall:1,tokenTool:1}), {tokenSmall:"20K",tokenTool:"2M"});
    await run(`labelById("tokenSummary").firstChild.data = "1000K";
      labelById("tokenBudget").firstChild.data = "9,999";
      labelById("tokenRules").title = "Rules: 1.5b tokens";
      labelById("tokenTool").firstChild.data = "999,950,000";`);
    assert.deepEqual(await snapshot({tokenSummary:1,tokenBudget:1,"tokenRules@title":1,tokenTool:1}), {
      tokenSummary:"1M / 1M Token",tokenBudget:"9,999 / 1M Token (5.9%)",
      "tokenRules@title":traditional?"規則占用 1.5B Token":"规则占用 1.5B Token",tokenTool:"1B",
    });
    await run(`document.body.insertAdjacentHTML("beforeend", '<div role="dialog"><span id="stopItems">Stop 2 items?</span>' +
      '<p id="recordings">This deletes 3 call recordings (12.5 MB) from your machine. You can’t undo this.</p>' +
      '<div id="protectedUpdate" data-testid="user-message">Upgrade to Antigravity 2.41.1</div>' +
      '<div id="unrelated">Upgrade to Antigravity someday</div></div>' +
      '<div role="tooltip" id="resetLater">You have used all of your 5-hour limit, it will fully refresh in 3 hours and 8 minutes.</div>')`);
    assert.deepEqual(await snapshot({stopItems:1,recordings:1,protectedUpdate:1,unrelated:1}), {
      stopItems:traditional?"要停止這 2 個項目嗎？":"要停止这 2 项吗？",
      recordings:traditional?"將從這部電腦刪除 3 段通話錄音（12.5 MB）。此操作無法復原。":"将从这台电脑中删除 3 段通话录音（12.5 MB）。此操作无法撤销。",
      protectedUpdate:"Upgrade to Antigravity 2.41.1", unrelated:"Upgrade to Antigravity someday",
    });
    assert.match(await run('labelById("resetLater").textContent'), /3 小[时時] 8 分[钟鐘][后後]/);
    console.log("PASS Antigravity 2.40 labels, release toasts, React updates, and protected content",locale);
  } finally {
    await send("Target.closeTarget", { targetId });
  }
}

