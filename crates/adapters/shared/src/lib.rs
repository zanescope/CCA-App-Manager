//! Read-only rules shared by client adapters and the portable launcher.
use std::path::{Component, Path, PathBuf};

pub fn unsafe_link(path: &Path) -> bool {
    fs_guard::is_symlink_or_reparse(path).unwrap_or(true)
}

#[path = "../balance_helper.rs"]
mod balance_helper;

#[cfg(target_os = "macos")]
#[path = "../macos_cli.rs"]
mod macos_cli;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Cli {
    Codex,
    Claude,
}

pub fn cli_installed(client: Cli) -> bool {
    let name = match client {
        Cli::Codex => "codex",
        Cli::Claude => "claude",
    };
    #[cfg(target_os = "macos")]
    {
        macos_cli::installed(name)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let extensions: &[&str] = match client {
            Cli::Codex => &["", ".exe", ".cmd"],
            Cli::Claude => &["", ".exe", ".cmd", ".bat", ".ps1"],
        };
        let found = |dir: &Path| {
            extensions
                .iter()
                .any(|ext| dir.join(format!("{name}{ext}")).is_file())
        };
        if std::env::var_os("PATH")
            .is_some_and(|paths| std::env::split_paths(&paths).any(|path| found(&path)))
        {
            return true;
        }
        if client != Cli::Claude {
            return false;
        }
        let mut extra = Vec::new();
        if let Some(user) = directories::UserDirs::new() {
            for sub in [
                ".local/bin",
                ".claude/local",
                ".volta/bin",
                ".npm-global/bin",
                ".bun/bin",
            ] {
                extra.push(user.home_dir().join(sub));
            }
        }
        #[cfg(windows)]
        if let Ok(dir) = std::env::var("APPDATA") {
            extra.push(PathBuf::from(dir).join("npm"));
        }
        #[cfg(not(windows))]
        extra.extend([
            PathBuf::from("/opt/homebrew/bin"),
            PathBuf::from("/usr/local/bin"),
        ]);
        extra.iter().any(|dir| found(dir))
    }
}

