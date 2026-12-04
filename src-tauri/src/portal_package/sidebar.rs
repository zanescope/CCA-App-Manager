//! Host-owned sidebar entries. Codex loads a local stdio plugin; Claude requires
//! a remote connector that the publisher deploys and the user explicitly adds.
use super::*;

// Codex stores installed plugins by manifest version. Bump when its bundled reader or UI changes.
pub(super) const CODEX_PLUGIN_VERSION: &str = "0.1.5";

pub(crate) fn export(
    flavor: &BuildFlavor,
    client: PortalClient,
) -> Result<ClientPortalPackage, &'static str> {
    let portal = enabled_portal(flavor, client).ok_or("此客户端未启用快捷入口")?;
    let links = public_links(flavor, client)?;
    if links.is_empty() {
        return Err("此客户端没有可导出的快捷入口");
    }
    let account = (client == PortalClient::Codex)
        .then(|| crate::portal::account_link(flavor, client))
        .flatten();
    let official = (client == PortalClient::Codex)
        .then(|| crate::portal::official_link(flavor, client))
        .flatten();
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
            }
            if account.is_some() || official.is_some() {
                files.insert(
                    format!("{root}/server/manager-peer.cjs"),
                    include_bytes!("sidebar/manager-peer.cjs").to_vec(),
                );
                files.insert(
                    format!("{root}/server/navigation.cjs"),
                    include_bytes!("sidebar/navigation.cjs").to_vec(),
                );
                files.insert(
                    format!("{root}/server/locator-acl.ps1"),
                    include_bytes!("sidebar/locator-acl.ps1").to_vec(),
                );
            }
            let readme = format!("解压后在此目录运行 `codex plugin marketplace add .`。在 Codex 桌面版的插件目录中选择并安装 {name}。本地 MCP 服务需要 Node.js。打开侧栏的服务入口，在目录中选择链接。若发行版提供「切回官方订阅」，点击后由已运行的管理器展示请求；请核对预览，确认后才会切换。\n\n在已安装插件中卸载，然后运行 `codex plugin marketplace remove {name}`。原有静态入口可单独保留。\n");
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
    if account.is_some() || official.is_some() {
        catalog["bridgeId"] = json!(package_name(flavor, &portal.portal_id));
    }
    if let Some(url) = &official {
        catalog["officialPreviewUrl"] = json!(url);
    }
    if let Some(url) = &account {
        catalog["accountStatusUrl"] = json!(url);
    }
    put_json(&mut files, &format!("{server_dir}catalog.json"), &catalog);
    files.insert(
        format!("{server_dir}catalog.cjs"),
        include_bytes!("sidebar/catalog.cjs").to_vec(),
    );
    files.insert(
        format!("{server_dir}view.html"),
        page(
            &portal.display_name,
            &links,
            account.as_deref(),
            official.as_deref(),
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
    title: &str,
    links: &[(&str, String)],
    account_link: Option<&str>,
    official_link: Option<&str>,
) -> String {
    let buttons = links
        .iter()
        .map(|(label, url)| {
            if official_link == Some(url.as_str()) {
                return format!(
                    "<li><button type=\"button\" id=\"official-preview\">{}</button><small>在管理器中预览，确认后切换 · Codex 侧栏 {CODEX_PLUGIN_VERSION}</small></li>",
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
    let (body, tail) = rest.split_once("<!--links-->").expect("sidebar links slot");
    let panel = account_link.map_or_else(String::new, |link| {
        include_str!("sidebar/account-panel.html").replace("<!--manager-->", &html(link))
    });
    let script = account_link.map_or("null", |_| include_str!("sidebar/account-view.js"));
    let navigation = if account_link.is_some() || official_link.is_some() {
        include_str!("sidebar/portal-navigation.js")
    } else {
        "null"
    };
    let tail = tail
        .replace("/*portal-navigation*/null", navigation)
        .replace("<!--account-->", &panel)
        .replace("/*account-view*/null", script);
    format!("{head}{}{body}{buttons}{tail}", html(title))
}

#[cfg(test)]
mod tests;
