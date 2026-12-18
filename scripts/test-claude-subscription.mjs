// SPDX-License-Identifier: AGPL-3.0-only
import { test } from "node:test";
import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { Window } from "happy-dom";
import vm from "node:vm";
import path from "node:path";

const script = readFileSync(new URL("../crates/adapters/claude/src/subscription.js", import.meta.url), "utf8");
const formatter = readFileSync(new URL("../crates/adapters/claude/src/token_count.js", import.meta.url), "utf8");
const tick = () => new Promise(resolve => setTimeout(resolve, 25));

async function open(t, locale, options = {}) {
  const window = new Window({url: options.url ?? "https://claude.ai/new"});
  t.after(() => window.happyDOM.close());
  const { document, MutationObserver } = window;
  const pack = JSON.parse(readFileSync(process.env.CCA_PACK_DIR ?
    path.resolve(process.env.CCA_PACK_DIR, "claude." + locale + ".json") :
    new URL("../crates/foundation/i18n-pack/packs/claude." + locale + ".json", import.meta.url), "utf8"));
  const messages = pack.jsonCatalog;
  document.head.innerHTML = '<meta name="i18n-catalogs" data-i18n-catalogs="zh-Hans:abc.001,zh-Hant:def.002">';
  document.body.innerHTML = '<aside><span>最近使用</span><a href="/chat/example">最近使用</a></aside>' +
    '<button data-testid="model-selector-dropdown"><span>Sonnet 5.5</span><span>中等</span></button>' +
    '<div role="dialog"><h2>选择您的语言</h2><input placeholder="Search languages" value="选择您的语言"></div>';
  const requests = [];
  const fetch = async (url, flags) => {
    requests.push([url, flags]);
    if (!options.catalog) throw Error("cache miss");
    return {ok:true, headers:{get:()=>"application/json"},json: async () => options.catalog};
  };
  vm.runInNewContext(formatter + "\n(" + script + "\n)(locale, packed, dynamic)", {
    window, document, MutationObserver, locale, packed: JSON.stringify(messages), fetch,
    dynamic:options.dynamic,
    process: {isMainFrame: options.main !== false},
  });
  await tick();
  return {document, messages, requests, get: selector => document.querySelector(selector).textContent};
}

const locales = ["zh-CN", "zh-TW", "zh-HK"];
test("Claude uses the raw token count and promotes K/M/B at rounding boundaries", () => {
  const format = vm.runInNewContext(formatter + "\nccaClaudeTokenCount");
  for (const [value, label] of [[0, "0"], [9322, "9,322"], [9999, "9,999"], [10000, "10K"],
    [59000, "59K"], [58192, "58.2K"], [999949, "999.9K"], [999950, "1M"], [1000000, "1M"],
    [999950000, "1B"], [1500000000, "1.5B"]]) assert.equal(format(value), label);
});

