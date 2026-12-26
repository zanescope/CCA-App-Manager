//! Offline host packages generated solely from the validated, embedded portal.
pub(crate) mod mac_services;
pub(crate) mod statusbar;

use std::collections::BTreeMap;

use serde_json::{json, Value};

use crate::flavor::{BuildFlavor, PortalAction};
use crate::portal::{
    destination, enabled_portal, saved_provider_link, ClientPortalPackage, Destination,
    PortalClient,
};

const DESCRIPTION: &str = "选择并打开此发行版的公开服务链接。";
const CLAUDE_MCPB_VERSION: &str = if cfg!(target_os = "macos") {
    "0.1.4"
} else {
    "0.1.3"
};
const CODEX_DIRECTORY_VERSION: &str = if cfg!(target_os = "macos") {
    "0.1.3"
} else {
    "0.1.2"
};
const ANTIGRAVITY_APP_PLUGIN_VERSION: &str = "0.1.1";
const PROMPT: &str = "显示此发行版的服务链接。";
const DISPLAY_ONLY: &str = "向用户展示以下链接，保留每个地址，供用户自行点击。仅展示目录，不调用工具、不访问网站、不读取账户或配置。";
const SKILL: &str =
    "---\nname: cca-portal\ndescription: 用户主动选择此入口时，显示发行版提供的服务链接。\n---\n\n";

type Files = BTreeMap<String, Vec<u8>>;

pub(crate) mod sidebar;

pub(crate) fn export(
    flavor: &BuildFlavor,
    client: PortalClient,
) -> Result<ClientPortalPackage, &'static str> {
    let (files, name, suffix) = static_files(flavor, client, false)?;
    archive(files, &name, suffix)
}

fn archive(files: Files, name: &str, suffix: &str) -> Result<ClientPortalPackage, &'static str> {
    let bytes = workbench::build_zip_from_files(&files).map_err(|_| "无法生成客户端扩展包")?;
    Ok(ClientPortalPackage {
        filename: format!("{name}-{suffix}"),
        bytes,
    })
}

// Only native catalogue actions may be exported. Keep the complete query so
// the receiving build can verify the exact flavor, portal, client and action.
fn runtime_link(manager_link: String) -> String {
    let query = manager_link
        .strip_prefix(crate::portal::PORTAL_PREFIX)
        .expect("native portal catalogue emits a portal URI");
    let prefix = crate::portal::host_portal_prefix(cfg!(target_os = "macos"));
    format!("{prefix}{query}")
}

fn public_links(
    flavor: &BuildFlavor,
    client: PortalClient,
) -> Result<Vec<(&str, String)>, &'static str> {
    let portal = enabled_portal(flavor, client).ok_or("此客户端未启用快捷入口")?;
    let mut links = Vec::new();
    for action in &portal.actions {
        let (label, url) = match action {
            PortalAction::OpenUrl { id, label, .. } => {
                let Ok(Destination::Website(url)) = destination(flavor, client, id) else {
                    return Err("扩展包包含无效的公开链接");
                };
                (label, url.to_string())
            }
            PortalAction::ManagerDeepLink { id, label } => {
                if client == PortalClient::Antigravity {
                    continue;
                }
                let Ok(Destination::SwitchPreview(url)) = destination(flavor, client, id) else {
                    return Err("扩展包包含未知的管理器入口");
                };
                (label, runtime_link(url))
            }
        };
        links.push((label.as_str(), url));
    }
    if let Some(link) = crate::portal::account_link(flavor, client) {
        links.push(("在本机查看余额与密钥状态", runtime_link(link)));
    }
    Ok(links)
}

pub(crate) fn package_name(flavor: &BuildFlavor, portal_id: &str) -> String {
    let identity = workbench::sha256_hex(format!("{}\0{}", flavor.flavor_id, portal_id).as_bytes());
    format!("cca-portal-{}", &identity[..24])
}

