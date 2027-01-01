//! Project the verified catalog into per-platform desktop version lists.
//! The publisher owns the history. Never synthesize sources or rewrite catalog bytes.

use installer::{compare_dotted_versions, CatalogAppEntry, CatalogAppKind};
use std::cmp::Ordering;

const HISTORY_LIMIT: usize = 5;

fn release_day(version: &str) -> Option<(u64, u64)> {
    let version = version.trim_start_matches(['v', 'V']).split('+').next()?;
    let mut parts = version.split('.');
    Some((parts.next()?.parse().ok()?, parts.next()?.parse().ok()?))
}

// A three-part release and a four-part MSIX use different build counters
// on the same day. The publisher already ordered those by package identity.
// Treat the whole mixed day as a tie, avoiding a non-transitive comparator.
fn newest_first(rows: &mut [Candidate<'_>]) {
    let mut schemes = std::collections::BTreeMap::<_, (bool, bool)>::new();
    for entry in rows.iter().map(|r| r.entry).filter(|e| {
        e.id == "codex-desktop"
            && e.platform.starts_with("windows-")
            && (e.installer_kind == installer::InstallerKind::NativeInstaller
                || e.system_product_id.is_some())
    }) {
        if let Some(day) = release_day(&entry.version) {
            let (app, package) = schemes.entry(day).or_default();
            match entry
                .version
                .split('+')
                .next()
                .unwrap_or_default()
                .split('.')
                .count()
            {
                3 => *app = true,
                4 => *package = true,
                _ => {}
            }
        }
    }
    rows.sort_by(|a, b| {
        let (a, b) = (a.entry, b.entry);
        if release_day(&a.version).is_some_and(|day| {
            schemes.get(&day) == Some(&(true, true)) && release_day(&b.version) == Some(day)
        }) {
            return Ordering::Equal;
        }
        compare_dotted_versions(&b.version, &a.version).unwrap_or(Ordering::Equal)
    });
}

/// Keep the signed bytes and the source selection intact. Only the desktop
/// projection is bounded. A pinned catalog never gains unsigned candidates.
pub(super) fn window(entries: &[CatalogAppEntry]) -> Vec<&CatalogAppEntry> {
    project(entries, None)
}

pub(super) fn catalog_window(catalog: &installer::VerifiedCatalog) -> Vec<&CatalogAppEntry> {
    let entries = &catalog.manifest.apps;
    if !entries
        .iter()
        .any(|entry| catalog.package_metadata(entry).is_some())
    {
        return window(entries);
    }
    project(entries, Some(catalog))
}

#[derive(Clone, Copy)]
struct Candidate<'a> {
    entry: &'a CatalogAppEntry,
    app: Option<&'a str>,
    package: Option<&'a str>,
}

impl Candidate<'_> {
    fn compare_revision(&self, other: &Self) -> Ordering {
        match (self.package, other.package) {
            (Some(a), Some(b)) => compare_dotted_versions(b, a).unwrap_or(Ordering::Equal),
            (a, b) => b.is_some().cmp(&a.is_some()),
        }
    }

    fn duplicates(&self, other: &Self) -> bool {
        self.entry.sha256.eq_ignore_ascii_case(&other.entry.sha256)
            || compare_dotted_versions(&self.entry.version, &other.entry.version)
                == Some(Ordering::Equal)
            || self
                .app
                .zip(other.app)
                .is_some_and(|(a, b)| compare_dotted_versions(a, b) == Some(Ordering::Equal))
    }
}