for (const locale of locales) {
  test(locale + " removes only token classifiers and keeps precise counts in live readouts", async t => {
    const {document, get} = await open(t, locale);
    const classifier = locale === "zh-CN" ? "个" : "個";
    const unit = locale === "zh-CN" ? "万" : "萬";
    document.body.insertAdjacentHTML("beforeend",
      '<aside><span id="single">811 ' + classifier + ' token</span>' +
      '<span id="split"><b>20,000</b> ' + classifier + ' Token</span>' +
      '<span id="ratio">6,648 / 20,000 ' + classifier + ' Token (33.2%)</span>' +
      '<span id="context">已用 6%（5.9' + unit + ' / 100' + unit + ' ' + classifier + ' token）</span>' +
      '<span id="other">6,648 ' + classifier + '工具</span></aside>' +
      '<button id="refresh">9999' + classifier + 'Token</button>' +
      '<button id="code"><code>6,648 ' + classifier + ' Token</code></button>' +
      '<button id="phrase">每' + classifier + ' token 上限窗口</button>' +
      '<div id="plain">20,000 ' + classifier + ' Token</div>');
    await tick();
    assert.equal(get("#single"), "811 Token");
    assert.equal(get("#split"), "20K Token");
    assert.equal(get("#ratio"), "6,648 / 20K Token (33.2%)");
    assert.equal(get("#context"), "已用 6%（59K / 1M Token）");
    assert.equal(get("#other"), "6,648 " + classifier + "工具");
    assert.equal(get("#code"), "6,648 " + classifier + " Token");
    assert.equal(get("#phrase"), "每" + classifier + " token 上限窗口");
    assert.equal(get("#plain"), "20,000 " + classifier + " Token");
    const node = document.querySelector("#refresh").firstChild;
    assert.equal(node.data, "9,999 Token");
    node.data = "已使用 10,000/10億 " + classifier + " tokens";
    document.querySelector("#split b").firstChild.data = "6.648K";
    await tick();
    assert.equal(node.data, "已使用 10K/1B Token");
    assert.equal(get("#split"), "6,648 Token");
  });

  test(locale + " limits compact numbers to subscription token readouts and handles refresh", async t => {
    const {document, get} = await open(t, locale);
    const unit = locale === "zh-CN" ? "万" : "萬";
    document.body.insertAdjacentHTML("beforeend",
      '<aside><div><span>上下文</span><div><span id="total" class="tabular-nums">5.9' + unit + ' / 100' + unit + '</span></div>' +
      '<div><span>Messages</span><span id="row" class="tabular-nums">2.6' + unit + '</span><span id="rate" class="tabular-nums">2.6%</span></div>' +
      '<span id="exact" class="tabular-nums">9,322</span></div>' +
      '<div id="money" class="tabular-nums">1.2' + unit + '</div></aside>' +
      '<button id="explicit">10億 Token</button>' +
      '<div data-message-id="fixture"><button id="chat">10億 Token</button></div>');
    await tick();
    assert.equal(get("#total"), "59K / 1M");
    assert.equal(get("#row"), "26K");
    assert.equal(get("#rate"), "2.6%");
    assert.equal(get("#exact"), "9,322");
    assert.equal(get("#money"), "1.2" + unit);
    assert.equal(get("#chat"), "10億 Token");
    assert.equal(get("#explicit"), "1B Token");
    const row = document.querySelector("#row").firstChild;
    row.data = "90.8" + unit;
    await tick();
    assert.equal(row.data, "908K");
    row.data = "3,652";
    await tick();
    assert.equal(row.data, "3,652");
  });
}
// Only a complete legacy six-pack snapshot may omit the HK file. Never
// silently skip an incomplete nine-pack export or a missing built-in file.
const externalDir = process.env.CCA_PACK_DIR;
if (externalDir && !existsSync(path.resolve(externalDir, "claude.zh-HK.json"))) {
  const { files } = JSON.parse(readFileSync(path.resolve(externalDir, "manifest.json"), "utf8"));
  const slots = new Set(files.map(({ app, locale }) => app + "." + locale));
  if (files.length === 6 && ["claude", "codex", "antigravity"].every(app =>
    slots.has(app + ".zh-CN") && slots.has(app + ".zh-TW"))) {
    locales.pop();
    test.skip("zh-HK is not a separate pack in the legacy six-pack snapshot", () => {});
  }
}
const stream = '在屏幕上隐藏邮箱地址、付款设置和 API 密钥。此功能可能无法覆盖所有内容。 ' +
  '您的<a href="/settings/account">名字</a>、过往对话以及 Claude 打开的网站不会隐藏，您的' +
  '<a href="/settings/data-privacy-controls">城市</a>和<a href="/settings/capabilities?highlight=memory"><span>记忆</span></a>也可能仍会显示。';
const privacy = 'Anthropic 坚持透明的数据处理方式. 了解您在使用 Anthropic 产品时您的信息如何得到保护，并访问我们的' +
  '<a href="/center">隐私中心</a>和<a href="/policy">隐私政策</a>页面以了解更多详情。';
const packages = '允许 Claude 访问常用包管理器，以安装用于数据分析、可视化和文件处理的包和库。 ' +
  '<a href="/domains">查看包管理器域名</a>。请密切监控对话，因为这会带来<a href="/risk">安全风险</a>。';
const stripTags = text => text.replace(/<\/?\w+>/g, "");

