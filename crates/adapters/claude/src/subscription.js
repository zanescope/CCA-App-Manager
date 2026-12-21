// SPDX-License-Identifier: AGPL-3.0-only
function alignClaudeSubscription(locale, packed, dynamic) {
  "use strict";
  dynamic ??= {};
  if (typeof window === "undefined" || window !== window.top ||
      window.location.origin !== "https://claude.ai" ||
      (typeof process !== "undefined" && process.isMainFrame === false)) return;

  const messages = JSON.parse(packed);
  // Keep rich messages out of single-node lookups, even on a cache miss.
  const linked = new Map();
  for (const [id, text] of Object.entries(messages)) {
    if (!/[<>{}]/.test(text)) continue;
    linked.set(id, text);
    delete messages[id];
  }
  const traditional = locale !== "zh-CN";
  const effort = messages["VKZ/U8vAsk"] || "思考深度";
  const medium = messages.ovJ26CKo4Q || "中";
  const max = messages["vWw9vwL+Z/"] || (traditional ? "極致" : "极致");
  const labels = new Map();
  // Recorded desktop labels also work when the browser evicts its static catalog.
  // Reuse the gateway pack by ID, including regional wording and custom packs.
  const aliases = [
    ["6W6J8R4wBp", "最近使用", "最近使用的項目", "Recents"],
    ["pFK6bJU0EM", "查看全部", "View all"],
    ["Zo4PPW1NcU", "新建", "New"], ["Y0Qk3G3YLT", "新聊天", "New chat"],
    ["Ajmo+3Cu3b", "新会话", "新增工作階段", "New session"],
    ["cXAlMRerxW", "已安排", "已排程", "定时任务", "Scheduled"],
    ["Fx/koR/KTo", "自定义", "自訂", "Customize"],
    ["ZyeSJ636EX", "搜索", "搜尋", "Search"],
    ["OExd26OjIX", "您的资料库", "您的資料庫", "Your library"],
    ["PJvuFQYoEt", "项目", "Projects"], ["CZ3MZOPau7", "创建项目", "New project"],
    ["C1IFDydllb", "搜索项目", "Search projects"], ["hX5PAbCTOR", "没有找到结果", "No results found"],
    ["+9Y66VlT9i", "移动到项目", "Move to project"], ["VTbz0vOf5i", "添加到项目", "Add to project"],
    ["2hs2hh5rQS", "重新命名", "Rename"], ["NOMnBofwOT", "存档", "Archive"],
    ["AJ2W7itqO2", "固定", "Pin"], ["8neOu1Cr/o", "取消固定", "Unpin"],
    ["S9QfSa2ekQ", "加星", "Star"], ["Y5zRLWgCMP", "移除星标", "Unstar"],
    ["+NKXmDlR3h", "删除", "Delete"], ["GbG5yHYTaV", "复制链接", "Copy link"],
    ["b2WfwmtX9G", "在新窗口打开", "Open in new window"],
    ["dmmiMWuMp9", "添加文件或图片", "Add files or photos"], ["xrAjmQ72mN", "添加文件", "Add files"],
    ["psdZBxJZmx", "探索", "Explore"], ["g53QZViZtq", "插件", "Plugins"],
    ["riw/yc06Nq", "测试版", "測試版", "Beta"],
    ["D1BzDeQmGn", "聊天", "Chat"], ["Xvz6LciDhj", "项目", "Project"],
    ["Ug9lgdRJy3", "所有对话", "所有對話", "All chats"],
    ["mO+Q7HMfkc", "搜索聊天和项目", "搜尋聊天和專案", "Search conversations and projects"],
    ["WkwfXMk247", "今天有什么可以帮您？", "今天有什麼可以幫您？", "How can I help you today?"],
    ["uSmGqlwE3c", "输入 / 使用 Skills", "輸入 / 使用 Skills", "Type / for skills"],
    ["Xx0WZVz8QS", "发送消息", "Send message"], ["+EO4GysxZk", "使用语音模式", "Use voice mode"],
    ["ZPwwWsc6Zx", "上传", "Upload"], ["uXuatGnu7Q", "您的 Artifacts", "你的 Artifacts", "Your artifacts"],
    ["5Vqv2b7UlY", "设计系统", "Design systems"], ["XWLGI2q39q", "记忆", "Memory"],
    ["v7MnWPl5dR", "管理记忆", "Manage memory"], ["alWu/MbgXB", "添加", "Add"],
    ["WxgvDN+gLr", "指令", "Instructions"], ["9yxvA9+l6B", "更多模型", "More models"],
    ["M59JhXXku8", "手动", "Manual"], ["WuSMZ8CGlY", "自动", "Auto"],
    ["YY71WrVlRe", "推荐", "Recommended"],
    ["eCi+UKsOdD", "Claude 在使用新工具或打开新网站前会先征求您的同意。",
      "Claude 在使用新工具或開啟新網站前會先徵求您的同意。", "Claude asks before using new tools or opening new sites."],
    ["qapewxNreP", "选择您的语言", "選擇您的語言", "Choose your language"],
    ["tKyNd4FSb5", "搜索语言", "搜尋語言", "Search languages"],
    ["YVXWp9mhN2", "设置", "Settings"], ["ke/5wpsWdJ", "语言", "Language"],
    ["1iEPTMDqmi", "通用", "一般", "General"], ["0lEcM8F4JM", "个人档案", "Profile"],
    ["425j3tqreP", "账户", "帳戶", "Account"], ["0WbJ1ev/2x", "账单", "Billing"],
    ["2GURQYNPp3", "外观", "Appearance"], ["2gBYQxSkhh", "功能", "Capabilities"],
    ["2mMJRvsAg1", "连接器", "Connectors"], ["cqx+RdJnHp", "管理连接器", "Manage connectors"],
    ["cXBJ7U9LBe", "隐私", "Privacy"], ["Q4G5ilVItO", "使用量", "Usage"],
    ["FPnHc0qzyT", "升级套餐", "升級方案", "Upgrade plan"],
    ["vr6pnvzyLT", "获取应用和扩展", "Get apps and extensions"],
    ["PlBReUqqzW", "退出登录", "Log out"], ["vzYPVXl4by", "快捷键", "Keyboard shortcuts"],
    ["SENRqussKY", "帮助", "Help"], ["3Rx6Qo1x+1", "高级", "Advanced"],
    ["4y2UBJcE3C", "通知", "Notifications"], ["2tB0ClUNML", "扩展程序", "Extensions"],
    ["SR19nKO/BD", "桌面应用程序", "Desktop app"], ["OWQL/WLsDN", "数据控制", "Data controls"],
    ["9PklHUJkYR", "编辑资料", "Edit profile"], ["XN3dMpQHE9", "Claude 应该如何称呼您？", "Claude 该如何称呼您？", "What should Claude call you?"],
    ["lm0lb3nOJM", "您的 Claude", "Your Claude"], ["6LX9LX7a4G", "您从事什么工作？", "您從事什麼工作？", "What kind of work do you do?"],
    ["x2p1gXpBCr", "您已登录的位置", "您已登入的位置", "Where you’re logged in"],
    ["yk4PT9S4sc", "全名", "Full name"], ["Pe0ogRZhIF", "主题", "Theme"],
    ["ZHco1GSUHH", "界面字体", "Interface font"], ["s6OueH6eJQ", "回复字体", "Response font"],
    ["vc8werC57E", "对话记录宽度", "Transcript width"], ["fgCBG8/Fm+", "辅助功能", "Accessibility"],
    ["iueFSmCzoA", "动效", "動效", "Motion"], ["EZ5C0tJomr", "对比度", "Contrast"],
    ["k3lHIe5kUj", "发送消息时滚动到底部", "Scroll to the bottom on send"],
    ["Z9+zmnBYUw", "动态对话（虚拟化）", "Dynamic conversations (virtualization)"],
    ["fDAWVNxxrV", "两步验证", "Two-step verification"],
    ["N+DBSPunXe", "Anthropic 坚持透明的数据处理方式", "Anthropic 堅持透明的資料處理方式", "Anthropic believes in transparent data practices"],
    ["iV0oPIVfcm", "Claude 可以查看和控制您允许的应用。", "Claude 可以查看及控制您允許的應用程式。", "Claude can see and control the apps you allow."],
    ["6kmPfuJvPK", "允许 Claude 从您的对话中生成记忆。", "允許 Claude 從您的對話中產生記憶。", "Allow Claude to generate memory from your chats."],
    ["Kz1A6eackt", "让 Claude 在您的对话旁边的独立窗口中打开代码、文档和设计。", "讓 Claude 在您的對話旁邊的獨立視窗中開啟程式碼、文件和設計。"],
    ["uqoZF1F2kN", "关闭此选项后，将停留在您当前阅读的位置。", "關閉此選項後，將停留在您目前閱讀的位置。"],
    ["u1O6SjuRPB", "接收提醒，暂时离开 Claude 休息一下。您可以随时推迟提醒或调整提醒时间。", "接收提醒，暫時離開 Claude 休息一下。您可以隨時延後提醒或調整提醒時間。"],
    ["dZeZra1D4S", "为 Claude 设置时间限制。您可以随时关闭提示或进行调整。", "為 Claude 設定時間限制。您可以隨時關閉提示或進行調整。"],
    ["MwKpsRkb+p", "回顾一下您用 Claude 做了什么，以及您是如何与 Claude 互动的。", "回顧一下您用 Claude 做了什麼，以及您是如何與 Claude 互動的。"],
    ["pvsYTc0TOp", "从对话生成记忆", "從對話產生記憶", "Generate memory from chats"],
    ["iDIt0MHqli", "将您的记忆下载为包含 Markdown 文件的 .zip 压缩包。", "將您的記憶下載為包含 Markdown 檔案的 .zip 壓縮檔。"],
    ["gIGo4sZfJd", "Claude 能理解您的代码库，帮助您更快地构建、调试和发布。升级您的套餐即可开始使用。", "Claude 能理解您的程式碼庫，協助您更快地建置、偵錯和發佈。升級您的方案即可開始使用。"],
    ["/xms022E2F", "Anthropic 会在您提出请求后及时删除您的数据，但涉及安全违规的内容或您通过反馈分享的对话除外。"],
    ["ks247PNnHk", "Anthropic 可能会对经汇总和匿名化处理的数据进行分析，以了解人们如何使用 Claude。"],
    ["GqK8VK+v6h", "Anthropic 可能会提供更多功能，这将使我们能够收集和使用您的更多数据。您始终拥有控制权，可以在账户设置中关闭这些功能。"],
    ["9Yl90iXWwx", "Anthropic 可能会将您的电子邮箱用于账户验证、计费，以及由 Anthropic 发起的沟通和营销（例如介绍新产品和新功能的邮件）。"],
    ["oKm0eqyMCh", "经您许可，我们将使用您的对话和编程会话来训练和改进我们的 AI 模型。这有助于我们 1) 改进 AI 模型，使 Claude 对每个人都更有帮助、更准确；2) 开发更稳健的防护措施，以防止有害输出。"],
    ["SGBkQO2soY", "在此应用中用您的名字问候您", "在此應用程式中用您的名字問候您", "在此應用程式中以您的名字問候您", "Greet you by name in this browser or app."],
    ["Yrtr74Rv+h", "应对您最艰巨的挑战", "應對您最艱鉅的挑戰", "應對您最艱巨的挑戰", "For your toughest challenges"],
    ["XBURx2a572", "适用于复杂工作和日常任务", "適用於複雜工作和日常任務", "For complex work and everyday tasks"],
    ["EGP6HJPOg+", "处理较简单任务时效率最高", "處理較簡單任務時效率最高", "Most efficient for simpler tasks"],
    ["4EGZ/Kv9qH", "处理日常任务时效率最高", "處理日常任務時效率最高", "Most efficient for everyday tasks"],
    ["n6XZvuhMVT", "速度最快，适合快速解答", "速度最快，適合快速解答", "Fastest for quick answers"],
    ["ye9sGm7rX3", "Ship features, not lines"],
    ["+G35mRWa75", "展开侧边栏", "Open sidebar"], ["HyS0qpbEJw", "收起侧边栏", "Close sidebar"],
    ["The8hwLUFg", "切换侧栏", "Toggle sidebar"], ["orvpWhO3rI", "后退", "Go back"],
    ["nSRxtmI8pK", "前进", "Go forward"], ["ZzNR95yDVZ", "重试", "Try again"],
    ["BwZb5mni5x", "获取 Claude Code", "Get Claude Code"],
  ];
  for (const [id, ...variants] of aliases) {
    if (messages[id]) for (const v of variants) labels.set(v, messages[id]);
  }
  // Subscription-only SMS explanation, no corresponding gateway control.
  const sms = locale === "zh-HK" ? "登入時，我們會向你的手機發送驗證碼短訊，以確認你的身分。" :
    traditional ? "登入時，我們會傳送驗證碼簡訊到你的手機，以確認你的身分。" :
    "登录时，我们会向你的手机发送验证码短信，以确认你的身份。";
  labels.set("您登录时，我们会向您的手机发送一条验证码短信，以确认是您本人。", sms);
  labels.set("您登入時，我們會向您的手機發送一則驗證碼簡訊，以確認是您本人。", sms);
  const memoryImport = locale === "zh-HK" ?
    "從其他 AI 供應商匯入相關背景資料和數據。你可以用我們提供的提示詞，從另一個帳戶取得記憶。" :
    traditional ? "從其他 AI 供應商匯入相關背景資訊和資料。你可以用我們提供的提示詞，從另一個帳號取得記憶。" :
    "将其他 AI 提供商的相关上下文和数据导入 Claude。你可以用我们提供的提示词，从另一个账号获取记忆。";
  labels.set("将其他 AI 提供商的相关上下文和数据导入 Claude。我们会提供一个提示词，您可以用它从您的另一个账户中获取记忆。", memoryImport);
  labels.set("將其他 AI 供應商的相關上下文和資料匯入 Claude。我們會提供一個提示詞，您可以用它從您的另一個帳戶中取得記憶。", memoryImport);
  // Only accept a complete, known gateway label. A conflicting formal label
  // in the same pack takes precedence. Never rewrite pronouns in free text.
  const known = new Set(Object.values(messages));
  const formal = new Map();
  for (const text of known) {
    if (text.length < 4 || text.length > 90 || !text.includes("你") || /[您{}<>\r\n]/.test(text)) continue;
    const variant = text.replaceAll("你", "您");
    if (!known.has(variant) && !labels.has(variant)) formal.set(variant, text);
  }

  const model = '[data-testid="model-selector-dropdown"],[data-testid="model-selector-note"]';
  const popup = '[role="menu"],[role="listbox"],[role="tooltip"],[data-radix-popper-content-wrapper],[data-floating-ui-portal]';
  const ui = model + "," + popup + ',button,[role="button"],[role="menuitem"],[role="tab"],[role="option"],[role="alert"],[role="status"],[role="dialog"],[role="alertdialog"],[data-testid*="toast"],[data-placeholder],nav,aside,header,label,legend,summary,h1,h2,h3';
  const protectedArea = 'script,style,pre,code,kbd,textarea,input,select,option,svg,[contenteditable]:not([contenteditable="false"]),[role="textbox"],[data-message-id],[data-testid*="user-message"],[data-testid*="assistant-message"],[data-testid*="chat-history"],[data-testid*="conversation-title"],[data-testid*="project-name"],[data-testid*="file-name"],[data-is-streaming],.prose,.font-claude-response,.font-user-message,a[href*="/chat/"],a[href*="/project/"],a[href*="/code/"],[translate="no"]';
  const hint = '[elementtiming="composer-placeholder-text"],span.text-placeholder,[data-placeholder-label],[data-placeholder-fit-probe]';
  const attrs = ["aria-label", "title", "placeholder", "aria-placeholder", "data-placeholder", "data-placeholder-label", "data-placeholder-fit-probe"];
  const owned = new WeakMap();
  // A signature contains every literal and every clickable caption, in order.
  // Only flat markup qualifies. Never parse user HTML.
  const normalize = s => s.replace(/[\u200b\u200e\u200f\u2066-\u2069]/g, "").replace(/\s+/g, " ").trim();
  const keyFor = parts => JSON.stringify(parts.map(normalize));
  const rules = new Map();
  const settingsRows = new Map();
  const slots = {privacyCenter:"Pz6nDtMica", privacyPolicy:"7T97iMzMBM"};
  function template(value, catalog = messages) {
    if (typeof value !== "string" || value.length > 1400) return;
    const text = value.replace(/\{(privacyCenter|privacyPolicy)\}/g, (raw, tag) => {
      const name = catalog[slots[tag]];
      return name && !/[<>{}]/.test(name) ? "<" + tag + ">" + name + "</" + tag + ">" : raw;
    });
    const parts = [], names = [];
    let at = 0;
    for (const match of text.matchAll(/<([A-Za-z]\w{0,47})>([^<{}]*)<\/\1>/g)) {
      const gap = text.slice(at, match.index);
      const emptyIcon = (match[1] === "plus" || match[1] === "br") && match[2] === "";
      if (/[<>{}]/.test(gap) || (!emptyIcon && !match[2].trim()) || names.length >= 6 ||
          match[2].replaceAll(" > ", "").includes(">")) return;
      parts.push(gap, match[2]);
      names.push(match[1]);
      at = match.index + match[0].length;
    }
    const tail = text.slice(at);
    if (!at || /[<>{}]/.test(tail)) return;
    parts.push(tail);
    if (parts.join("").trim().length < 3) return;
    return {parts, tags:names.join("/")};
  }
  // Parse the limited ICU forms in the reviewed catalog, never evaluate
  // a formatter or infer a plural category from a translated count. Expand
  // source and target by the same selector keys, including repeated selects.
  const dynamicRules = new Map();
  const branchLabels = new Map();
  const slotPattern = /\u0001([\w:]+)\u0001/g;
  function branches(raw) {
    if (typeof raw !== "string" || raw.length > 1600 || raw.includes("\u0001")) return;
    let at = 0;
    const selectors = new Map();
    function sequence(depth, number) {
      const tokens = [];
      while (at < raw.length && raw[at] !== "}") {
        if (raw[at] !== "{") {
          const start = at;
          while (at < raw.length && !/[{}]/.test(raw[at])) at++;
          const literal = raw.slice(start, at);
          tokens.push(number ? literal.replaceAll("#", "\u0001" + number + ":number\u0001") : literal);
          continue;
        }
        const head = /^\{\s*(\w+)\s*(?:,\s*(number|select|plural)\s*)?([,}])/.exec(raw.slice(at));
        if (!head) return;
        const [, name, kind, end] = head;
        at += head[0].length;
        if (!kind || kind === "number") {
          if (end !== "}") return;
          tokens.push(name === "br" ? "<br></br>" : "\u0001" + name + (kind ? ":number" : "") + "\u0001");
          continue;
        }
        if (end !== "," || depth >= 2 || selectors.size > 2) return;
        const options = new Map(), key = name + ":" + kind;
        while (true) {
          const m = /^\s*(=?\w+)\s*\{/.exec(raw.slice(at));
          if (!m) break;
          if (options.has(m[1]) || options.size >= 8) return;
          at += m[0].length;
          const body = sequence(depth + 1, kind === "plural" ? name : number);
          if (!body || raw[at++] !== "}") return;
          options.set(m[1], body);
        }
        while (at < raw.length && /\s/.test(raw[at])) at++;
        if (raw[at++] !== "}" || !options.has("other")) return;
        const keys = [...options.keys()].sort();
        if (selectors.has(key) && selectors.get(key).join() !== keys.join()) return;
        selectors.set(key, keys);
        tokens.push({key, options});
      }
      return tokens;
    }
    const tokens = sequence(0);
    if (!tokens || at !== raw.length) return;
    let cases = [new Map()];
    for (const [key, choices] of [...selectors].sort()) {
      if (cases.length * choices.length > 16) return;
      cases = cases.flatMap(c => choices.map(choice => new Map(c).set(key, choice)));
    }
    const render = (parts, c) => parts.map(p => typeof p === "string" ? p : render(p.options.get(c.get(p.key)), c)).join("");
    return new Map(cases.map(c => [JSON.stringify([...c]), render(tokens, c)]));
  }

  function registerDynamic(source, target) {
    if (source === target) return;
    const from = branches(source), to = branches(target);
    if (!from || !to || from.size !== to.size) return;
    for (const [choice, text] of from) {
      const translation = to.get(choice);
      // The zero-plugin and zero-skill outcomes have no link or count.
      if (choice === '[["added:plural","=0"]]' && translation &&
          !/[<>{}\u0001]/.test(text + translation) && text.trim().length >= 4) {
        const key = text.trim();
        const conflict = branchLabels.has(key) && branchLabels.get(key) !== translation;
        branchLabels.set(key, conflict ? null : translation);
        continue;
      }
      const a = template(text), b = template(translation);
      if (!a || !b || a.tags !== b.tags || !a.tags) continue;
      const slots = p => [...p.join("").matchAll(slotPattern)].map(m => m[1]).sort().join();
      if (slots(a.parts) !== slots(b.parts)) continue;
      const shape = a.tags.split("/").map(t => {
        if (t === "br") return "R";
        if (t === "code") return "C";
        return ["b","bold","connectors"].includes(t) ? "B" : "L";
      }).join("");
      if (!shape.includes("L")) continue;
      const bucket = (/[BCR]/.test(shape) ? shape : "") + a.parts.length;
      const patterns = a.parts.map(p => p.trim().split(slotPattern));
      // Test static link captions before scanning variable prose.
      const checks = patterns.map((parts, i) => ({parts, i})).sort((x,y) => x.parts.length - y.parts.length);
      const fixed = checks.filter(c => c.parts.length === 1).map(c => [c.i, normalize(c.parts[0])]);
      const variable = checks.filter(c => c.parts.length > 1);
      const weight = text.replace(slotPattern, "").replace(/<[^>]+>/g, "").trim().length;
      if (weight < 3) continue;
      if (!dynamicRules.has(bucket)) dynamicRules.set(bucket, new Map());
      dynamicRules.get(bucket).set(JSON.stringify([patterns,b.parts]), {fixed, variable, weight, output:b.parts});
    }
  }

  // Consume bounded literal-delimited slots. An ambiguous delimiter, repeated
  // name with a different value, or malformed numeric slot cancels the match.
  function capture(parts, text, values) {
    if (!text.startsWith(parts[0])) return false;
    let pos = parts[0].length;
    for (let j = 1; j < parts.length; j += 2) {
      const name = parts[j], suffix = parts[j+1], last = j + 2 === parts.length;
      const end = last ? text.length - suffix.length : text.indexOf(suffix, pos);
      if (end < pos || (last && !text.endsWith(suffix))) return false;
      const tailStart = text.length - parts.at(-1).length;
      if (!last && (!suffix || text.slice(end + suffix.length, tailStart).includes(suffix)) &&
          !(name === "day" && parts[j+2] === "time")) return false;
      const value = text.slice(pos,end);
      if ((!value && name !== "upgradeInstructions") || value.length > 400 || /[<>{}\r\n\u0001]/.test(value)) return false;
      if (name.endsWith(":number") && !/^\p{Nd}+(?:[.,\u00a0\u202f]\p{Nd}+)*$/u.test(value)) return false;
      if (values.has(name) && values.get(name) !== value) return false;
      values.set(name,value);
      pos = end + suffix.length;
    }
    return true;
  }
  function dynamicTarget(layout, source) {
    const rules = dynamicRules.get(layout + source.length);
    if (!rules) return;
    const texts = source.map(s => s.trim());
    const normalized = source.map(normalize);
    let best = -1, answer;
    for (const {fixed, variable, weight, output} of rules.values()) {
      if (weight < best || fixed.some(([i, literal]) => normalized[i] !== literal)) continue;
      const values = new Map();
      if (!variable.every(({i,parts}) => capture(parts,texts[i],values))) continue;
      const result = output.map(p => p.replace(slotPattern, (_,name) => values.get(name)));
      if (weight === best && JSON.stringify(answer) !== JSON.stringify(result)) answer = null;
      else answer = result;
      best = weight;
    }
    return answer;
  }
  for (const [id, variants] of Object.entries(dynamic)) {
    const target = linked.get(id);
    if (!target || !Array.isArray(variants)) continue;
    for (const source of new Set([...variants,target])) {
      registerDynamic(source,target);
      if (source.includes("你")) registerDynamic(source.replaceAll("你","您"),target);
    }
  }

  function register(source, target, catalog, reviewedRow = false) {
    const from = template(source, catalog);
    if (!from) return;
    const to = template(target);
    const parts = to?.tags === from.tags ? to.parts : null;
    // These messages distinguish emphasis and an inline icon from links.
    // Other tag names (including "b" on the package risk row) can be links.
    const layout = from.tags === "bold/plus/link" ? "BIL" :
      from.tags.startsWith("b/membersLink") ?
        from.tags.split("/").map(tag => tag === "b" ? "B" : "L").join("") : "";
    const key = layout + keyFor(from.parts);
    if (reviewedRow && parts && from.parts[0].trim()) {
      const source = from.parts.map(normalize);
      const start = source[0];
      const rows = settingsRows.get(start) || [];
      rows.push({source, target:parts, key});
      settingsRows.set(start, rows);
    }
    if (rules.has(key) && JSON.stringify(rules.get(key)) !== JSON.stringify(parts)) {
      rules.set(key, null); // Conflicting IDs or a changed link order.
    } else rules.set(key, parts);
  }
  for (const text of linked.values()) {
    if (!text.includes("{") && text.includes("你")) register(text.replaceAll("你", "您"), text);
  }
  function reviewed(id, ...variants) {
    const target = linked.get(id);
    if (target) for (const source of variants) register(source, target, messages, true);
  }
  reviewed("T/mYgn/tX0",
    "允许 Claude 访问常用包管理器，以安装用于数据分析、可视化和文件处理的包和库。<a>查看包管理器域名</a>。请密切监控对话，因为这会带来<b>安全风险</b>。",
    "允許 Claude 存取常用套件管理工具，以安裝用於資料分析、視覺化和檔案處理的套件和程式庫。<a>查看套件管理工具網域</a>。請密切監控對話，因為這會帶來<b>安全風險</b>。",
    "Allow Claude to access common package managers to install packages and libraries for data analysis, visualizations, and file processing. <a>View package manager domains</a>. Monitor chats closely as this comes with <b>security risks</b>.");
  reviewed("zI4J/bY/sY",
    "允许使用您的对话和编程会话来训练和改进 Anthropic AI 模型。<learnMoreLink>了解更多</learnMoreLink>。",
    "允許使用您的對話和程式設計工作階段來訓練和改進 Anthropic AI 模型。<learnMoreLink>瞭解更多</learnMoreLink>。",
    "Allow the use of your chats and coding sessions to train and improve Anthropic AI models. <learnMoreLink>Learn more</learnMoreLink>.");
  reviewed("+thx9BbGTB",
    "永久删除 Anthropic 服务器端存储的您的 Claude Code 会话副本。存储在您计算机本地的会话不受影响。云端会话需<link>单独管理</link>。",
    "永久刪除 Anthropic 伺服器端儲存的您的 Claude Code 工作階段副本。儲存在您電腦本機的工作階段不受影響。雲端工作階段需<link>單獨管理</link>。",
    "Permanently delete Anthropic’s server-side copies of your Claude Code sessions. Sessions stored locally on your computer aren’t affected. Cloud sessions are <link>managed separately</link>.");
  reviewed("kqcCIkBixG", "使用您所在的城市或地区来改善产品体验。<a>了解更多</a>",
    "使用您所在的城市或地區來改善產品體驗。<a>瞭解更多</a>", "Use your city or region to improve product experiences. <a>Learn more</a>");
  reviewed("SxQIs7gF67",
    "您可以掌控自己的对话数据，并随时在<privacySettingsPage>隐私设置</privacySettingsPage>中更改偏好设置",
    "您可以掌控自己的對話資料，並隨時在<privacySettingsPage>隱私設定</privacySettingsPage>中變更偏好設定",
    "您可以掌控自己的對話資料，並隨時在<privacySettingsPage>私隱設定</privacySettingsPage>中更改偏好設定",
    "You have control over your conversation data and can change your preferences any time in your <privacySettingsPage>Privacy Settings</privacySettingsPage>");
  reviewed("pXnYFOsv9N",
    "在<aupLink>Anthropic 的准则</aupLink>范围内，Claude 会在此账户及您所有关联账户的对话和 Cowork 中记住这些指令。<learnMoreLink>了解更多</learnMoreLink>",
    "在<aupLink>Anthropic 的準則</aupLink>範圍內，Claude 會在此帳戶及您所有關聯帳戶的對話和 Cowork 中記住這些指令。<learnMoreLink>瞭解更多</learnMoreLink>");
  reviewed("ZH6tk+i+u/", "您还可以<link>在浏览器中</link>打开 Claude。", "您也可以<link>在瀏覽器中</link>開啟 Claude。", "You can also open Claude <link>in your browser</link>.");
  reviewed("dkGD/7G772", "可在<link>设置 > 功能</link>中找到。", "可在<link>設定 > 功能</link>中找到。", "Find it in <link>Settings > Capabilities</link>.");
  reviewed("IvFZGzuw89", "请关闭此窗口并重试。如果问题仍然存在，请<link>联系支持</link>。", "Close this window and try again, or <link>contact support</link> if it keeps happening.");
  const privacy = linked.get("4Ra8/3GqME");
  if (privacy && messages["N+DBSPunXe"]) {
    for (const [lead, body] of [
      ["Anthropic 坚持透明的数据处理方式", "了解您在使用 Anthropic 产品时您的信息如何得到保护，并访问我们的<privacyCenter>隐私中心</privacyCenter>和<privacyPolicy>隐私政策</privacyPolicy>页面以了解更多详情。"],
      ["Anthropic 堅持透明的資料處理方式", "瞭解您在使用 Anthropic 產品時您的資訊如何受到保護，並造訪我們的<privacyCenter>隱私中心</privacyCenter>和<privacyPolicy>隱私權政策</privacyPolicy>頁面以瞭解更多詳情。"],
    ]) {
      register(body, privacy, messages, true);
      for (const sep of [". ", ".", "。"]) register(lead + sep + body, messages["N+DBSPunXe"] + "。" + privacy);
    }
  }
  // This screen-sharing disclosure is subscription-only in 19.9903.1.
  // Keep all three original actions and the distinction between "will" and "may".
  const disclosure = locale === "zh-HK" ?
    "在屏幕上隱藏電郵地址、付款設定和 API 金鑰。此功能未必能涵蓋所有內容。" :
    traditional ? "在螢幕上隱藏電子郵件地址、付款設定和 API 金鑰。此功能可能無法涵蓋所有內容。" :
    "在屏幕上隐藏邮箱地址、付款设置和 API 密钥。此功能可能无法覆盖所有内容。";
  const details = (traditional ? "你的<name>名字</name>、過往對話和 Claude 開啟的網站不會隱藏，你的<city>城市</city>和<memory>記憶</memory>也可能仍會顯示。" :
    "你的<name>名字</name>、过往对话和 Claude 打开的网站不会隐藏，你的<city>城市</city>和<memory>记忆</memory>也可能仍会显示。")
    .replace("名字", messages.pONqz8J25C || "名字").replace("城市", messages.TE4fIScoTQ || "城市")
    .replace(/记忆|記憶/, messages.T6swKRubOe || (traditional ? "記憶" : "记忆"));
  for (const [intro, rest] of [
    ["在屏幕上隐藏邮箱地址、付款设置和 API 密钥。此功能可能无法覆盖所有内容。", "您的<name>名字</name>、过往对话以及 Claude 打开的网站不会隐藏，您的<city>城市</city>和<memory>记忆</memory>也可能仍会显示。"],
    ["在螢幕上隱藏電子郵件地址、付款設定和 API 金鑰。此功能可能無法涵蓋所有內容。", "您的<name>名字</name>、過往對話以及 Claude 開啟的網站不會隱藏，您的<city>城市</city>和<memory>記憶</memory>也可能仍會顯示。"],
  ]) {
    register(rest, details);
    register(intro + " " + rest, disclosure + details);
    register(intro + rest, disclosure + details);
  }

  const linkSelector = 'a,[role="link"]';
  const decoration = 'svg,[aria-hidden="true"],[hidden],.sr-only';
  const regionSelector = popup + ',[role="dialog"],[role="alertdialog"],[role="alert"],[role="status"],[data-testid*="toast"],[data-testid*="settings"]';
  const dirty = new Set();
  const applied = new Map();
  const supplied = new WeakSet();
  function mark(element) {
    const region = element?.closest(regionSelector);
    if (region && !element.closest(protectedArea)) dirty.add(region);
  }
  function originalText(node) {
    const prev = owned.get(node)?.get(undefined);
    return prev?.after === node.data ? prev.before : node.data;
  }
  // Collect alternating plain runs and link captions. A run can be split into
  // several React text nodes. Validate the whole paragraph before any writes.
  function plan(root, first, formatted = false) {
    const groups = [[]];
    const anchors = [];
    let active = null, layout = "", seenLink = false;
    const walker = document.createTreeWalker(root, 5);
    let count = 0, size = 0;
    for (let n = walker.nextNode(); n; n = walker.nextNode()) {
      if (++count > 96) return;
      if (n.nodeType === 1) {
        if (formatted && n.matches("br") && !n.closest(linkSelector)) {
          layout += "R";
          anchors.push(n);
          groups.push([], []);
          active = null;
          continue;
        }
        if (formatted && n.matches("svg") && !n.closest(linkSelector)) {
          layout += "I";
          anchors.push(n);
          groups.push([], []);
          active = null;
          continue;
        }
        if (n.closest(decoration)) continue;
        if (formatted && n.matches("code") && !n.closest(linkSelector) &&
            /^(strictKnownMarketplaces|blockedMarketplaces)$/.test(n.textContent)) {
          layout += "C";
          anchors.push(n);
          groups.push([], []);
          active = n;
          continue;
        }
        if (n.matches(protectedArea + ',button:not([role="link"])')) return;
        if (n.matches(linkSelector)) {
          if (!seenLink && n !== first) return;
          seenLink = true;
          if (formatted) layout += "L";
        } else if (formatted && n.matches("b,strong") && !n.closest(linkSelector)) {
          layout += "B";
        } else continue;
        anchors.push(n);
        groups.push([], []);
        active = n;
      } else {
        if (n.parentElement.closest(decoration)) continue;
        size += n.data.length;
        if (size > 1600) return;
        groups[groups.length - (active?.contains(n) ? 2 : 1)].push(n);
      }
    }
    const source = groups.map(nodes => nodes.map(originalText).join(""));
    if (!seenLink) return;
    const key = layout + keyFor(source);
    const target = rules.has(key) ? rules.get(key) : dynamicTarget(layout,source);
    if (!target) return;
    const changes = [];
    for (let i = 0; i < target.length; i++) {
      const nodes = groups[i];
      const text = target[i];
      if (i % 2 && layout[(i-1)/2] === "C") {
        if (source[i] !== text) return;
        continue;
      }
      if (!nodes.length) {
        if (!text.trim()) continue;
        // A Chinese sentence may need words after a final link where the
        // source has no text node. Only fill an unambiguous sibling gap.
        if (i % 2 || anchors.some(a => a.parentElement !== root)) return;
        const node = document.createTextNode("");
        changes.push({node, before:"", after:text, insert:root, next:anchors[i / 2] || null});
        continue;
      }
      // Do not move text into or out of a caption. Keep wrappers, URL,
      // handlers, focus and React's text node identities intact.
      let offset = 0;
      for (let j = 0; j < nodes.length; j++) {
        const node = nodes[j];
        const before = originalText(node);
        let end = j === nodes.length - 1 ? text.length : Math.min(text.length, offset + before.length);
        if (/[\uD800-\uDBFF]/.test(text.charAt(end - 1))) end++;
        changes.push({node, before, after:text.slice(offset, end)});
        offset = end;
      }
    }
    return changes;
  }
  // Some external help links have a separate icon, hidden text, hover
  // wrappers, or share a container with a switch. Match only complete
  // reviewed sequences, never translate a stray sentence fragment.
  function matchSettingsRows(region, pending) {
    if (!settingsRows.size || !region.matches('[role="dialog"],[data-testid*="settings"]') ||
        !region.querySelector(linkSelector)) return;
    const walker = document.createTreeWalker(region, 4);
    const nodes = [];
    for (let n = walker.nextNode(); n; n = walker.nextNode()) {
      if (n.parentElement.closest(decoration)) continue;
      if (n.parentElement.closest(protectedArea)) {
        nodes.push({text:null});
        continue;
      }
      const text = normalize(originalText(n));
      if (text) nodes.push({n, text});
    }
    for (let i = 0; i < nodes.length; i++) {
      const rows = settingsRows.get(nodes[i].text);
      if (!rows || pending.has(nodes[i].n)) continue;
      for (const {source, target, key} of rows) {
        if (!rules.get(key)) continue;
        let pos = i, j = 0;
        const boundary = 'p,li,fieldset,[role="dialog"],[role="group"],[data-testid*="settings"]';
        const scope = nodes[i].n.parentElement.closest(boundary);
        const matched = [];
        for (; j < source.length; j++) {
          if (!source[j]) {
            if (!target[j].trim()) continue;
            if (j !== source.length - 1 || target[j] !== "。" || !matched.length) break;
            const link = matched.at(-1).node.parentElement.closest(linkSelector);
            if (!link || !link.parentElement || link.parentElement.closest(linkSelector)) break;
            const next = link.nextSibling;
            if (supplied.has(next) && originalText(next) === "") {
              matched.push({node:next, before:"", after:target[j], region});
            } else {
              matched.push({node:document.createTextNode(""), before:"", after:target[j], region,
                insert:link.parentElement, next});
            }
            continue;
          }
          const entry = nodes[pos++];
          if (!entry || entry.text !== source[j]) break;
          const node = entry.n, parent = node.parentElement;
          if (pending.has(node) || parent.closest(boundary) !== scope ||
              !!parent.closest(linkSelector) !== (j % 2 === 1)) break;
          matched.push({node, before:originalText(node), after:target[j], region});
        }
        if (j !== source.length) continue;
        for (const entry of matched) pending.set(entry.node, entry);
        break;
      }
    }
  }
  function flushLinks(hasRemovals = true) {
    if (dirty.size === 0 && !hasRemovals) return;
    const pending = new Map();
    for (const region of dirty) {
      if (!region.isConnected || region.closest(protectedArea)) continue;
      for (const first of region.querySelectorAll(linkSelector)) {
        if (first.closest(protectedArea)) continue;
        let root = first.parentElement;
        for (let depth = 0; root && depth < 6; depth++, root = root.parentElement) {
          const changes = plan(root, first) ||
            (root.querySelector("strong,b,br,code") && plan(root, first, true));
          if (changes) {
            for (const change of changes) pending.set(change.node, {...change, region});
            break;
          }
          if (root === region || root.matches("p,li")) break;
        }
      }
      matchSettingsRows(region, pending);
    }
    for (const [node, prev] of applied) {
      if (pending.has(node) || (!dirty.has(prev.region) && prev.region.contains(node) && node.isConnected)) continue;
      if (node.data === prev.after) {
        if (supplied.has(node)) node.remove();
        else node.data = prev.before;
      }
      owned.get(node)?.delete(undefined);
      applied.delete(node);
    }
    for (const [node, state] of pending) {
      if (state.insert) {
        supplied.add(node);
        state.insert.insertBefore(node, state.next);
      }
      if (!owned.has(node)) owned.set(node, new Map());
      owned.get(node).set(undefined, state);
      applied.set(node, state);
      if (node.data !== state.after) node.data = state.after;
    }
    dirty.clear();
  }

  const effortWord = /思考[强強]度|思考深度|推理[强強]度/;
  const warning = /用量(?:达|達|可能)|消耗.*(?:倍|×)/;
  const modelName = /(?:Sonnet|Opus|Haiku|Fable)\s*\d/i;

  function replace(value, el, attr) {
    const text = value.trim();
    if (!text || text.length > 320) return value;
    const isEffort = /中等|最高|思考[强強]度|推理[强強]度/.test(text);
    const parent = isEffort && el.closest(popup);
    const button = isEffort && el.closest('button,[role="button"]');
    const picker = isEffort && (el.closest(model) || (button && modelName.test(button.textContent)));
    let next;
    if (picker || parent) {
      const context = parent && parent.textContent;
      const levelMenu = context && (effortWord.test(context) ||
        (context.includes("超高") && context.includes("低") && /最高|极致|極致/.test(context)));
      if (picker || levelMenu) {
        if (text === "中等") next = medium;
        if (text === "最高") next = max;
        if (picker && modelName.test(text)) next = text.replace(/中等$|最高$/, s => s === "中等" ? medium : max);
      }
      if (effortWord.test(text) && (levelMenu || picker || attr || warning.test(text))) {
        next = text.replace(/思考[强強]度|推理[强強]度/g, effort)
          .replace(/([“「"])最高([”」"])/g, "$1" + max + "$2")
          .replace(/([“「"])中等([”」"])/g, "$1" + medium + "$2")
          .replace(/(思考深度[：:]\s*)中等$/, "$1" + medium)
          .replace(/(思考深度[：:]\s*)最高$/, "$1" + max)
          .replace("消耗您的用量限额", "消耗你的用量限额")
          .replace("消耗您的用量限額", "消耗你的用量限額");
      }
    }
    if (!next) next = labels.get(text) || formal.get(text) || branchLabels.get(text);
    return next && next !== text ? value.replace(text, () => next) : value;
  }

  // The subscription page is served remotely. Limit the fallback to a
  // context meter/readout or explicitly labelled token counts. In particular,
  // do not intercept the page's Intl.NumberFormat or rewrite arbitrary numbers.
  const countPart = /(?:\d{1,3}(?:,\d{3})+|\d+)(?:\.\d+)?(?:\s*[千萬万億亿kKmMbB])?/;
  const countPair = countPart.source + "(?:\\s*/\\s*" + countPart.source + ")?";
  const trailingRate = /(?:\s*[（(]\d+(?:\.\d+)?%[)）])?/;
  const meter = new RegExp("^(" + countPair + ")" + trailingRate.source + "$");
  const prefix = /(?:已使?用\s*(?:\d+(?:\.\d+)?%\s*[（(]\s*)?)?/;
  const tokenLabel = /\s*(?:[个個]\s*)?(?:tokens?|令牌|權杖|詞元|词元)/;
  const labelled = new RegExp("^" + prefix.source + "((" + countPair + ")" + tokenLabel.source +
    ")(?:[)）]|" + trailingRate.source + ")$", "i");
  const scale = {千:1e3, 万:1e4, 萬:1e4, 亿:1e8, 億:1e8, K:1e3, M:1e6, B:1e9};
  function formatTokenPair(pair) {
    return pair.replace(/([\d,.]+)(?:\s*([千萬万億亿kKmMbB]))?/g, (part, digits, unit) => {
      const n = Number(digits.replaceAll(",", ""));
      const count = unit ? Math.round(n * scale[unit.toUpperCase()]) : n;
      return Number.isSafeInteger(count) ? ccaClaudeTokenCount(count) : part;
    });
  }
  const contextLabels = /(?:上下文|脈絡|內容視窗|Context window|自[动動][压壓][缩縮]|可用空[间間]|系[统統]工具|MCP\s*工具|Autocompact buffer|System tools|Free space)/i;
  function subscriptionCount(text, el) {
    const value = text.trim();
    if (value.length > 96 || !/^(?:\d|已使?用|[个個])/.test(value)) return;
    const explicit = labelled.exec(value);
    const readout = !explicit && meter.exec(value);
    const suffix = /^[个個]\s*tokens?$/i.test(value);
    if (!explicit && !readout && !suffix) return;
    if (el.closest(protectedArea)) return;
    const panel = el.closest(ui + ',[data-rail-context-summary],[data-testid^="context-"]');
    if (explicit) {
      if (panel) return text.replace(explicit[1], formatTokenPair(explicit[2]) + " Token");
      return;
    }
    // A rich message may put its number in a separate span. Only use
    // bounded, fully labelled readouts as context, never a whole sidebar.
    if (panel) {
      for (const group of [el, el.parentElement]) {
        if (!group || group.childNodes.length > 8 || !panel.contains(group)) continue;
        const line = group.textContent.trim();
        if (line.length <= 96 && labelled.test(line)) {
          if (suffix) return text.replace(/^\s*[个個]\s*tokens?/i, " Token");
          return text.replace(readout[1], formatTokenPair(readout[1]));
        }
      }
    }
    if (suffix || !el.closest(".tabular-nums")) return;
    let group = el.parentElement, found = !!el.closest("[data-rail-context-summary]");
    for (let depth = 0; !found && group && depth < 7 && group !== document.body; depth++, group = group.parentElement) {
      if (group.matches('aside,main,nav,[role="dialog"]')) break;
      if (group.matches('[data-testid^="context-"]') ||
          (group.textContent.length < 1200 && (group.querySelector("[data-rail-context-summary]") ||
            contextLabels.test(group.textContent)))) {
        found = true;
        break;
      }
    }
    if (!found) return;
    return text.replace(readout[1], formatTokenPair(readout[1]));
  }

  function apply(node, attr) {
    const el = attr ? node : node.parentElement;
    const value = attr ? node.getAttribute(attr) : node.data;
    if (!el || !value || value.length > 400 || !el.isConnected) return;
    const prev = owned.get(node)?.get(attr);
    if (prev?.region && prev.after === value) return;
    const original = prev?.after === value ? prev.before : value;
    const count = !attr && subscriptionCount(original, el);
    if (!count && !prev && !labels.has(original.trim()) && !formal.has(original.trim()) &&
        !branchLabels.has(original.trim()) && !/中等|最高|思考[强強]度|推理[强強]度/.test(original)) return;
    const placeholder = attr && (el.matches("input,textarea,[role=textbox],[contenteditable]") || attr.includes("placeholder"));
    const excluded = placeholder ? el.parentElement?.closest(protectedArea) : el.closest(protectedArea);
    const next = count || (!excluded && (placeholder || el.closest(ui) || el.closest(hint)) ? replace(original, el, attr) : original);
    if (next === value) return;
    if (!owned.has(node)) owned.set(node, new Map());
    owned.get(node).set(attr, {before: original, after: next});
    if (attr) node.setAttribute(attr, next);
    else node.data = next;
  }

  function scan(root) {
    if (root.nodeType === 3) return apply(root);
    if (root.nodeType !== 1) return;
    const walker = document.createTreeWalker(root, 5);
    for (let node = root; node; node = walker.nextNode()) {
      if (node.nodeType === 3) apply(node);
      else {
        if (node.matches(linkSelector)) mark(node);
        for (const name of attrs) if (node.hasAttribute(name)) apply(node, name);
      }
    }
  }
  // Join short, literal translations by stable message ID. Consult only the
  // browser's existing static localization cache. No HTTP fallback or cookies.
  async function readCatalog() {
    const meta = document.querySelector('meta[name="i18n-catalogs"]')?.dataset;
    if (!meta || typeof fetch !== "function") return;
    const lang = traditional ? "zh-Hant" : "zh-Hans";
    const version = meta.i18nCatalogs?.split(",").find(v => v.startsWith(lang + ":"))?.split(":")[1]?.split(".")[0];
    const cut = meta.i18nCut || "";
    if (!/^[\w-]{1,80}$/.test(version || "") || !/^(?:[\w-]+\/)*$/.test(cut)) return;
    const response = await fetch("/i18n/" + cut + lang + ".json?v=" + version, {
      mode: "same-origin", cache: "only-if-cached", credentials: "omit", redirect: "error",
    });
    if (!response.ok || !response.headers.get("content-type")?.includes("json")) return;
    const official = await response.json();
    const matched = new Map();
    for (const [id, text] of Object.entries(official)) {
      if (typeof text === "string" && (text.includes("</") || text.includes("{privacyCenter}"))) {
        if (Object.hasOwn(dynamic, id)) registerDynamic(text, linked.get(id));
        else register(text, linked.get(id), official);
        continue;
      }
      if (typeof text !== "string" || text.length > 320 || !/[\u3400-\u9fff]/.test(text) ||
          text.length < 3 || /[{}<>\r\n]/.test(text)) continue;
      const target = messages[id] || null;
      if (matched.has(text) && matched.get(text) !== target) matched.set(text, null);
      else matched.set(text, target);
    }
    for (const [text, target] of matched) {
      if (target && target !== text && !labels.has(text)) labels.set(text, target);
    }
    scan(document.body);
    flushLinks();
  }

  function start() {
    if (!document.body) return;
    const observer = new MutationObserver(records => {
      const queue = new Set();
      let hasRemovals = false;
      for (const r of records) {
        if (r.type !== "attributes") mark(r.type === "characterData" ? r.target.parentElement : r.target);
        if (r.type === "attributes") apply(r.target, r.attributeName);
        else if (r.type === "characterData") queue.add(r.target);
        else {
          if (r.removedNodes.length) hasRemovals = true;
          for (const child of r.addedNodes) queue.add(child);
        }
      }
      for (const node of queue) if (node.isConnected) scan(node);
      flushLinks(hasRemovals);
    });
    observer.observe(document.body, {childList:true, subtree:true, characterData:true, attributes:true, attributeFilter:attrs});
    scan(document.body);
    flushLinks();
    readCatalog().catch(() => {});
  }
  if (document.readyState === "loading") window.addEventListener("DOMContentLoaded", start, {once:true});
  else start();
}
