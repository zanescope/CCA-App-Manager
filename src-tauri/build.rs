#[path = "build_support/flavor_config.rs"]
mod flavor_config;
#[path = "build_support/flavor_schema.rs"]
mod flavor_schema;

fn write_connection_flavor() -> Result<(), &'static str> {
    use std::{env, fs, path::PathBuf};

    println!("cargo:rerun-if-env-changed=CCA_FLAVOR_CONFIG");
    println!("cargo:rerun-if-env-changed=CCA_FLAVOR_LOGO_PATH");
    let config = env::var_os("CCA_FLAVOR_CONFIG").map(PathBuf::from);
    let logo = env::var_os("CCA_FLAVOR_LOGO_PATH").map(PathBuf::from);
    let compiled = flavor_config::compile_from_paths(config.as_deref(), logo.as_deref(), |path| {
        println!("cargo:rerun-if-changed={}", path.display());
    })?;
    let flavor = compiled.public;
    let out = PathBuf::from(env::var_os("OUT_DIR").ok_or("missing Cargo output directory")?);
    if let Some(portal) = &flavor.client_portal {
        println!("cargo:rustc-cfg=cca_client_portal");
        if portal.codex_in_process_sidebar {
            println!("cargo:rustc-cfg=cca_codex_account_sidebar");
        }
        if portal.codex_in_process_sidebar || compiled.account.balance.is_some() {
            if env::var("TARGET").as_deref() == Ok("x86_64-pc-windows-msvc") {
                let workspace = PathBuf::from(
                    env::var_os("CARGO_MANIFEST_DIR").ok_or("missing Cargo manifest directory")?,
                );
                let addon = workspace.join("../target/release/codex_sidebar_native.dll");
                println!("cargo:rerun-if-changed={}", addon.display());
                let policy = serde_json::to_vec(&(&flavor, &compiled.account))
                    .map_err(|_| "invalid plugin policy")?;
                let stamp = format!(
                    "cca-portal-inline-v1-{}",
                    hex::encode(ring::digest::digest(&ring::digest::SHA256, &policy))
                );
                let binary = fs::read(addon).unwrap_or_default();
                if binary.windows(stamp.len()).any(|w| w == stamp.as_bytes()) {
                    fs::write(out.join("codex-sidebar-native.dll"), binary)
                        .map_err(|_| "cannot embed Codex route switch addon")?;
                    println!("cargo:rustc-cfg=cca_codex_route_switch");
                } else if env::var("PROFILE").as_deref() == Ok("release") {
                    return Err("build the matching x64 desktop plugin with npm run tauri:build");
                }
            }
        }
        for placement in &portal.requested_host_placements {
            println!("cargo:warning=clientPortal: {placement}");
        }
    }
    let public =
        serde_json::to_vec(&flavor).map_err(|_| "cannot encode public connection policy")?;
    let account =
        serde_json::to_vec(&compiled.account).map_err(|_| "cannot encode portal probe policy")?;
    fs::write(out.join("portal-account-policy.json"), account)
        .map_err(|_| "cannot write portal probe policy")?;
    fs::write(out.join("connection-flavor.json"), public)
        .map_err(|_| "cannot write public connection policy")
}

fn decode_png_to_rgba_bin(bytes: &[u8]) -> Result<Vec<u8>, &'static str> {
    use std::io::Cursor;

    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_limits(png::Limits {
        bytes: 8 * 1024 * 1024,
    });
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder
        .read_info()
        .map_err(|_| "cannot read flavor icon PNG")?;
    let info = reader.info();
    if info.width == 0 || info.height == 0 || info.width > 512 || info.height > 512 {
        return Err("flavor icon dimensions out of range");
    }
    let mut buf = vec![0; reader.output_buffer_size().ok_or("invalid icon buffer")?];
    let frame = reader
        .next_frame(&mut buf)
        .map_err(|_| "cannot decode flavor icon frame")?;
    let raw = &buf[..frame.buffer_size()];
    let pixel_count = (frame.width as usize) * (frame.height as usize);
    let mut rgba = Vec::with_capacity(8 + pixel_count * 4);
    rgba.extend_from_slice(&frame.width.to_le_bytes());
    rgba.extend_from_slice(&frame.height.to_le_bytes());
    match frame.color_type {
        png::ColorType::Rgba => rgba.extend_from_slice(raw),
        png::ColorType::Rgb => {
            for &[r, g, b] in raw.as_chunks::<3>().0 {
                rgba.extend_from_slice(&[r, g, b, 255]);
            }
        }
        png::ColorType::GrayscaleAlpha => {
            for &[gray, alpha] in raw.as_chunks::<2>().0 {
                rgba.extend_from_slice(&[gray, gray, gray, alpha]);
            }
        }
        png::ColorType::Grayscale => {
            for &g in raw {
                rgba.extend_from_slice(&[g, g, g, 255]);
            }
        }
        png::ColorType::Indexed => return Err("unexpected indexed icon after EXPAND"),
    }
    if rgba.len() != 8 + pixel_count * 4 {
        return Err("decoded flavor icon size mismatch");
    }
    Ok(rgba)
}