const reviewed = JSON.parse(readFileSync(new URL("../crates/adapters/claude/src/subscription_dynamic.json", import.meta.url), "utf8"));
for (const locale of locales) {
  test(locale + " handles reviewed dynamic links, changing amounts, zero states and repeated names", async t => {
    const dynamic = {
      ...reviewed,
      "8RUEd6u5nK":["{count, number} selected. <link>Retry loading</link> to enable select-all."],
      "dkucOJblFB":["{added, plural, =0 {No plugins were added.} one {<b># plugin added</b> — <a>view it in Plugins</a>.} other {<b># plugins added</b> — <a>view them in Plugins</a>.}}"],
      "hLMFC2cHmv":["Your {github} connection stopped working. <link>Reconnect {github}</link> to load your repositories."],
    };
    const {document, messages:m} = await open(t,locale,{dynamic});
    assert.equal(Object.keys(reviewed).length,154);
    for (const id of Object.keys(reviewed)) assert.match(m[id],/\{\w+/);
    const box = document.querySelector('[role="dialog"]');
    const input = '1,234 selected. <a href="/load">Retry loading</a> to enable select-all.';
    box.innerHTML = '<p>' + input + '</p><p>No plugins were added.</p>' +
      '<p><b>27 plugins added</b> — <a href="/plugins">view them in Plugins</a>.</p>' +
      '<p>Your Foo connection stopped working. <a href="/repo">Reconnect Bar</a> to load your repositories.</p>' +
      '<div data-message-id="1">' + input + '</div><div contenteditable="true">' + input + '</div>';
    const [count,zero,many,repeat,user,editor] = box.children;
    const anchor = count.querySelector("a");
    const translated = value => stripTags(m["8RUEd6u5nK"].replace("{count, number}",value));
    const untouched = repeat.textContent;
    await tick();
    assert.equal(count.textContent,translated("1,234"));
    assert.equal(zero.textContent,m.dkucOJblFB.match(/=0 \{([^}]+)\}/)[1]);
    assert.match(many.textContent,/27/);
    assert.equal(many.querySelector("a").textContent,m.dkucOJblFB.match(/<a>([^<]+)<\/a>/)[1]);
    assert.equal(repeat.textContent,untouched);
    for (const el of [user,editor]) assert.equal(el.innerHTML,input);
    for (const value of ["2","09","32"]) {
      count.firstChild.data=value+" selected. ";
      await tick();
      assert.equal(count.textContent,translated(value));
      assert.equal(anchor,count.querySelector("a"));
      assert.equal(anchor.getAttribute("href"),"/load");
    }
    count.firstChild.data="bad selected. ";
    await tick();
    assert.equal(count.innerHTML,input.replace("1,234","bad"));
    repeat.querySelector("a").firstChild.data="Reconnect Foo";
    await tick();
    assert.equal(repeat.textContent,stripTags(m.hLMFC2cHmv.replaceAll("{github}","Foo")));
  });

  test(locale + " matches selectors by branch name and keeps unknown variants intact", async t => {
    const catalog = {
      "+kt/K7MgfU":"已達{period, select, monthly {每月} weekly {每週} daily {每日} other {}}限額。<link>查看用量</link>，{time} 重設。",
      "V0qffLL3M0":"已申請，<link>付款</link>將於 {newTime} 到期。",
    };
    const {document,messages:m} = await open(t,locale,{dynamic:reviewed,catalog});
    const box=document.querySelector('[role="dialog"]');
    const invalid='已申請，<a href="/billing">付款</a>將於 12:05 到期。';
    box.innerHTML='<p>已達每週限額。<a href="/usage">查看用量</a>，15:32 重設。</p><p>'+invalid+'</p>';
    await tick();
    const target=m["+kt/K7MgfU"];
    const weekly=target.match(/weekly \{([^}]+)\}/)[1];
    assert.equal(box.firstChild.textContent,stripTags(target.replace(/\{period,.*?other \{\}\}/,weekly).replace("{time}","15:32")));
    assert.equal(box.lastChild.innerHTML,invalid);
  });
}

