//! Host-owned sidebar entries. Codex loads a local stdio plugin; Claude uses
//! remote connectors configured through its standard or third-party API mode.
use super::*;

// Codex stores installed plugins by manifest version. Bump when its bundled reader or UI changes.
pub(super) const CODEX_PLUGIN_VERSION: &str = env!("CARGO_PKG_VERSION");

pub(crate) fn export(
    flavor: &BuildFlavor,
    client: PortalClient,
) -> Result<ClientPortalPackage, &'static str> {
    let portal = enabled_portal(flavor, client).ok_or("此客户端未启用快捷入口")?;
    if let (PortalClient::Claude, Some(url)) = (client, &portal.claude_app_mcp_url) {
        let name = package_name(flavor, &portal.portal_id);
        let mut managed = json!({ "name": name, "transport": "http", "url": url });
        let (oauth_setup, connector_sign_in) = if let Some(oauth) = &portal.claude_app_oauth {
            managed["oauth"] = json!(oauth);
            (
                " 在 OAuth 设置里选择「Bring your own client」，按 `managed-mcp-server.json` 填写公开的客户端 ID，以及包中提供的授权范围和签发者。",
                " 重启后打开「Customize → Connectors」，在该连接器右侧点「Connect」，在浏览器完成授权。",
            )
        } else {
            ("", " 服务商要求授权时，在 Claude 中按提示完成。")
        };
        let readme = format!(
            "# Claude 账户面板\n\n\
            ## Claude Desktop 标准版\n\n\
            在 Claude Desktop 的「Plugins → Add → Add custom connector」中粘贴以下地址，按服务商提示完成授权。\n\n\
            ```text\n{url}\n```\n\n\
            从 Artifacts 打开账户面板。支持固定的 Claude 账户可将面板固定到侧栏。\n\n\
            移除时取消固定，再在连接器列表断开并移除这个连接器。\n\n\
            ## Claude Desktop 第三方 API（3P）\n\n\
            1. 在 Claude 的「Configure Third-Party Inference…」中打开当前配置，在 Connectors 添加连接器。选择 Streamable HTTP，填入上面的地址。{oauth_setup}\n\
            2. 点击「Test this connection」验证连接，再在 Claude 中应用并重启。{connector_sign_in}\n\
            3. 在这个配置的统一 Claude 会话中启用连接器，请 Claude 打开账户面板。提示使用账户工具时选择「Allow once」。\n\
            4. 若左栏会话的「⋯」菜单提供 Pin（固定），将账户会话固定起来。Claude 仍在运行时，从 Pinned（已固定）点击同一会话返回面板，需要时点 Expand view（展开视图）再刷新。若重启后未看到面板，在原会话重新请 Claude 打开账户面板。\n\n\
            移除时，在同一配置删除该连接器，再应用变更。\n\n\
            部署人员也可以将 `managed-mcp-server.json` 作为一项追加到已有配置的 `managedMcpServers` 数组。\n\n\
            连接器测试通过后，若面板仍显示加载错误，请由部署管理员核对 MCP Apps 渲染策略和网络访问。\
            Claude 3P 设置 `disableNonessentialServices: true` 会阻止在 `*.claudemcpcontent.com` 加载面板。\
            [Claude MCP Apps 渲染条件](https://claude.com/docs/third-party/claude-desktop/extensions#supported-mcp-servers)\n\n\
            日常查询在 Claude 内完成，管理器可以关闭。\n\n\
            [Claude 3P 连接器配置](https://claude.com/docs/third-party/claude-desktop/extensions#managed-mcp-servers-admin)\n"
        );
        let mut files = Files::from([("README.md".into(), readme.into_bytes())]);
        put_json(&mut files, "managed-mcp-server.json", &managed);
        return archive(files, &name, "claude-account-connector.zip");
    }
    let links = public_links(flavor, client)?;
    if links.is_empty() {
        return Err("此客户端没有可导出的快捷入口");
    }
    let account = (client == PortalClient::Codex)
        .then(|| crate::portal::account_link(flavor, client))
        .flatten()
        .map(runtime_link);
    let official = (client == PortalClient::Codex)
        .then(|| crate::portal::official_link(flavor, client))
        .flatten()
        .map(runtime_link);
    let saved = (client == PortalClient::Codex)
        .then(|| saved_provider_link(flavor, client))
        .flatten()
        .map(runtime_link);
    let has_local_navigation = account.is_some() || official.is_some() || saved.is_some();
    let (mut files, name, server_dir, suffix, host) = match client {
        PortalClient::Codex => {
            let (mut files, name, _) = static_files(flavor, client, true)?;
            let root = format!("plugins/{name}");
            put_json(
                &mut files,
                &format!("{root}/.mcp.json"),
                &json!({
                    "mcpServers": { "cca_portal": {
                        "command": "node", "args": ["./server/stdio.cjs"],
                        "cwd": "."
                    }}
                }),
            );
            files.insert(
                format!("{root}/server/stdio.cjs"),
                include_bytes!("sidebar/stdio.cjs").to_vec(),
            );
            if account.is_some() {
                files.insert(
                    format!("{root}/server/account.cjs"),
                    include_bytes!("sidebar/account.cjs").to_vec(),
                );
                files.insert(
                    format!("{root}/server/manager-peer.cjs"),
                    include_bytes!("sidebar/manager-peer.cjs").to_vec(),
                );
                files.insert(
                    format!("{root}/server/locator-acl.ps1"),
                    include_bytes!("sidebar/locator-acl.ps1").to_vec(),
                );
            }
            if has_local_navigation {
                files.insert(
                    format!("{root}/server/navigation.cjs"),
                    include_str!("sidebar/navigation.cjs")
                        .replace(
                            "__DEFAULT_FLAVOR_ID__",
                            &json!(workbench::default_flavor_id()).to_string(),
                        )
                        .into_bytes(),
                );
            }
            let status = if account.is_some() {
                "在 macOS 上，退出管理器后仍可查看服务目录。查看本机账户状态时请先打开管理器。"
            } else {
                ""
            };
            let windows = if has_local_navigation {
                "在 Windows 上，安装支持本机入口的发行版后可以关闭管理器，点击入口会按需打开本机窗口。"
            } else {
                ""
            };
            let preview = if official.is_some() || saved.is_some() {
                "在 macOS 上，首次切换前请打开一次对应发行版的管理器。切换线路时，在本机窗口预览并确认后才会生效。"
            } else {
                ""
            };
            let readme = format!("解压后在此目录运行 `codex plugin marketplace add .`。在 Codex 桌面版的插件目录中选择并安装 {name}。本地 MCP 服务需要 Node.js。打开侧栏的服务入口，在目录中选择链接。{status}{windows}{preview}\n\n在已安装插件中卸载，然后运行 `codex plugin marketplace remove {name}` 移除这个本地市场。\n");
            files.insert("README.md".into(), readme.into_bytes());
            (files, name, format!("{root}/server/"), "codex.zip", "codex")
        }
        PortalClient::Claude => {
            let mut files = Files::new();
            files.insert(
                "claude_http.cjs".into(),
                include_bytes!("sidebar/claude_http.cjs").to_vec(),
            );
            files.insert(
                "README.md".into(),
                include_bytes!("sidebar/claude-deploy.md").to_vec(),
            );
            let name = format!("{}-sidebar", package_name(flavor, &portal.portal_id));
            (files, name, String::new(), "claude-connector.zip", "claude")
        }
        PortalClient::Antigravity => return Err("此客户端没有侧栏入口"),
    };
    let version = if client == PortalClient::Codex {
        CODEX_PLUGIN_VERSION
    } else {
        env!("CARGO_PKG_VERSION")
    };
    let mut catalog = json!({
        "name": name, "title": portal.display_name, "client": host, "version": version
    });
    if has_local_navigation {
        catalog["bridgeId"] = json!(package_name(flavor, &portal.portal_id));
    }
    if let Some(url) = &official {
        catalog["officialPreviewUrl"] = json!(url);
    }
    if let Some(url) = &saved {
        catalog["savedProviderPreviewUrl"] = json!(url);
    }
    if let Some(url) = &account {
        catalog["accountStatusUrl"] = json!(url);
    }
    put_json(&mut files, &format!("{server_dir}catalog.json"), &catalog);
    files.insert(
        format!("{server_dir}catalog.cjs"),
        concat!(
            include_str!("rpc.cjs"),
            "\n",
            include_str!("sidebar/catalog.cjs")
        )
        .as_bytes()
        .to_vec(),
    );
    files.insert(
        format!("{server_dir}view.html"),
        page(
            version,
            &portal.display_name,
            &links,
            account.as_deref(),
            official.as_deref(),
            saved.as_deref(),
        )
        .into_bytes(),
    );
    archive(files, &name, suffix)
}