fn extract_best_png_from_ico(ico: &[u8]) -> Option<&[u8]> {
    if ico.len() < 6 {
        return None;
    }
    let reserved = u16::from_le_bytes([ico[0], ico[1]]);
    let icon_type = u16::from_le_bytes([ico[2], ico[3]]);
    let count = u16::from_le_bytes([ico[4], ico[5]]) as usize;
    if reserved != 0 || icon_type != 1 || count == 0 || ico.len() < 6 + count * 16 {
        return None;
    }
    let mut best: Option<(u32, &[u8])> = None;
    for i in 0..count {
        let entry = &ico[6 + i * 16..6 + (i + 1) * 16];
        let dim = match entry[0] {
            0 => 256u32,
            n => n as u32,
        };
        let size = u32::from_le_bytes([entry[8], entry[9], entry[10], entry[11]]) as usize;
        let offset = u32::from_le_bytes([entry[12], entry[13], entry[14], entry[15]]) as usize;
        let Some(slice) = ico.get(offset..offset.saturating_add(size)) else {
            continue;
        };
        if !slice.starts_with(b"\x89PNG\r\n\x1a\n") {
            continue;
        }
        // Prefer crisp 64px-128px frames for titlebar/taskbar icons, else largest available.
        let score = match dim {
            64 => 1000,
            128 => 950,
            48 => 900,
            256 => 850,
            other => other,
        };
        if best.is_none_or(|(best_score, _)| score > best_score) {
            best = Some((score, slice));
        }
    }
    best.map(|(_, slice)| slice)
}

fn write_flavor_window_icon() -> Result<Option<std::path::PathBuf>, &'static str> {
    use std::{env, fs, path::PathBuf};

    println!("cargo:rerun-if-env-changed=CCA_FLAVOR_ICON_PATH");
    let out = PathBuf::from(env::var_os("OUT_DIR").ok_or("missing Cargo output directory")?);
    let icon_path = env::var_os("CCA_FLAVOR_ICON_PATH")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);

    let mut rgba_bin: Option<Vec<u8>> = None;
    if let Some(ref path) = icon_path {
        if !path.is_file() {
            return Err("CCA_FLAVOR_ICON_PATH does not point to a readable file");
        }
        println!("cargo:rerun-if-changed={}", path.display());
        let bytes = fs::read(path).map_err(|_| "cannot read CCA_FLAVOR_ICON_PATH")?;
        if let Some(png_bytes) = extract_best_png_from_ico(&bytes) {
            rgba_bin = Some(decode_png_to_rgba_bin(png_bytes)?);
        } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            rgba_bin = Some(decode_png_to_rgba_bin(&bytes)?);
        }
    }
    if rgba_bin.is_none() {
        if let Some(logo_path) = env::var_os("CCA_FLAVOR_LOGO_PATH")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
        {
            if let Ok(bytes) = fs::read(&logo_path) {
                if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
                    rgba_bin = Some(decode_png_to_rgba_bin(&bytes)?);
                }
            }
        }
    }
    if let Some(bin) = rgba_bin {
        fs::write(out.join("flavor-window-icon.bin"), bin)
            .map_err(|_| "cannot write flavor-window-icon.bin")?;
        println!("cargo:rustc-cfg=cca_flavor_window_icon");
    }
    Ok(icon_path.filter(|p| {
        p.extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("ico"))
    }))
}

fn embed_codex_portable_launcher() -> Result<(), &'static str> {
    use std::{env, fs, path::PathBuf};

    if env::var("TARGET").as_deref() != Ok("x86_64-pc-windows-msvc") {
        return Ok(());
    }
    let out = PathBuf::from(env::var_os("OUT_DIR").ok_or("missing Cargo output directory")?);
    let manifest_dir =
        PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").ok_or("missing Cargo manifest directory")?);
    let launcher = manifest_dir.join("../target/release/LaunchCodex.exe");
    println!("cargo:rerun-if-changed={}", launcher.display());
    if launcher.is_file() {
        fs::copy(&launcher, out.join("LaunchCodex.exe"))
            .map_err(|_| "cannot embed LaunchCodex.exe")?;
        println!("cargo:rustc-cfg=cca_codex_portable_launcher");
    } else if env::var("PROFILE").as_deref() == Ok("release") {
        return Err("build LaunchCodex.exe with npm run tauri:build");
    }
    Ok(())
}

fn main() {
    println!("cargo:rerun-if-changed=../compatibility/policy.json");
    println!("cargo:rerun-if-changed=../compatibility/default.json");
    if let Err(reason) = write_connection_flavor() {
        panic!("CCA_FLAVOR_CONFIG: {reason}");
    }
    if let Err(reason) = embed_codex_portable_launcher() {
        panic!("LaunchCodex: {reason}");
    }
    let custom_ico = match write_flavor_window_icon() {
        Ok(ico) => ico,
        Err(reason) => panic!("CCA_FLAVOR_ICON_PATH: {reason}"),
    };
    // TaskDialogIndirect is a loader import for Tauri's Windows runtime. Link
    // the v6 manifest into every executable, including the library test harness.
    // Keep Tauri's version and icon resources without a second resource #1.
    if std::env::var("TARGET").is_ok_and(|t| t.ends_with("windows-msvc")) {
        println!("cargo:rustc-link-arg=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg=/MANIFESTDEPENDENCY:type='win32' name='Microsoft.Windows.Common-Controls' version='6.0.0.0' processorArchitecture='*' publicKeyToken='6595b64144ccf1df' language='*'");
        let mut win_attrs = tauri_build::WindowsAttributes::new_without_app_manifest();
        if let Some(ico) = custom_ico {
            win_attrs = win_attrs.window_icon_path(ico);
        }
        tauri_build::try_build(tauri_build::Attributes::new().windows_attributes(win_attrs))
            .expect("failed to build Windows resources");
        // Tauri links its MSVC resources only into bin targets. WebView tests
        // load the icon from their own executable, so reuse the same resource
        // for integration tests without linking it twice into the manager.
        let resource =
            std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("resource.lib");
        println!("cargo:rustc-link-arg-tests={}", resource.display());
    } else {
        tauri_build::build();
    }
}