for (const locale of locales) {
  test(locale + " preserves live linked paragraphs, actions, updates and protected content", async t => {
    const {document, messages:m} = await open(t,locale);
    const dialog = document.createElement("section");
    dialog.setAttribute("role","dialog");
    dialog.innerHTML = '<p>' + stream + '</p><p>' + privacy + '</p><p>' + packages + '</p>' +
      '<p>永久删除 Anthropic 服务器端存储的您的 Claude Code 会话副本。存储在您计算机本地的会话不受影响。云端会话需<a href="/sessions">单独管理</a>。</p>' +
      '<p>允许使用您的对话和编程会话来训练和改进 Anthropic AI 模型。<a href="/more">了解更多</a>。</p>' +
      '<div data-message-id="1">' + stream + '</div><div contenteditable="true">' + packages + '</div>' +
      '<div data-testid="project-name">' + privacy + '</div>';
    const anchors = [...dialog.querySelectorAll("a")];
    const original = anchors.map(a=>a.outerHTML);
    const protectedText = [...dialog.querySelectorAll("div")].map(n=>n.innerHTML);
    const [first,info,network,sessions,training] = dialog.querySelectorAll("p");
    const text = first.firstChild;
    let clicks = 0;
    anchors[1].addEventListener("click",e=>{ e.preventDefault(); clicks++; });
    document.body.append(dialog);
    await tick();
    assert.equal(first.firstChild,text);
    assert.match(first.textContent, locale === "zh-CN" ? /你的名字.*你的城市和记忆/ : /你的名字.*你的城市和記憶/);
    if (locale === "zh-HK") assert.match(first.textContent,/屏幕.*電郵/);
    if (locale === "zh-TW") assert.match(first.textContent,/螢幕.*電子郵件/);
    assert.equal(info.textContent,m["N+DBSPunXe"]+"。"+m["4Ra8/3GqME"].replace("{privacyCenter}",m.Pz6nDtMica).replace("{privacyPolicy}",m["7T97iMzMBM"]));
    assert.equal(network.textContent,stripTags(m["T/mYgn/tX0"]));
    assert.equal(sessions.textContent,stripTags(m["+thx9BbGTB"]));
    assert.equal(training.textContent,stripTags(m["zI4J/bY/sY"]));
    assert.deepEqual([...dialog.querySelectorAll("div")].map(n=>n.innerHTML),protectedText);
    for (const [i,a] of [...dialog.querySelectorAll("a")].entries()) {
      assert.equal(a,anchors[i]);
      assert.equal(a.getAttribute("href"),original[i].match(/href="([^"]+)"/)[1]);
    }
    anchors[1].click();
    assert.equal(clicks,1);
    const end = first.lastChild;
    end.data = "一条其他说明";
    await tick();
    assert.ok(first.textContent.includes("您的名字"));
    assert.ok(first.textContent.endsWith("一条其他说明"));
    end.data = "也可能仍会显示。";
    await tick();
    assert.ok(first.textContent.includes("你的名字"));
    network.innerHTML = packages;
    await tick();
    assert.equal(network.textContent,stripTags(m["T/mYgn/tX0"]));
  });
}

for (const locale of locales) {
  test(locale + " keeps external help icons, nested links and sibling controls intact", async t => {
    const {document, messages:m} = await open(t,locale);
    const dialog = document.querySelector('[role="dialog"]');
    const icon = '<svg aria-hidden="true"><title>External</title></svg>';
    const body = '使用您所在的城市或地区来改善产品体验。';
    const row = '<button role="switch">位置</button><span>' + body +
      '</span><span><a href="/help">了解更多' + icon + '</a></span>';
    dialog.innerHTML = '<div>' + row + '</div>' +
      '<p>在<a href="/aup">Anthropic 的准则' + icon + '</a>范围内，Claude 会在此账户及您所有关联账户的对话和 Cowork 中记住这些指令。' +
      '<span role="link">了解更多<span class="sr-only">opens in browser</span></span></p>' +
      '<section>允许 Claude 从您的对话中生成记忆。</section>' +
      '<fieldset>' + row.replace("了解更多","其他") + '</fieldset>' +
      '<article><p>' + body + '</p><p><a href="/help">了解更多</a></p></article>';
    const [city, instructions, memory, other, separated] = dialog.children;
    const a = city.querySelector("a");
    const visible = el => el.textContent.replaceAll("External","").replace("opens in browser","");
    await tick();
    assert.equal(visible(city),"位置" + stripTags(m.kqcCIkBixG));
    assert.equal(visible(instructions),stripTags(m.pXnYFOsv9N));
    assert.equal(memory.textContent,m["6kmPfuJvPK"]);
    assert.equal(visible(other),"位置" + body + "其他");
    assert.equal(visible(separated),body + "了解更多");
    assert.equal(a.querySelector("title").textContent,"External");
    assert.equal(instructions.querySelector(".sr-only").textContent,"opens in browser");
    a.firstChild.data = "其他";
    await tick();
    assert.equal(visible(city),"位置" + body + "其他");
    a.firstChild.data = "了解更多";
    await tick();
    assert.equal(visible(city),"位置" + stripTags(m.kqcCIkBixG));
    assert.equal(a,city.querySelector("a"));
    assert.equal(a.getAttribute("href"),"/help");
  });
}