fn html(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn page(
    version: &str,
    title: &str,
    links: &[(&str, String)],
    account_link: Option<&str>,
    official_link: Option<&str>,
    saved_link: Option<&str>,
) -> String {
    let buttons = links
        .iter()
        .map(|(label, url)| {
            let preview_id = if official_link == Some(url.as_str()) {
                Some("official-preview")
            } else if saved_link == Some(url.as_str()) {
                Some("saved-provider-preview")
            } else {
                None
            };
            if let Some(id) = preview_id {
                return format!(
                    "<li><button type=\"button\" id=\"{id}\">{}</button><small>在本机窗口预览，确认后切换 · Codex 侧栏 {CODEX_PLUGIN_VERSION}</small></li>",
                    html(label)
                );
            }
            if account_link == Some(url.as_str()) {
                return format!(
                    "<li><button type=\"button\" id=\"account-open\">{}</button></li>",
                    html(label)
                );
            }
            let url = html(url);
            let details = if account_link.is_none() {
                format!("<small>{url}</small>")
            } else {
                String::new()
            };
            format!(
                "<li><button type=\"button\" data-url=\"{url}\">{}</button>{details}</li>",
                html(label)
            )
        })
        .collect::<String>();
    let (head, rest) = include_str!("sidebar/view.html")
        .split_once("<!--title-->")
        .expect("sidebar title slot");
    let (body, rest) = rest.split_once("<!--links-->").expect("sidebar links slot");
    let (before_account, rest) = rest
        .split_once("<!--account-->")
        .expect("sidebar account slot");
    let (before_nav, rest) = rest
        .split_once("/*portal-navigation*/null")
        .expect("sidebar navigation slot");
    let (before_script, tail) = rest
        .split_once("/*account-view*/null")
        .expect("sidebar account-view slot");
    let panel = account_link.map_or_else(String::new, |link| {
        include_str!("sidebar/account-panel.html").replace("<!--manager-->", &html(link))
    });
    let script = account_link.map_or("null", |_| include_str!("sidebar/account-view.js"));
    // Codex delegates local actions to its tools. Claude uses host open-link
    // requests for the local catalogue buttons, with a single pending receipt.
    let (navigation, bind) =
        if account_link.is_some() || official_link.is_some() || saved_link.is_some() {
            (include_str!("sidebar/portal-navigation.js"), "")
        } else if links.iter().any(|(_, url)| {
            url.starts_with(crate::portal::host_portal_prefix(cfg!(target_os = "macos")))
        }) {
            (
                include_str!("sidebar/claude-navigation.js"),
                "if (portalNavigation.bindLocal(button)) continue;\n    ",
            )
        } else {
            ("null", "")
        };
    let tail = tail
        .replace("/*bind-local*/", bind)
        .replace("/*app-version*/", version);
    format!(
        "{head}{}{body}{buttons}{before_account}{panel}{before_nav}{navigation}{before_script}{script}{tail}",
        html(title)
    )
}

#[cfg(test)]
mod tests;
