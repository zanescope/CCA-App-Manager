use super::*;
use adapter_codex::account_portal::{plan_account_sidebar, reapply_on_view, SidebarError};

fn pe(machine: u16) -> Vec<u8> {
    let mut image = vec![0; 1024];
    image[..2].copy_from_slice(b"MZ");
    image[60..64].copy_from_slice(&128u32.to_le_bytes());
    image[128..132].copy_from_slice(b"PE\0\0");
    image[132..134].copy_from_slice(&machine.to_le_bytes());
    image[134..136].copy_from_slice(&1u16.to_le_bytes());
    image[148..150].copy_from_slice(&240u16.to_le_bytes());
    image[152..154].copy_from_slice(&0x20bu16.to_le_bytes());
    image[212..216].copy_from_slice(&512u32.to_le_bytes());
    image[260..264].copy_from_slice(&16u32.to_le_bytes());
    image[392..397].copy_from_slice(b".text");
    image[400..404].copy_from_slice(&512u32.to_le_bytes());
    image[404..408].copy_from_slice(&4096u32.to_le_bytes());
    image[408..412].copy_from_slice(&512u32.to_le_bytes());
    image[412..416].copy_from_slice(&512u32.to_le_bytes());
    image
}

#[test]
fn validation_only_addon_abi_requires_a_valid_matching_pe_even_without_a_balance_helper() {
    let tmp = tempdir().unwrap();
    let app = tmp.path().join("app.asar");
    let exe = tmp.path().join("Codex.exe");
    let mut builder = AsarFixtureBuilder::new();
    builder
        .add_text("package.json", r#"{"version":"26.1209.41427","main":".vite/build/early-bootstrap.js"}"#)
        .add_text(".vite/build/early-bootstrap-916-test.js", r#"this.executionHostRegistry.add("local",F),this.appServerConnectionRegistry=new tk.Qjw,this.appServerConnectionRegistry.addConnection("local",R);"#)
        .add_text(".vite/build/preload.js", "module.exports={};");
    let (stock, hash) = builder.build_bytes().unwrap();
    fs::write(&app, &stock).unwrap();
    let policy = AccountSidebarPolicy::validation_only("https://api.example.com/v1/models", 15)
        .unwrap()
        .with_route_switch("fixture", false, ["api.example.com".to_owned()]);
    let plan = |addon: &[u8]| {
        plan_account_sidebar(
            &app,
            &exe,
            &policy,
            AccountSidebarAssets {
                main: b"module.exports={install(){}};",
                preload: b"const routeSwitchEnabled = false;\nconst balanceEnabled = true;",
                route_switch: Some((b"module.exports={install(){}};", addon)),
            },
        )
    };
    let slot = build_synthetic_electron_exe(&[("app.asar", &hash)]);
    for machine in [0x8664, 0xaa64, 0xa641, 0xa64e] {
        let mut host = pe(machine);
        host.extend_from_slice(&slot);
        fs::write(&exe, &host).unwrap();
        let spec = plan(&pe(machine)).unwrap();
        let patched = patch_asar_with_spec(stock.clone(), &spec).unwrap();
        let installed = parse_asar_bytes(patched.bytes).unwrap();
        assert_eq!(
            installed
                .read_entry_bytes(".vite/build/cca-route-switch.node")
                .unwrap(),
            pe(machine)
        );
        let stock_view = parse_asar_bytes(stock.clone()).unwrap();
        assert!(reapply_on_view(&installed, &stock_view, Some(&exe)).is_ok());
        assert!(matches!(
            reapply_on_view(&installed, &stock_view, None),
            Err(SidebarError::AddonArchitecture)
        ));
        for other in [0x8664, 0xaa64, 0xa641, 0xa64e] {
            if other != machine {
                assert!(
                    matches!(plan(&pe(other)), Err(SidebarError::AddonArchitecture)),
                    "{machine:#x} must reject {other:#x}"
                );
                let mismatched = tmp.path().join("other.exe");
                fs::write(&mismatched, pe(other)).unwrap();
                assert!(matches!(
                    reapply_on_view(&installed, &stock_view, Some(&mismatched)),
                    Err(SidebarError::AddonArchitecture)
                ));
            }
        }
        assert!(plan(b"MZ").is_err());
        assert_eq!(fs::read(&exe).unwrap(), host);
        assert_eq!(fs::read(&app).unwrap(), stock);
    }
    fs::write(&exe, slot).unwrap();
    assert!(plan(&pe(0x8664)).is_err());
}
