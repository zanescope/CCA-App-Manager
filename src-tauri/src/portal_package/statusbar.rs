//! Optional status-bar extension for the VS Code-compatible Antigravity IDE.
use super::{archive, package_name, public_links, put_json, Files};
use crate::flavor::BuildFlavor;
use crate::portal::{enabled_portal, ClientPortalPackage, PortalClient};
use serde_json::json;

// XML metadata stays fixed or uses generated identifiers. User-provided text is JSON only.
const CONTENT_TYPES: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="vsixmanifest" ContentType="text/xml"/>
  <Default Extension="json" ContentType="application/json"/>
  <Default Extension="cjs" ContentType="application/javascript"/>
</Types>"#;

pub(crate) fn export_statusbar(flavor: &BuildFlavor) -> Result<ClientPortalPackage, &'static str> {
    let client = PortalClient::Antigravity;
    let portal = enabled_portal(flavor, client).ok_or("此发行版未启用 Antigravity 入口")?;
    // Only the website action applies to the IDE. It has no managed connection slot.
    let mut links = public_links(flavor, client)?;
    links.retain(|(_, url)| url.starts_with("https://"));
    if links.is_empty() {
        return Err("此客户端没有可导出的快捷入口");
    }
    let actions: Vec<_> = links
        .into_iter()
        .map(|(label, url)| json!({"label":label, "url":url}))
        .collect();
    let name = package_name(flavor, &portal.portal_id);
    let setting = format!("{name}.statusBarEnabled");
    let command = format!("{name}.showPortal");
    let version = env!("CARGO_PKG_VERSION");
    let engine = "^1.90.0";
    let title = &portal.display_name;
    let package = json!({
        "name": name, "publisher": "cca-app-manager", "displayName": title, "version":version,
        "engines":{"vscode":engine}, "extensionKind":["ui"], "categories":["Other"],
        "description":"在编辑器右侧状态栏中按需打开此发行版的公开服务链接。",
        "activationEvents":["onStartupFinished"], "main":"./statusbar.cjs",
        "capabilities":{"untrustedWorkspaces":{"supported":true},"virtualWorkspaces":{"supported":true}},
        "contributes":{
            "configuration":{"title":title,"properties":{
                (setting.clone()):{"type":"boolean","scope":"application","default":portal.default_opt_in,
                    "description":"在右侧状态栏显示本发行版的服务入口。"}
            }},
            "commands":[{"command":command,"title":"打开服务链接","category":title}],
            "menus":{"commandPalette":[{"command":command,"when":format!("config.{setting}")}]}
        }
    });
    let mut files = Files::new();
    files.insert(
        "[Content_Types].xml".into(),
        CONTENT_TYPES.as_bytes().into(),
    );
    let manifest = format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<PackageManifest Version="2.0.0" xmlns="http://schemas.microsoft.com/developer/vsx-schema/2011">
  <Metadata>
    <Identity Language="en-US" Id="{name}" Version="{version}" Publisher="cca-app-manager"/>
    <DisplayName>CCA client portal</DisplayName>
    <Description xml:space="preserve">Optional client portal for the editor status bar.</Description>
    <Categories>Other</Categories>
    <Properties>
      <Property Id="Microsoft.VisualStudio.Code.Engine" Value="{engine}"/>
      <Property Id="Microsoft.VisualStudio.Code.ExtensionKind" Value="ui"/>
    </Properties>
  </Metadata>
  <Installation><InstallationTarget Id="Microsoft.VisualStudio.Code"/></Installation>
  <Dependencies/>
  <Assets><Asset Type="Microsoft.VisualStudio.Code.Manifest" Path="extension/package.json" Addressable="true"/></Assets>
</PackageManifest>"#
    );
    files.insert("extension.vsixmanifest".into(), manifest.into_bytes());
    put_json(&mut files, "extension/package.json", &package);
    put_json(
        &mut files,
        "extension/portal.json",
        &json!({
            "name":name, "title":title, "setting":setting, "command":command, "actions":actions
        }),
    );
    files.insert(
        "extension/statusbar.cjs".into(),
        include_bytes!("statusbar.cjs").to_vec(),
    );
    archive(files, &name, "antigravity-ide.vsix")
}
