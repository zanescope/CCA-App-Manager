//! Discovery hints only. Recheck mount and package ownership at the write boundary.
use std::path::{Path, PathBuf};

fn mount(line: &str) -> Option<(PathBuf, bool, bool)> {
    let (head, tail) = line.split_once(" - ")?;
    let mut fields = head.split_whitespace();
    let path = fields
        .nth(4)?
        .replace("\\040", " ")
        .replace("\\011", "\t")
        .replace("\\012", "\n")
        .replace("\\134", "\\");
    let flags = fields.next()?;
    let mut fs = tail.split_whitespace();
    let kind = fs.next()?;
    let device = fs.next()?;
    let readonly = flags
        .split(',')
        .chain(fs.next()?.split(','))
        .any(|option| option == "ro");
    let appimage = kind == "squashfs"
        || kind.starts_with("fuse")
            && (readonly
                || path.contains("/.mount_")
                || device.to_ascii_lowercase().ends_with(".appimage")
                || kind.contains("AppImage"));
    Some((PathBuf::from(path), readonly, appimage))
}

fn classify(root: &Path, info: &str, readonly: bool, owned: bool) -> &'static str {
    let entry = info
        .lines()
        .filter_map(mount)
        .filter(|(mount, ..)| root.starts_with(mount))
        .max_by_key(|(mount, ..)| mount.components().count());
    if matches!(entry, Some((_, _, true))) {
        "linux-appimage"
    } else if readonly
        || owned
        || matches!(entry, Some((_, true, _)))
        || root.starts_with("/usr")
        || root.starts_with("/opt")
    {
        "linux-system"
    } else {
        "linux-portable"
    }
}

// Consult local package manifests only. Never spawn a package manager
// during discovery (some create locks, caches or network sessions).
#[cfg(target_os = "linux")]
fn listed_by_package(root: &Path) -> bool {
    let member = root.join("resources/app.asar");
    let Ok(member) = member.strip_prefix("/") else {
        return false;
    };
    let contains = |p: &Path| {
        std::fs::symlink_metadata(p).is_ok_and(|m| m.is_file() && m.len() <= 8 * 1024 * 1024)
            && std::fs::read_to_string(p).is_ok_and(|text| {
                text.lines()
                    .any(|line| Path::new(line.trim_start_matches('/')) == member)
            })
    };
    for (dir, deb) in [
        ("/var/lib/dpkg/info", true),
        ("/var/lib/pacman/local", false),
    ] {
        if let Ok(entries) = std::fs::read_dir(dir) {
            for e in entries.flatten() {
                let name = e.file_name();
                let name = name.to_string_lossy();
                if !name.contains("antigravity") {
                    continue;
                }
                if deb && name.ends_with(".list") && contains(&e.path())
                    || !deb
                        && e.file_type().is_ok_and(|t| t.is_dir())
                        && contains(&e.path().join("files"))
                {
                    return true;
                }
            }
        }
    }
    false
}

#[cfg(target_os = "linux")]
pub fn kind(root: &Path) -> &'static str {
    use std::os::unix::fs::MetadataExt;
    // A user-owned unpacked copy is independent of a system package. Package
    // directories and a read-only remount must not become writable by UID 0.
    let system = std::fs::metadata(root)
        .is_ok_and(|m| m.uid() == 0 && !root.starts_with("/tmp") && !root.starts_with("/var/tmp"));
    let ro = rustix::fs::statvfs(root)
        .is_ok_and(|s| s.f_flag.contains(rustix::fs::StatVfsMountFlags::RDONLY));
    classify(
        root,
        &std::fs::read_to_string("/proc/self/mountinfo").unwrap_or_default(),
        ro,
        system || listed_by_package(root),
    )
}

pub(crate) fn include_mounts(
    candidates: &mut Vec<PathBuf>,
    mounts: impl IntoIterator<Item = PathBuf>,
) {
    for mount in mounts {
        if !candidates.contains(&mount) {
            candidates.push(mount);
        }
    }
}

#[cfg(target_os = "linux")]
pub(super) fn appimages() -> Vec<PathBuf> {
    use std::os::unix::fs::MetadataExt;
    let mut roots = Vec::new();
    let mounts = std::fs::read_to_string("/proc/self/mountinfo").unwrap_or_default();
    for (mount, _, app) in mounts.lines().filter_map(mount) {
        if !app || !mount.is_absolute() || mount == Path::new("/") {
            continue;
        }
        for rel in [
            "",
            "usr/lib/antigravity",
            "usr/share/antigravity",
            "opt/Antigravity",
        ] {
            let root = mount.join(rel);
            if !root.join("antigravity").is_file()
                || !std::fs::metadata(&root)
                    .is_ok_and(|m| m.uid() == rustix::process::geteuid().as_raw() || m.uid() == 0)
            {
                continue;
            }
            let archive = root.join("resources/app.asar");
            if !crate::is_real_non_link_dir(&root)
                || !crate::is_real_non_link_dir(&root.join("resources"))
                || !std::fs::symlink_metadata(&archive).is_ok_and(|m| m.is_file())
            {
                continue;
            }
            if asar_core::open_header(&archive).is_ok_and(|a| crate::is_standalone_app_archive(&a))
            {
                roots.push(root);
                break;
            }
        }
    }
    roots.sort();
    roots.dedup();
    roots
}

#[test]
fn mount_flags_and_component_boundaries_override_portable_labels() {
    let mounts="1 0 0:0 / / rw - ext4 /dev/x rw\n2 1 0:2 / /tmp/.mount_Test\\040One ro - fuse.AppImage image rw\n3 1 0:3 / /home/user/system rw - ext4 device ro\n4 1 0:4 / /srv/host rw - squashfs image rw";
    for (p, k) in [
        ("/tmp/.mount_Test One/usr", "linux-appimage"),
        ("/srv/host", "linux-appimage"),
        ("/home/user/system/root", "linux-system"),
        ("/home/user/system2", "linux-portable"),
        ("/opt/Antigravity", "linux-system"),
    ] {
        assert_eq!(classify(Path::new(p), mounts, false, false), k);
    }
    assert_eq!(
        classify(Path::new("/home/a"), mounts, true, false),
        "linux-system"
    );
    assert_eq!(
        classify(Path::new("/home/a"), mounts, false, true),
        "linux-system"
    );
}

#[test]
fn every_distinct_appimage_survives_alongside_the_system_installation() {
    let mut roots = vec![PathBuf::from("/opt/Antigravity")];
    let mounts = [
        "/tmp/.mount_AG1",
        "/tmp/.mount_AG2",
        "/tmp/.mount_AG1",
        "/opt/Antigravity",
    ]
    .map(PathBuf::from);
    include_mounts(&mut roots, mounts);
    assert_eq!(
        roots,
        ["/opt/Antigravity", "/tmp/.mount_AG1", "/tmp/.mount_AG2"].map(PathBuf::from)
    );
}