for (const locale of locales) {
  test(locale + " keeps mixed emphasis, inline icons and expanded privacy links in place", async t => {
    const catalog = {
      fmnFUSPhuc:"角色类型为<b>自定义</b>。请查看<membersLink>成员</membersLink>和<helpLink>权限</helpLink>。",
      "6yQiJRpovh":"<bold>审批提示</bold>请打开<plus></plus>菜单。<link>安全提示</link>",
    };
    const {document, messages:m} = await open(t,locale,{catalog});
    const dialog = document.querySelector('[role="dialog"]');
    const control = '您可以掌控自己的对话数据，并随时在<a href="/settings/data-privacy-controls">隐私设置</a>中更改偏好设置';
    const withIcon = '<strong>审批提示</strong>请打开<svg aria-hidden="true"></svg>菜单。<a href="/safe">安全提示</a>';
    dialog.innerHTML = '<ul><li>' + control + '</li></ul>' +
      '<p>角色类型为<b>自定义</b>。请查看<a href="/members">成员</a>和<a href="/help">权限</a>。</p>' +
      '<p>' + withIcon + '</p><p>' + withIcon.replace(/<svg.*?<\/svg>/,"") + '</p>';
    const [privacyList, roles, warning, missingIcon] = dialog.children;
    const icon = warning.querySelector("svg");
    const links = [...dialog.querySelectorAll("a")];
    await tick();
    assert.equal(privacyList.textContent,stripTags(m.SxQIs7gF67));
    assert.equal(roles.textContent,stripTags(m.fmnFUSPhuc));
    assert.equal(roles.querySelector("b").textContent,m.fmnFUSPhuc.match(/<b>(.*?)<\/b>/)[1]);
    assert.equal(warning.textContent,stripTags(m["6yQiJRpovh"]));
    assert.equal(missingIcon.textContent,"审批提示请打开菜单。安全提示");
    assert.equal(warning.querySelector("svg"),icon);
    assert.equal(icon.textContent,"");
    assert.equal(warning.querySelector("a").getAttribute("href"),"/safe");
    assert.equal(links.length,5);
    links.forEach((a,i)=>assert.equal(dialog.querySelectorAll("a")[i],a));
    privacyList.innerHTML = "<li>" + control + "</li>";
    await tick();
    assert.equal(privacyList.textContent,stripTags(m.SxQIs7gF67));
  });
}

test("cached linked IDs require identical boundaries, unique meaning and matching tag order", async t => {
  const source = "修改之前请先查看您的<link>设置说明</link>";
  const {document,messages:m} = await open(t,"zh-CN",{catalog:{
    "0Jh6jsTpeC":source,
    "T/mYgn/tX0":"推荐先读<b>安全</b>和<a>域名</a>说明",
    "+thx9BbGTB":"重复文案<link>查看</link>", "86giQGAK0E":"重复文案<link>查看</link>",
    "zI4J/bY/sY":"有{count}条<learnMoreLink>说明</learnMoreLink>",
  }});
  const node = document.createElement("div");
  node.setAttribute("role","alert");
  node.innerHTML='<p>修改之前请先查看您的<a href="/settings">设置说明</a></p>' +
    '<p>修改之前请先查看<a href="/settings">您的设置说明</a></p>' +
    '<p>推荐先读<a href="/risk">安全</a>和<a href="/domain">域名</a>说明</p>' +
    '<p>重复文案<a href="/different">查看</a></p><p>有3条<a href="/more">说明</a></p>' +
    '<p>修改之前请先查看您的<a href="/settings" translate="no">设置说明</a></p>';
  const [match,...unchanged] = node.querySelectorAll("p");
  const before = unchanged.map(p=>p.innerHTML);
  document.body.append(node);
  await tick();
  assert.equal(match.textContent,stripTags(m["0Jh6jsTpeC"]));
  assert.deepEqual(unchanged.map(p=>p.innerHTML),before);
});

