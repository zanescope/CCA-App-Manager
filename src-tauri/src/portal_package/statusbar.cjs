// All destinations come from the build-validated catalog bundled alongside this file.
const vscode = require("vscode");
const catalog = require("./portal.json");

function activate(context) {
  const enabled = () => vscode.workspace.getConfiguration().get(catalog.setting) === true;
  const item = vscode.window.createStatusBarItem(catalog.name, vscode.StatusBarAlignment.Right);
  item.name = catalog.title;
  item.text = catalog.title;
  item.tooltip = "选择要打开的服务链接";
  item.command = catalog.command;

  const choices = catalog.actions.map(action => ({
    label: action.label, description: vscode.Uri.parse(action.url, true).authority,
  }));
  let generation = 0;
  let choosing = false;
  let active = true;
  function refresh() {
    generation++;
    if (enabled()) item.show();
    else item.hide();
  }
  async function choose() {
    if (!active || !enabled() || choosing) return;
    const previous = generation;
    choosing = true;
    try {
      const choice = await vscode.window.showQuickPick(choices, { title: catalog.title, placeHolder: "选择服务链接" });
      const index = choices.indexOf(choice);
      if (index < 0 || previous !== generation || !active || !enabled()) return;
      const url = vscode.Uri.parse(catalog.actions[index].url, true);
      if (!await vscode.env.openExternal(url)) vscode.window.showWarningMessage("系统浏览器未能打开该链接。");
    } catch {
      if (active) vscode.window.showWarningMessage("无法打开服务链接。");
    } finally {
      choosing = false;
    }
  }
  context.subscriptions.push(
    item, { dispose() { active = false; generation++; } },
    vscode.commands.registerCommand(catalog.command, choose),
    vscode.workspace.onDidChangeConfiguration(e => { if (e.affectsConfiguration(catalog.setting)) refresh(); }),
  );
  refresh();
}

module.exports = { activate };