pub fn bundled_codex_cli(payload: &Path) -> Option<PathBuf> {
    [
        "resources/codex.exe",
        "resources/bin/codex.exe",
        "resources/codex",
        "resources/bin/codex",
    ]
    .into_iter()
    .map(|rel| payload.join(rel))
    .find(|p| p.is_file())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchError {
    Unsafe,
    Segment,
    Layout,
}

pub fn launch_target(target: &str) -> Result<(), LaunchError> {
    let normalized = target.replace('\\', "/");
    if normalized.contains(':')
        || normalized.starts_with('/')
        || !normalized.to_ascii_lowercase().ends_with(".exe")
    {
        return Err(LaunchError::Unsafe);
    }
    let parts = Path::new(&normalized).components().collect::<Vec<_>>();
    if !parts
        .iter()
        .all(|part| matches!(part, Component::Normal(_)))
    {
        return Err(LaunchError::Segment);
    }
    let name = match parts.as_slice() {
        [Component::Normal(name)] => name,
        [Component::Normal(dir), Component::Normal(name)] if dir.eq_ignore_ascii_case("app") => {
            name
        }
        _ => return Err(LaunchError::Layout),
    };
    if name.eq_ignore_ascii_case("LaunchCodex.exe") {
        return Err(LaunchError::Layout);
    }
    Ok(())
}

pub fn contained_file(root: &Path, target: &Path) -> std::io::Result<PathBuf> {
    let invalid = || std::io::Error::new(std::io::ErrorKind::InvalidData, "unsafe portable path");
    let rel = target.strip_prefix(root).map_err(|_| invalid())?;
    if rel.components().any(|c| !matches!(c, Component::Normal(_))) {
        return Err(invalid());
    }
    for path in target.ancestors().take_while(|p| p.starts_with(root)) {
        if fs_guard::is_symlink_or_reparse(path)? {
            return Err(invalid());
        }
    }
    let file = target.canonicalize()?;
    if !file.starts_with(root) || !file.is_file() {
        return Err(invalid());
    }
    Ok(file)
}

pub fn valid_helper(exe: &str, digest: &str) -> bool {
    balance_helper::valid(exe, digest)
}

/// The declared authentication belongs to a compiled model endpoint. Legacy
/// configs omit the field entirely and keep their default Bearer contract.
pub fn valid_model_auth(endpoint: Option<&str>, protocol: Option<&str>) -> bool {
    match protocol {
        None => true,
        Some("openai" | "anthropic" | "anthropic-bearer" | "gemini") => endpoint.is_some(),
        Some(_) => false,
    }
}

pub fn valid_color(value: &str) -> bool {
    value.len() == 7 && value.starts_with('#') && value[1..].bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn valid_icon(icon: &str, reserved: impl Fn(&str) -> bool) -> bool {
    (icon.starts_with("data:image/svg+xml;base64,") || icon.starts_with("data:image/png;base64,"))
        && icon.len() <= 700_000
        && !icon.chars().any(char::is_control)
        && !reserved(icon)
}

pub fn valid_label(text: &str, reserved: impl Fn(&str) -> bool) -> bool {
    !text.trim().is_empty() && !text.chars().any(char::is_control) && !reserved(text)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Edges {
    Leading,
    Trailing,
    Both,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Sentinel<'a> {
    pub begin: &'a str,
    pub end: &'a str,
}
#[derive(Debug)]
pub struct InvalidSentinel;

impl Sentinel<'_> {
    pub fn contains(self, text: &str) -> bool {
        text.contains(self.begin) || text.contains(self.end)
    }

    pub fn wrap(self, payload: &str, edges: Edges) -> String {
        let before = if edges == Edges::Trailing { "" } else { "\n" };
        let after = if edges == Edges::Leading { "" } else { "\n" };
        format!("{before}{}\n{payload}\n{}{after}", self.begin, self.end)
    }

    /// A tag pair owns only the newlines contributed by its emitter.
    /// Multiple independent pairs are legal. Orphans and nesting are not.
    pub fn strip(self, text: &str, edges: Edges) -> Result<String, InvalidSentinel> {
        self.rewrite(text, Some(edges), |_| Ok(String::new()))
    }

    pub fn rewrite(
        self,
        text: &str,
        edges: Option<Edges>,
        mut restore: impl FnMut(&str) -> Result<String, InvalidSentinel>,
    ) -> Result<String, InvalidSentinel> {
        if self.begin.is_empty() || self.end.is_empty() {
            return Err(InvalidSentinel);
        }
        let mut result = text.to_owned();
        loop {
            let (start, end) = match (result.find(self.begin), result.find(self.end)) {
                (None, None) => return Ok(result),
                (Some(start), Some(end)) if start + self.begin.len() <= end => (start, end),
                _ => return Err(InvalidSentinel),
            };
            let body = &result[start + self.begin.len()..end];
            if body.contains(self.begin) {
                return Err(InvalidSentinel);
            }
            let replace = restore(body)?;
            if self.contains(&replace) {
                return Err(InvalidSentinel);
            }
            let mut lo = start;
            let mut hi = end + self.end.len();
            if matches!(edges, Some(Edges::Leading | Edges::Both))
                && lo > 0
                && result.as_bytes()[lo - 1] == b'\n'
            {
                lo -= 1;
            }
            if matches!(edges, Some(Edges::Trailing | Edges::Both))
                && result.as_bytes().get(hi) == Some(&b'\n')
            {
                hi += 1;
            }
            result.replace_range(lo..hi, &replace);
        }
    }
}

#[cfg(test)]
mod tests;

pub fn windows_native_arch(machine: u16) -> Option<&'static str> {
    match machine {
        0xaa64 => Some("aarch64"),
        0x8664 => Some("x86_64"),
        0x014c => Some("x86"),
        _ => None,
    }
}

/// The package catalog follows the physical system. The self-updater
/// must continue to target the architecture of the running manager.
pub fn system_architecture() -> &'static str {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, IsWow64Process2};
        let (mut process, mut native) = (0, 0);
        // SAFETY: the current-process pseudo handle is valid and both
        // machine values are distinct, writable u16s.
        if unsafe { IsWow64Process2(GetCurrentProcess(), &mut process, &mut native) } != 0 {
            if let Some(arch) = windows_native_arch(native) {
                return arch;
            }
        }
    }
    std::env::consts::ARCH
}

pub fn package_arch_priority(name: &str, system: &str) -> u8 {
    let packaged = name
        .split('_')
        .nth(2)
        .unwrap_or_default()
        .to_ascii_lowercase();
    match (system, packaged.as_str()) {
        ("aarch64", "arm64") | ("x86_64", "x64") => 3,
        (_, "neutral") => 2,
        ("aarch64", "x64") => 1,
        _ => 0,
    }
}

#[cfg(windows)]
pub fn program_files_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    for key in ["ProgramW6432", "ProgramFiles"] {
        if let Some(path) = std::env::var_os(key)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
        {
            if !roots.contains(&path) {
                roots.push(path);
            }
        }
    }
    if roots.is_empty() {
        roots.push(PathBuf::from(r"C:\Program Files"));
    }
    roots
}

#[test]
fn package_priority_tracks_native_os_not_manager_abi() {
    let a = "Claude_1.0.0.0_arm64__sample";
    let x = "Claude_1.0.0.0_x64__sample";
    assert!(package_arch_priority(a, "aarch64") > package_arch_priority(x, "aarch64"));
    assert!(package_arch_priority(x, "x86_64") > package_arch_priority(a, "x86_64"));
    assert_eq!(package_arch_priority("fake_arm64", "aarch64"), 0);
}
