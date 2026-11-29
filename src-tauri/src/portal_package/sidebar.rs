//! Host-owned sidebar entries. Codex loads a local stdio plugin; Claude requires
//! a remote connector that the publisher deploys and the user explicitly adds.
use super::*;

pub(crate) fn export(
    flavor: &BuildFlavor,
    client: PortalClient,
) -> Result<ClientPortalPackage, &'static str> {
    let portal = enabled_portal(flavor, client).ok_or("此客户端未启用快捷入口")?;
    let links = public_links(flavor, client)?;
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
            let readme = format!("解压后在此目录运行 `codex plugin marketplace add .`。在 Codex 桌面版的插件目录中选择并安装 {name}。本地 MCP 服务需要 Node.js。打开侧栏的服务入口，在目录中选择链接。切回官方会打开管理器预览，提交前需要再次确认。\n\n在已安装插件中卸载，然后运行 `codex plugin marketplace remove {name}`。原有静态入口可单独保留。\n");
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
    put_json(
        &mut files,
        &format!("{server_dir}catalog.json"),
        &json!({
            "name": name, "title": portal.display_name, "client": host, "version": env!("CARGO_PKG_VERSION")
        }),
    );
    files.insert(
        format!("{server_dir}catalog.cjs"),
        include_bytes!("sidebar/catalog.cjs").to_vec(),
    );
    files.insert(
        format!("{server_dir}view.html"),
        page(&portal.display_name, &links).into_bytes(),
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

fn page(title: &str, links: &[(&str, String)]) -> String {
    let buttons = links.iter().map(|(label, url)| {
        let url = html(url);
        format!("<li><button type=\"button\" data-url=\"{url}\">{}</button><small>{url}</small></li>", html(label))
    }).collect::<String>();
    let (head, rest) = include_str!("sidebar/view.html")
        .split_once("<!--title-->")
        .expect("sidebar title slot");
    let (body, tail) = rest.split_once("<!--links-->").expect("sidebar links slot");
    format!("{head}{}{body}{buttons}{tail}", html(title))
}

#[cfg(test)]
mod tests;