test("missing sibling text, multiline links and settings paths keep their click targets", async t => {
  const {document,messages:m} = await open(t,"zh-CN",{catalog:{
    SxQIs7gF67:"控制对话数据，请前往<privacySettingsPage>隐私设置</privacySettingsPage>",
    "7qU7P9ErV3":"无法恢复发送。\n请<link>联系技术支持</link>。",
  }});
  const menu = document.createElement("div");
  menu.setAttribute("role","dialog");
  menu.innerHTML = '<p>控制对话数据，请前往<a href="/p">隐私设置</a></p>' +
    '<p>无法恢复发送。\n请<a href="/s">联系技术支持</a>。</p>' +
    '<p>Find it in <a href="/c">Settings &gt; Capabilities</a>.</p>' +
    '<p>You can also open Claude <a href="/b">in your browser</a>.</p>';
  document.body.append(menu);
  await tick();
  const rows = menu.querySelectorAll("p");
  ["SxQIs7gF67","7qU7P9ErV3","dkGD/7G772","ZH6tk+i+u/"].forEach((id,i) => {
    assert.equal(rows[i].textContent,stripTags(m[id]));
    assert.ok(rows[i].querySelector("a").textContent.trim());
  });
  const a = rows[0].querySelector("a");
  for (let i = 0; i < 3; i++) {
    a.firstChild.data = "不同的链接";
    await tick();
    assert.equal(rows[0].textContent,"控制对话数据，请前往不同的链接");
    a.firstChild.data = "隐私设置";
    await tick();
    assert.equal(rows[0].textContent,stripTags(m.SxQIs7gF67));
    assert.equal(rows[0].childNodes.length,3);
  }
});

