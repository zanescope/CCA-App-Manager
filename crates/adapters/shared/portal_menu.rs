// SPDX-License-Identifier: AGPL-3.0-only
// Only public menu labels are available before IPC. The main process still owns
// destinations, credentials and the allowlist used when opening an action.
pub(super) fn preload<'a>(
    source: &str,
    brand: &str,
    actions: impl Iterator<Item = (&'a str, &'a str)>,
) -> String {
    let actions: Vec<_> = actions
        .map(|(id, label)| serde_json::json!({ "id": id, "label": label }))
        .collect();
    let menu = serde_json::json!({ "brandName": brand, "actions": actions });
    source.replacen(
        r#"const portalMenu = { brandName: "CCA", actions: [] };"#,
        &format!("const portalMenu = {menu};"),
        1,
    )
}

#[test]
fn portal_menu_is_embedded_before_the_first_route_reply() {
    let actions = [
        ("balance", "充值"),
        ("usage", "使用记录对账"),
        ("keys", "API 密钥与分组"),
    ];
    let script = preload(super::PORTAL_PRELOAD_JS, "Fixture", actions.into_iter());
    let menu = script
        .lines()
        .find_map(|line| {
            line.trim()
                .strip_prefix("const portalMenu = ")?
                .strip_suffix(';')
        })
        .expect("public menu in preload");
    let value: serde_json::Value = serde_json::from_str(menu).unwrap();
    assert_eq!(value["brandName"], "Fixture");
    for (idx, (id, label)) in actions.iter().enumerate() {
        assert_eq!(
            value["actions"][idx],
            serde_json::json!({ "id": id, "label": label })
        );
    }
}