fn project<'a>(
    entries: &'a [CatalogAppEntry],
    catalog: Option<&'a installer::VerifiedCatalog>,
) -> Vec<&'a CatalogAppEntry> {
    // A download must resolve exactly one catalog row before source or
    // digest selection. Exclude collisions before they consume a history
    // slot, without rejecting unrelated platforms or the pinned runtime.
    let key = |row: &'a CatalogAppEntry| (&row.id, &row.platform, &row.version);
    let mut keys = std::collections::BTreeMap::new();
    for entry in entries {
        *keys.entry(key(entry)).or_insert(0_usize) += 1;
    }
    let mut projected = Vec::new();
    let mut by_track = std::collections::BTreeMap::<_, Vec<&CatalogAppEntry>>::new();
    for entry in entries {
        if !desktop(entry) {
            projected.push(entry);
        } else if keys[&key(entry)] == 1 && installer::is_stable_version(&entry.version) {
            by_track
                .entry((&entry.id, &entry.platform))
                .or_default()
                .push(entry);
        }
    }
    for (_, rows) in by_track {
        let mut candidates: Vec<_> = rows
            .into_iter()
            .map(|entry| {
                let metadata = catalog.and_then(|c| c.package_metadata(entry));
                Candidate {
                    entry,
                    app: metadata.and_then(|m| m.app_version.as_deref()),
                    package: metadata.and_then(|m| m.package_version.as_deref()),
                }
            })
            .filter(|r| {
                r.app.is_none_or(installer::is_stable_version)
                    && r.package.is_none_or(installer::is_stable_version)
            })
            .collect();
        // Compare release counters only within one identity domain. Package-only
        // rows use remaining slots, never a slot between proven application labels.
        let mut known = Vec::new();
        candidates.retain(|row| {
            if let Some(app) = row.app {
                known.push((app, *row));
                false
            } else {
                true
            }
        });
        known.sort_by(|(av, a), (bv, b)| {
            compare_dotted_versions(bv, av)
                .unwrap_or(Ordering::Equal)
                .then_with(|| a.compare_revision(b))
        });
        if candidates.iter().all(|row| row.package.is_some()) {
            candidates.sort_by(Candidate::compare_revision);
        } else {
            newest_first(&mut candidates);
        }
        let mut chosen: Vec<Candidate<'_>> = Vec::new();
        for row in known.into_iter().map(|(_, row)| row).chain(candidates) {
            if chosen.iter().any(|seen| seen.duplicates(&row)) {
                continue;
            }
            chosen.push(row);
            if chosen.len() == HISTORY_LIMIT {
                break;
            }
        }
        projected.extend(chosen.into_iter().map(|row| row.entry));
    }
    projected
}
fn desktop(entry: &CatalogAppEntry) -> bool {
    entry.kind == CatalogAppKind::Desktop
        && matches!(
            entry.id.as_str(),
            "codex-desktop" | "claude-desktop" | "antigravity-desktop"
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use installer::{
        verify_and_parse_manifest, CatalogManifest, CatalogSource, CatalogTrustPolicy,
        InstallerKind,
    };

    const PUBLIC_CATALOG: &str =
        "https://raw.githubusercontent.com/zanescope/cca-app-mirror/main/catalog/catalog.json";

    #[test]
    fn rolling_window_keeps_five_stable_distinct_versions_per_platform() {
        let mut rows = catalog().apps;
        let mut add = |label: &str, hash: &str| {
            let mut entry = rows[0].clone();
            entry.version = label.into();
            entry.sha256 = hash.repeat(64);
            rows.push(entry);
        };
        for (v, h) in [
            ("2.12-beta.2", "b"),
            ("2.11", "a"),
            ("2.10.0.0", "c"),
            ("2.9", "d"),
            ("2.8", "e"),
            ("2.7", "f"),
            ("2.6", "1"),
            ("2.5", "2"),
        ] {
            add(v, h);
        }
        let chosen = window(&rows);
        let codex: Vec<_> = chosen.iter().filter(|e| e.id == "codex-desktop").collect();
        assert_eq!(codex.len(), 5);
        assert!(codex.iter().all(|e| !e.version.contains('-')));
        assert_eq!(
            codex
                .iter()
                .map(|e| &e.sha256)
                .collect::<std::collections::HashSet<_>>()
                .len(),
            5
        );
        assert_eq!(chosen.len(), 7);
    }

    #[test]
    fn catalog_window_ranks_verified_applications_before_package_builds_and_keeps_latest_revision()
    {
        let mut source = serde_json::to_value(catalog()).unwrap();
        let base = source["apps"][0].clone();
        let rows = [
            ("26.1218.41000", "26.1218.9600.0", "a"),
            ("26.1218.41000", "26.1218.9700.0", "b"),
            ("26.1218.42000", "26.1218.9000.0", "c"),
            ("26.1218.40000", "26.1218.9800.0", "d"),
            ("26.1218.39000", "26.1218.9200.0", "e"),
            ("26.1218.38000", "26.1218.9300.0", "f"),
            ("26.1218.37000", "26.1218.9400.0", "1"),
        ]
        .map(|(app, package, digest)| {
            let mut row = base.clone();
            row["version"] = package.into();
            row["appVersion"] = app.into();
            row["packageVersion"] = package.into();
            row["packageFormat"] = "msix".into();
            row["sha256"] = digest.repeat(64).into();
            row
        });
        source["apps"] = serde_json::json!(rows);
        let verified = verify_and_parse_manifest(
            &serde_json::to_vec(&source).unwrap(),
            PUBLIC_CATALOG,
            None,
            &CatalogTrustPolicy::default(),
        )
        .unwrap();
        assert_eq!(
            catalog_window(&verified)
                .iter()
                .map(|r| &r.sha256[..1])
                .collect::<Vec<_>>(),
            ["c", "b", "d", "e", "f"]
        );
    }

    #[test]
    fn known_applications_share_a_total_order_when_package_only_rows_have_opposite_build_numbers() {
        let mut raw = serde_json::to_value(catalog()).unwrap();
        let rows = [
            ("2.1.2.0", Some("2.1.5")),
            ("2.1.3.0", None),
            ("2.1.5.0", Some("2.1.4")),
        ];
        let entries = rows
            .into_iter()
            .enumerate()
            .map(|(i, (shell, app))| {
                let mut item = raw["apps"][0].clone();
                item["sha256"] = i.to_string().repeat(64).into();
                item["version"] = shell.into();
                item["packageVersion"] = shell.into();
                item["packageFormat"] = "msix".into();
                if let Some(app) = app {
                    item["appVersion"] = app.into();
                }
                item
            })
            .collect::<Vec<_>>();
        raw["apps"] = entries.into();
        let source = verify_and_parse_manifest(
            &serde_json::to_vec(&raw).unwrap(),
            PUBLIC_CATALOG,
            None,
            &CatalogTrustPolicy::default(),
        )
        .unwrap();
        assert_eq!(
            catalog_window(&source)
                .iter()
                .map(|entry| entry.version.as_str())
                .collect::<Vec<_>>(),
            ["2.1.2.0", "2.1.5.0", "2.1.3.0"]
        );
    }

    #[test]
    fn mixed_store_labels_keep_the_publishers_same_day_order() {
        let base = catalog().apps[0].clone();
        let rows = [
            ("26.1218.5800.0", "a"),
            ("26.1218.42000", "b"),
            ("26.1217.9000.0", "c"),
            ("26.1219.5500.0", "d"),
            ("26.1217.9100.0", "e"),
            ("26.1218.41000", "f"),
        ]
        .map(|(version, digest)| CatalogAppEntry {
            version: version.into(),
            sha256: digest.repeat(64),
            ..base.clone()
        });
        assert_eq!(
            window(&rows)
                .iter()
                .map(|e| e.version.as_str())
                .collect::<Vec<_>>(),
            [
                "26.1219.5500.0",
                "26.1218.5800.0",
                "26.1218.42000",
                "26.1218.41000",
                "26.1217.9100.0"
            ]
        );
    }

    fn catalog() -> CatalogManifest {
        let apps = ["codex", "claude", "antigravity"].map(|app| {
            let ext = if app == "codex" { "msix" } else { "exe" };
            CatalogAppEntry {
                id: format!("{app}-desktop"),
                kind: CatalogAppKind::Desktop,
                version: "2.10.0".into(),
                platform: "windows-x64".into(),
                installer_kind: InstallerKind::NativeInstaller,
                system_product_id: None,
                size_bytes: 50,
                sha256: "a".repeat(64),
                sources: vec![CatalogSource {
                    kind: "mirror".into(),
                    region_hint: None,
                    priority: 1,
                    url: format!("https://mirror.example/{app}-2.10.0.{ext}"),
                }],
                release_notes_url: None,
                binary_name: None,
            }
        });
        CatalogManifest {
            schema_version: 1,
            published_at: "2026-12-23".into(),
            apps: apps.to_vec(),
            allowed_redirect_hosts: vec![],
        }
    }

    #[test]
    fn ambiguous_download_keys_do_not_take_a_slot_or_affect_other_platforms() {
        let original = catalog().apps[0].clone();
        let entries = ["3.0", "3.0", "2.9", "2.8", "2.7", "2.6", "2.5"]
            .into_iter()
            .enumerate()
            .map(|(idx, version)| CatalogAppEntry {
                version: version.into(),
                sha256: format!("{idx:064x}"),
                ..original.clone()
            })
            .chain([CatalogAppEntry {
                version: "3.0".into(),
                platform: "windows-arm64".into(),
                ..original.clone()
            }])
            .collect::<Vec<_>>();
        assert!(super::super::select_catalog_entry(
            &entries,
            &original.id,
            "3.0",
            &original.platform
        )
        .is_err());
        let visible = window(&entries);
        assert_eq!(visible.len(), 6);
        for row in visible {
            let resolved =
                super::super::select_catalog_entry(&entries, &row.id, &row.version, &row.platform)
                    .unwrap();
            assert_eq!(row, &resolved);
        }
    }

    #[test]
    fn short_catalog_preserves_published_entries_and_original_digest() {
        let data = catalog();
        let raw = serde_json::to_vec_pretty(&data).unwrap();
        let parsed =
            verify_and_parse_manifest(&raw, PUBLIC_CATALOG, None, &CatalogTrustPolicy::default())
                .unwrap();
        let rows = catalog_window(&parsed);
        assert_eq!(rows.len(), data.apps.len());
        for entry in &data.apps {
            assert!(rows.contains(&entry));
        }
        assert_eq!(parsed.manifest_sha256, tx_engine::sha256_hex(&raw));
    }

    #[test]
    fn all_desktops_use_the_same_five_version_window() {
        let mut data = catalog();
        let originals = data.apps.clone();
        for original in &originals {
            for minor in 5..10 {
                data.apps.push(CatalogAppEntry {
                    version: format!("2.{minor}.0"),
                    sha256: minor.to_string().repeat(64),
                    ..original.clone()
                });
            }
        }
        let raw = serde_json::to_vec(&data).unwrap();
        let parsed =
            verify_and_parse_manifest(&raw, PUBLIC_CATALOG, None, &CatalogTrustPolicy::default())
                .unwrap();
        let rows = catalog_window(&parsed);
        for original in &originals {
            let versions: Vec<_> = rows
                .iter()
                .filter(|row| row.id == original.id)
                .map(|row| row.version.as_str())
                .collect();
            assert_eq!(versions, ["2.10.0", "2.9.0", "2.8.0", "2.7.0", "2.6.0"]);
        }
    }

    #[tokio::test]
    #[ignore = "explicit read-only check of the public catalog, no installer downloads"]
    async fn public_catalog_windows_versions() {
        use crate::operation_guard::{OperationPhase, OperationStateTracker};
        use installer::{fetch_bounded_bytes_with_policy, AddressPolicy};
        let tracker = OperationStateTracker::new();
        let guard = tracker.enter("catalog-fetch", "", OperationPhase::Downloading);
        let (bytes, _) = fetch_bounded_bytes_with_policy(
            PUBLIC_CATALOG,
            crate::download::MAX_CATALOG_MANIFEST_BYTES,
            20,
            AddressPolicy::PublicHttps,
            guard.token(),
        )
        .await
        .unwrap();
        let parsed =
            verify_and_parse_manifest(&bytes, PUBLIC_CATALOG, None, &CatalogTrustPolicy::default())
                .unwrap();
        let rows = catalog_window(&parsed);
        for client in ["codex-desktop", "claude-desktop", "antigravity-desktop"] {
            let versions: Vec<_> = rows
                .iter()
                .filter(|e| e.id == client && e.platform == "windows-x64")
                .map(|e| e.version.as_str())
                .collect();
            println!("{client}: {versions:?}");
            assert_eq!(versions.len(), HISTORY_LIMIT);
        }
    }
}