for (const locale of locales) {
  test(locale + " shares model descriptions and whole settings labels without editing free text", async t => {
    const {document, get, messages:m} = await open(t,locale);
    const notice = m["+0swYPkBoH"].replaceAll("你","您");
    document.body.insertAdjacentHTML("beforeend",
      '<div role="menu"><span>应对您最艰巨的挑战</span><span>适用于复杂工作和日常任务</span>' +
      '<span>处理较简单任务时效率最高</span><span>速度最快，适合快速解答</span></div>' +
      '<div role="dialog"><label>在此应用中用您的名字问候您</label><label>' + notice + '</label>' +
      '<p>您登录时，我们会向您的手机发送一条验证码短信，以确认是您本人。</p>' +
      '<span data-testid="project-name">' + notice + '</span><span>示例 ' + notice + '</span></div>');
    await tick();
    assert.equal(get('[role="menu"]'), ["Yrtr74Rv+h","XBURx2a572","EGP6HJPOg+","n6XZvuhMVT"].map(k=>m[k]).join(""));
    assert.doesNotMatch(get('[role="menu"]'), /快速回答最快/);
    assert.equal(get('label'), m.SGBkQO2soY);
    assert.equal(get('label + label'), m["+0swYPkBoH"]);
    assert.match(get('p'), locale === "zh-HK" ? /短訊/ : locale === "zh-TW" ? /簡訊/ : /短信/);
    assert.equal(get('[data-testid="project-name"]'), notice);
    assert.equal(get('[data-testid="project-name"] + span'), "示例 " + notice);
  });

  test(locale + " keeps desktop controls aligned after menus reopen and text refreshes", async t => {
    const {document, get, messages:m} = await open(t,locale);
    assert.equal(get("aside span"),m["6W6J8R4wBp"]);
    assert.equal(get("aside a"),"最近使用");
    assert.equal(get("button"),"Sonnet 5.5中");
    assert.equal(get("h2"),m.qapewxNreP);
    assert.equal(document.querySelector("input").placeholder,m.tKyNd4FSb5);
    assert.equal(document.querySelector("input").value,"选择您的语言");
    document.body.insertAdjacentHTML("beforeend",
      '<span elementtiming="composer-placeholder-text">今天有什么可以帮您？</span>' +
      '<div contenteditable="true"><span class="text-placeholder">今天有什么可以帮您？</span></div>' +
      '<div role="dialog"><label>您的 Claude</label></div>');
    await tick();
    const hint = document.querySelector("[elementtiming]");
    assert.equal(hint.textContent,m.WkwfXMk247);
    assert.equal(get("span.text-placeholder"),"今天有什么可以帮您？");
    assert.equal(get("label"),m.lm0lb3nOJM);
    hint.firstChild.data = "输入 / 使用 Skills";
    await tick();
    assert.equal(hint.textContent,m.uSmGqlwE3c);
    const subtree = document.createElement("div");
    for (let attempt=0;attempt<3;attempt++) {
      subtree.innerHTML = '<div role="menu"><span>思考强度</span><span>低</span><span>中等</span><span>高</span><span>超高</span><span>最高</span></div>' +
        '<div role="tooltip">使用“最高”思考强度时，Claude 会思考更长时间，用量可能达到“中等”的 5 倍或更多。</div>' +
        '<div role="menu"><span>中等</span><span>最高</span><span>Max</span></div>' +
        '<div role="alert"><span>您的 Artifacts</span><code>您的 Artifacts</code></div>' +
        '<div role="dialog"><div data-message-id="x"><button>最近使用</button></div><div contenteditable="true">最近使用</div></div>';
      document.body.append(subtree);
      await tick();
      assert.equal(get('[role=menu]'),m["VKZ/U8vAsk"]+"低中高超高"+m["vWw9vwL+Z/"]);
      assert.equal(get('[role=menu]:nth-child(3)'),"中等最高Max");
      assert.ok(get("[role=tooltip]").includes(m["vWw9vwL+Z/"]));
      assert.match(get("[role=tooltip]"), /“中”的 5 倍/);
      assert.equal(get("[role=alert] span"),m.uXuatGnu7Q);
      assert.equal(get("code"),"您的 Artifacts");
      assert.equal(get("[data-message-id] button"),"最近使用");
      assert.equal(subtree.querySelector("[contenteditable]").textContent,"最近使用");
      subtree.querySelector("[role=tooltip]").firstChild.data = "Claude 在使用新工具或打开新网站前会先征求您的同意。";
      await tick();
      assert.equal(get("[role=tooltip]"),m["eCi+UKsOdD"]);
      subtree.remove();
    }
  });
}
test("unique static IDs only, no remote fallback or cookies", async t => {
  const {requests,document,get,messages} = await open(t,"zh-CN", {catalog:{
    YVXWp9mhN2:"账号设置选项", "6W6J8R4wBp":"重复的标签", "pFK6bJU0EM":"重复的标签", "9yxvA9+l6B":"{count} 种模型",
  }});
  assert.equal(requests.length,1);
  const [url, config] = requests[0];
  assert.equal(url, "/i18n/zh-Hans.json?v=abc");
  assert.equal(config.credentials,"omit");
  assert.equal(config.cache,"only-if-cached");
  assert.equal(config.mode,"same-origin");
  assert.equal(config.redirect,"error");
  document.body.insertAdjacentHTML("beforeend",'<div role="menu"><span>账号设置选项</span><span>重复的标签</span><span>{count} 种模型</span></div><p>账号设置选项</p>');
  await tick();
  assert.equal(get("[role=menu]"),messages.YVXWp9mhN2+"重复的标签{count} 种模型");
  assert.equal(get("p"),"账号设置选项");
});
test("no changes in gateway, frames or untrusted origins",async t => {
  for (const options of [{url:"app://localhost/"},{url:"https://claude.ai.example/"},{main:false}]) {
    const {requests,get} = await open(t,"zh-CN",options);
    assert.equal(get("h2"),"选择您的语言");
    assert.equal(requests.length,0);
  }
});
