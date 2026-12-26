//! App-scoped, no-input macOS Services. Installation is performed by the user.
use super::{archive, package_name, ClientPortalPackage, Files};
use crate::flavor::BuildFlavor;
use crate::portal::{enabled_portal, native_menu_requested, official_link, PortalClient};

pub(crate) fn export(
    flavor: &BuildFlavor,
    client: PortalClient,
) -> Result<ClientPortalPackage, &'static str> {
    let (host, bundle_id) = match client {
        PortalClient::Codex => ("codex", "com.openai.codex"),
        PortalClient::Claude => ("claude", "com.anthropic.claudefordesktop"),
        PortalClient::Antigravity => return Err("此客户端没有 macOS 服务菜单"),
    };
    let portal = enabled_portal(flavor, client)
        .filter(|portal| native_menu_requested(portal, client))
        .ok_or("此发行版未启用对应客户端的原生菜单")?;
    let url = official_link(flavor, client).ok_or("此发行版没有切回官方预览入口")?;
    // Only validated identifiers may be interpolated into the fixed AppleScript literal.
    for id in [flavor.flavor_id.as_str(), portal.portal_id.as_str()] {
        if id.is_empty()
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err("预览链接包含无效的发行版或入口标识");
        }
    }
    if !portal.display_name.chars().all(|c| matches!(c, '\u{20}'..='\u{d7ff}' | '\u{e000}'..='\u{fffd}' | '\u{10000}'..='\u{10ffff}')) {
        return Err("菜单名称含无效的字符");
    }
    let name = package_name(flavor, &portal.portal_id);
    let workflow = format!("{name}-{host}-official.workflow");
    let info = format!(
        include_str!("mac_services/info.plist"),
        title = xml_text(&portal.display_name),
        bundle_id = bundle_id
    );
    let document = format!(
        include_str!("mac_services/document.wflow"),
        url = xml_text(&url),
        bundle_id = bundle_id
    );
    let title = super::markdown_label(&portal.display_name);
    let manager = super::markdown_label(&flavor.branding.app_name);
    let readme = format!(
        "请先安装并打开「{manager}」，使它注册预览链接。\n\n\
         解压后双击 `{workflow}` 安装快速操作，或将它复制到个人目录 `~/Library/Services/`。\
         在系统设置的「键盘 → 键盘快捷键 → 服务」中启用该服务。重新打开目标应用，从应用菜单选择「服务 → {title} · 预览切回官方」。\
         在管理器中核对变更，确认后才会切换。\n\n\
         卸载时从 `~/Library/Services/` 移出 `{workflow}`，然后重新打开目标应用。\n"
    );
    let files = Files::from([
        ("README.md".into(), readme.into_bytes()),
        (format!("{workflow}/Contents/Info.plist"), info.into_bytes()),
        (
            format!("{workflow}/Contents/document.wflow"),
            document.into_bytes(),
        ),
    ]);
    archive(files, &name, &format!("{host}-mac-services.zip"))
}

fn xml_text(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(test)]
mod tests;