fn static_files(
    flavor: &BuildFlavor,
    client: PortalClient,
    codex_sidebar: bool,
) -> Result<(Files, String, &'static str), &'static str> {
    let portal = enabled_portal(flavor, client).ok_or("此客户端未启用快捷入口")?;
    let public = public_links(flavor, client)?;
    let account_connector_only = public.is_empty()
        && client == PortalClient::Antigravity
        && portal.antigravity_app_mcp_url.is_some();
    if public.is_empty() && !account_connector_only {
        return Err("此客户端没有可导出的快捷入口");
    }
    let mut links = Vec::new();
    for (label, url) in public {
        // CommonMark's angle destination supports parentheses. Entities in a URL
        // must survive Markdown entity decoding (notably '&copy;' in paths).
        let label = markdown_label(label);
        if url.starts_with(crate::portal::host_portal_prefix(cfg!(target_os = "macos"))) {
            // Use the same client tabs and configured actions as ClientPortalPage.
            // "预览切回官方" is a macOS Services item, not a connection form button.
            let host = match client {
                PortalClient::Codex => "Codex Desktop",
                PortalClient::Claude => "Claude Desktop",
                PortalClient::Antigravity if url.ends_with("&action=account_status") => {
                    "Antigravity App"
                }
                PortalClient::Antigravity => return Err("此客户端不支持本机入口"),
            };
            let page = markdown_label(&portal.display_name);
            let step = if url.ends_with("&action=account_status") {
                "查看账户状态。".to_owned()
            } else {
                format!("仅在看到「{label}」时点击并核对预览，确认后才会切换。")
            };
            let requirement = if cfg!(target_os = "macos") {
                "链接会在对应发行版的管理器主窗口打开。"
            } else {
                "需要安装支持本机状态与预览的发行版。"
            };
            links.push(format!(
                "- [{label}](<{url}>)\n  {requirement}若链接未打开，请在管理器进入「高级工具 → {page}」（侧栏布局直接选「{page}」），选择「{host}」，{step}"
            ));
        } else {
            let destination = url
                .replace('&', "&amp;")
                .replace('<', "%3C")
                .replace('>', "%3E");
            links.push(format!("- [{label}](<{destination}>)"));
        }
    }
    let catalog = links.join("\n");
    let title = &portal.display_name;
    let readme = format!("# {}\n\n{catalog}\n", markdown_label(title));
    // Host identifiers must be lowercase kebab-case. Including both identifiers
    // before hashing keeps variants with different case or separators distinct.
    let mut name = package_name(flavor, &portal.portal_id);
    if codex_sidebar {
        name.push_str("-sidebar");
    }
    let mut files = Files::new();
    let suffix = match client {
        PortalClient::Codex => {
            let root = format!("plugins/{name}/");
            let marketplace = json!({
                "name": name,
                "interface": { "displayName": title },
                "plugins": [{
                    "name": name, "source": {"source": "local", "path": format!("./plugins/{name}")},
                    "policy": {"installation":"AVAILABLE", "authentication":"ON_INSTALL"},
                    "category": "Productivity"
                }]
            });
            put_json(&mut files, ".agents/plugins/marketplace.json", &marketplace);
            files.insert("README.md".into(),
                format!("将此目录保存在本机。打开此目录的终端，运行 `codex plugin marketplace add .`。在 Codex 的插件目录选择本地市场并安装，进入插件后选择服务链接提示。\n\n可在已安装插件中卸载，再运行 `codex plugin marketplace remove {name}` 移除这个本地市场。\n").into_bytes());
            let version = if codex_sidebar {
                sidebar::CODEX_PLUGIN_VERSION
            } else {
                CODEX_DIRECTORY_VERSION
            };
            let mut manifest = json!({
                "name":name, "version": version, "description": DESCRIPTION,
                "author": { "name": flavor.branding.app_name }, "skills": "./skills/",
                "interface": { "displayName": title, "shortDescription": DESCRIPTION,
                               "defaultPrompt": [PROMPT] }
            });
            if codex_sidebar {
                manifest["mcpServers"] = json!("./.mcp.json");
                manifest["requires_local_executor"] = json!(true);
            }
            // This is the documented compatibility format for Codex Desktop.
            put_json(
                &mut files,
                &format!("{root}.codex-plugin/plugin.json"),
                &manifest,
            );
            files.insert(
                format!("{root}skills/cca-portal/agents/openai.yaml"),
                b"policy:\n  allow_implicit_invocation: false\n".to_vec(),
            );
            put_skill(&mut files, &root, readme, &catalog);
            "codex.zip"
        }
        PortalClient::Antigravity => {
            let description = if account_connector_only {
                "在 Antigravity App 查看服务商余额和密钥状态。"
            } else {
                DESCRIPTION
            };
            let mut manifest = json!({
                "name": name, "displayName": title, "version": ANTIGRAVITY_APP_PLUGIN_VERSION,
                "description": description,
                "author": {"name": flavor.branding.app_name}
            });
            if !account_connector_only {
                manifest["suggestedPrompts"] = json!([PROMPT]);
            }
            put_json(&mut files, "plugin.json", &manifest);
            let account_help = if let Some(url) = &portal.antigravity_app_mcp_url {
                let mut account = json!({
                    "serverUrl": url,
                    "enabledTools": ["account_status"],
                    "timeoutSeconds": 15
                });
                if let Some(oauth) = &portal.antigravity_app_oauth {
                    account["oauth"] = json!(oauth);
                }
                put_json(
                    &mut files,
                    "mcp_config.json",
                    &json!({"mcpServers": {"account": account}}),
                );
                let connector = include_str!("portal_package/antigravity-connector.md");
                let protocol = include_str!("portal_package/antigravity-account-protocol.js");
                let visibility = include_str!("portal_package/antigravity-account-visibility.js");
                files.insert(
                    "CONNECTOR.md".into(),
                    format!(
                        "{connector}\n## 状态请求和结果参考代码\n\n```js\n{protocol}```\n\n\
                        ## 面板生命周期参考代码\n\n```js\n{visibility}```\n"
                    )
                    .into_bytes(),
                );
                concat!(
                    "\n在左侧「插件」打开账户面板。服务商启用右侧面板后，收起左栏时也可从右上角「⋯ → 插件」打开。\n\n",
                    "若服务需要授权，在「自定义 → 已安装」打开插件详情，进入「Accounts（账户）」或点击「Go to Accounts」。选择对应服务并按 App 提示在浏览器授权，收到授权码后填回 App 并提交。\n\n",
                    "首次安装后，若「已安装」列出插件但左侧账户入口尚未出现，从插件的「⋯」菜单停用后重新启用。\n\n",
                    "账户面板加载失败或无法刷新时，请在「插件 → 已安装」打开此插件，进入「MCP」，从账户服务的「⋯」菜单选择「Restart（重启）」。重启后，从左侧重新打开全页面板。右侧面板需先关闭旧标签再打开。\n\n",
                    "找不到重启项或重启后仍无法查询时，从插件的「⋯」菜单停用后重新启用，再打开面板。入口仍未出现、连接一直显示 Starting… 或重试后仍无法查询时，请完全退出 Antigravity App 再打开。\n\n",
                    "维护方可参照[账户连接器接入](CONNECTOR.md)配置协议并验证冷启动与断连。\n",
                )
            } else {
                ""
            };
            let service_links_help = if account_connector_only {
                ""
            } else {
                "公开服务链接在详情的概览中。"
            };
            let readme = format!(
                "{readme}\n将解压后的插件目录放入 `~/.gemini/config/plugins/`，然后在 Antigravity App 的「自定义 → 已安装」打开插件详情。{service_links_help}卸载时在已安装列表选择本插件的「移除（Remove）」。\n{account_help}"
            );
            if account_connector_only {
                files.insert("README.md".into(), readme.into_bytes());
            } else {
                put_skill(&mut files, "", readme, &catalog);
            }
            "antigravity.zip"
        }
        PortalClient::Claude => {
            let manifest = json!({
                "manifest_version": "0.3", "name": name, "version": CLAUDE_MCPB_VERSION,
                "display_name": title, "description": DESCRIPTION, "long_description": readme,
                "author": {"name": flavor.branding.app_name},
                "server": {"type":"node", "entry_point":"server/index.cjs",
                           "mcp_config": {"command":"node", "args":["${__dirname}/server/index.cjs"]}},
                "prompts": [{"name":"cca-portal", "description": DESCRIPTION,
                             "text": format!("{DISPLAY_ONLY}\n\n{catalog}")}]
            });
            put_json(&mut files, "manifest.json", &manifest);
            files.insert(
                "server/index.cjs".into(),
                concat!(
                    include_str!("portal_package/rpc.cjs"),
                    "\n",
                    include_str!("portal_package/claude.cjs")
                )
                .as_bytes()
                .to_vec(),
            );
            "claude.mcpb"
        }
    };
    Ok((files, name, suffix))
}

fn markdown_label(value: &str) -> String {
    let mut escaped = String::new();
    for c in value.chars() {
        if c.is_ascii_punctuation() {
            escaped.push('\\');
        }
        escaped.push(c);
    }
    escaped
}

fn put_json(files: &mut Files, path: &str, value: &Value) {
    files.insert(path.into(), value.to_string().into_bytes());
}

fn put_skill(files: &mut Files, root: &str, readme: String, catalog: &str) {
    files.insert(format!("{root}README.md"), readme.into_bytes());
    files.insert(
        format!("{root}skills/cca-portal/SKILL.md"),
        format!("{SKILL}{DISPLAY_ONLY}\n\n{catalog}\n").into_bytes(),
    );
}

#[cfg(test)]
mod tests;
