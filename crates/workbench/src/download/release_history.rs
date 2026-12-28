//! Older deployments of the public mirror publish only the latest record per platform.
//! Enrich those catalogs using uploaded, digest-bearing assets on the same route.

use super::{OperationPhaseGuard, WorkbenchError, MAX_CATALOG_MANIFEST_BYTES};
use installer::{
    compare_dotted_versions, fetch_bounded_bytes_with_policy, AddressPolicy, CatalogAppEntry,
    CatalogAppKind, CatalogManifest, CatalogSource,
};
use serde::Deserialize;
use std::cmp::Ordering;
use tx_engine::is_sha256_hex;

pub(super) const PUBLIC_CATALOG: &str =
    "https://raw.githubusercontent.com/zanescope/cca-app-mirror/main/catalog/catalog.json";
const RELEASES: &str = "https://api.github.com/repos/zanescope/cca-app-mirror/releases?per_page=30";
const ASSET_BASE: &str = "https://github.com/zanescope/cca-app-mirror/releases/download/";
const HISTORY_LIMIT: usize = 5;

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    state: String,
    size: u64,
    digest: Option<String>,
    browser_download_url: String,
}

pub(super) fn is_public(url: &str) -> bool {
    url == PUBLIC_CATALOG
        || url
            .strip_prefix(PUBLIC_CATALOG)
            .and_then(|s| s.strip_prefix("?refresh="))
            .is_some_and(|nonce| !nonce.is_empty() && nonce.bytes().all(|b| b.is_ascii_digit()))
}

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
    let mut projected = Vec::new();
    let mut by_track = std::collections::BTreeMap::<_, Vec<&CatalogAppEntry>>::new();
    for entry in entries {
        if !desktop(entry) {
            projected.push(entry);
        } else if installer::is_stable_version(&entry.version) {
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

fn singleton(catalog: &CatalogManifest, entry: &CatalogAppEntry) -> bool {
    desktop(entry)
        && catalog
            .apps
            .iter()
            .filter(|e| e.id == entry.id && e.platform == entry.platform)
            .take(2)
            .count()
            == 1
}

// A release cannot inject a different host, architecture, file type or product.
// Recreate its expected URL from the mirror's existing per-platform filename.
fn archived(entry: &CatalogAppEntry, release: &Release) -> Option<CatalogAppEntry> {
    if release.draft || release.prerelease {
        return None;
    }
    let version = release.tag_name.strip_prefix(&format!("{}-", entry.id))?;
    if version.len() > 64
        || !version.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        || compare_dotted_versions(version, &entry.version) != Some(Ordering::Less)
    {
        return None;
    }
    let prefix = format!("{ASSET_BASE}{}-{}/", entry.id, entry.version);
    let file = entry
        .sources
        .iter()
        .find_map(|s| s.url.strip_prefix(&prefix))?;
    if !file.contains(&entry.version) || file.contains(['/', '?', '#']) {
        return None;
    }
    let file = file.replacen(&entry.version, version, 1);
    let url = format!("{ASSET_BASE}{}/{file}", release.tag_name);
    let asset = release
        .assets
        .iter()
        .find(|a| a.browser_download_url == url)?;
    let digest = asset.digest.as_deref()?.strip_prefix("sha256:")?;
    if asset.state != "uploaded" || asset.size == 0 || !is_sha256_hex(digest) {
        return None;
    }
    Some(CatalogAppEntry {
        version: version.to_owned(),
        size_bytes: asset.size,
        sha256: digest.to_ascii_lowercase(),
        release_notes_url: None,
        sources: vec![CatalogSource {
            kind: "mirror".into(),
            region_hint: None,
            priority: 1,
            url,
        }],
        ..entry.clone()
    })
}

fn with_history(original: &CatalogManifest, releases: &[Release]) -> CatalogManifest {
    with_bound_history(original, releases, &[])
}

fn with_bound_history(
    original: &CatalogManifest,
    releases: &[Release],
    declared: &[bool],
) -> CatalogManifest {
    let mut expanded = original.clone();
    let mut history = Vec::new();
    for (index, entry) in expanded.apps.iter_mut().enumerate() {
        if !singleton(original, entry) {
            continue;
        }
        let mut candidates: Vec<_> = releases.iter().filter_map(|r| archived(entry, r)).collect();
        candidates.sort_by(|a, b| {
            compare_dotted_versions(&a.version, &b.version).unwrap_or(Ordering::Equal)
        });
        // Multiple Codex feeds have advertised newer labels while still serving
        // identical MSIX bytes. Keep the earliest label as a candidate only.
        // The installer independently checks the actual signed archive version.
        let mut unique: Vec<CatalogAppEntry> = Vec::new();
        for older in candidates {
            if older.sha256.eq_ignore_ascii_case(&entry.sha256) {
                if !declared.get(index).copied().unwrap_or(false)
                    && older.size_bytes == entry.size_bytes
                    && entry.id == "codex-desktop"
                    && entry.platform.starts_with("windows-")
                    && entry.version.matches('.').count() == 2
                    && compare_dotted_versions(&older.version, &entry.version)
                        == Some(Ordering::Less)
                {
                    *entry = older;
                }
                continue;
            }
            if !unique.iter().any(|e| {
                compare_dotted_versions(&e.version, &older.version) == Some(Ordering::Equal)
                    || e.sha256.eq_ignore_ascii_case(&older.sha256)
            }) {
                unique.push(older);
            }
        }
        // The moving OpenAI URL is a source for the current package only. The
        // downloader still requires the catalog's exact size and SHA-256.
        let arch = match entry.platform.as_str() {
            "windows-x64" => Some("x64"),
            "windows-arm64" => Some("arm64"),
            _ => None,
        };
        if let Some(cpu) = arch.filter(|_| {
            entry.id == "codex-desktop" && entry.sources.iter().any(|s| s.url.ends_with(".msix"))
        }) {
            let url = format!("https://persistent.oaistatic.com/codex-app-prod/ChatGPT-{cpu}.msix");
            if !entry.sources.iter().any(|s| s.url == url) {
                entry.sources.push(CatalogSource {
                    kind: "official".into(),
                    region_hint: None,
                    priority: 0,
                    url,
                });
            }
        }
        unique.retain(|e| {
            compare_dotted_versions(&e.version, &entry.version) == Some(Ordering::Less)
        });
        // Append below after iterating the original records.
        let remaining = HISTORY_LIMIT - usize::from(installer::is_stable_version(&entry.version));
        history.extend(unique.into_iter().rev().take(remaining));
    }
    expanded.apps.extend(history);
    expanded
}

// Preserve signed runtime sidecars and other extensions that the desktop
// version picker does not consume. Only replace desktop rows it changed.
// with_history appends older rows after the originals, in their original order.
fn encode_expanded(
    raw: &str,
    original: &CatalogManifest,
    expanded: &CatalogManifest,
) -> Option<String> {
    let mut envelope: serde_json::Value = serde_json::from_str(raw).ok()?;
    let rows = envelope.get_mut("apps")?.as_array_mut()?;
    if rows.len() != original.apps.len() || expanded.apps.len() < rows.len() {
        return None;
    }
    for (index, row) in rows.iter_mut().enumerate() {
        let prior = &original.apps[index];
        let next = &expanded.apps[index];
        if prior != next {
            if !desktop(prior) || prior.id != next.id || prior.platform != next.platform {
                return None;
            }
            if !prior.sha256.eq_ignore_ascii_case(&next.sha256)
                || prior.size_bytes != next.size_bytes
            {
                return None;
            }
            if prior.version == next.version {
                row["sources"] = serde_json::to_value(&next.sources).ok()?;
            } else if row.get("appVersion").is_some() || row.get("packageVersion").is_some() {
                // A historical same-digest alias cannot rename a package
                // whose original release evidence is already explicit.
                let mut sources = prior.sources.clone();
                for source in next.sources.iter().filter(|s| s.kind == "official") {
                    if !sources.contains(source) {
                        sources.push(source.clone());
                    }
                }
                row["sources"] = serde_json::to_value(sources).ok()?;
            } else {
                // Keep optional format and extension fields of the same
                // artifact when only its legacy label was corrected.
                row["version"] = serde_json::to_value(&next.version).ok()?;
                row["sources"] = serde_json::to_value(&next.sources).ok()?;
                row.as_object_mut()?.remove("releaseNotesUrl");
            }
        }
    }
    for added in &expanded.apps[original.apps.len()..] {
        rows.push(serde_json::to_value(added).ok()?);
    }
    serde_json::to_string(&envelope)
        .ok()
        .filter(|s| s.len() <= MAX_CATALOG_MANIFEST_BYTES)
}

pub(super) async fn expand(
    catalog: &CatalogManifest,
    raw: &str,
    _mirror_prefix: Option<&str>,
    guard: &OperationPhaseGuard<'_>,
) -> Result<Option<String>, WorkbenchError> {
    if !catalog.apps.iter().any(|e| singleton(catalog, e)) {
        return Ok(None);
    }
    let url = RELEASES;
    // History is optional. Never retry via another route on error or silently
    // continue an installation after the user cancels this request.
    let response = fetch_bounded_bytes_with_policy(
        url,
        MAX_CATALOG_MANIFEST_BYTES,
        8,
        AddressPolicy::PublicHttps,
        guard.token(),
    )
    .await;
    guard.checkpoint()?;
    let releases = response
        .ok()
        .and_then(|(bytes, _)| serde_json::from_slice::<Vec<Release>>(&bytes).ok())
        .unwrap_or_default();
    Ok(expanded_source(raw, catalog, &releases))
}

fn expanded_source(raw: &str, catalog: &CatalogManifest, releases: &[Release]) -> Option<String> {
    // Protect the original label before calculating which releases are
    // older. Restoring it only during encoding would have already lost
    // every intermediate release above a historical same-digest alias.
    let data: serde_json::Value = serde_json::from_str(raw).ok()?;
    let declared: Vec<_> = data
        .get("apps")?
        .as_array()?
        .iter()
        .map(|entry| entry.get("appVersion").is_some() || entry.get("packageVersion").is_some())
        .collect();
    let expanded = if declared.contains(&true) {
        with_bound_history(catalog, releases, &declared)
    } else {
        with_history(catalog, releases)
    };
    if expanded == *catalog {
        return None;
    }
    encode_expanded(raw, catalog, &expanded)
}

#[cfg(test)]
mod tests {
    use super::*;
    use installer::{verify_and_parse_manifest, CatalogTrustPolicy, InstallerKind};

    #[test]
    fn refresh_does_not_change_public_identity_or_api_routing() {
        assert!(is_public(&format!("{PUBLIC_CATALOG}?refresh=17399")));
        for suffix in [
            "?owner=other",
            "?refresh=1&source=x",
            "#x",
            "?refresh=1&refresh=2",
            "/x",
        ] {
            assert!(!is_public(&format!("{PUBLIC_CATALOG}{suffix}")));
        }
        assert_eq!(
            super::super::resolve_with_mirror_prefix(RELEASES, Some("https://mirror.example/"))
                .unwrap(),
            RELEASES
        );
    }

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
    fn an_old_digest_alias_cannot_hide_intermediate_releases_after_dual_version_publication() {
        let catalog = catalog();
        let mut raw = serde_json::to_value(&catalog).unwrap();
        raw["apps"][0]["appVersion"] = "2.10.0".into();
        raw["apps"][0]["packageVersion"] = "2.10.5100.0".into();
        raw["apps"][0]["packageFormat"] = "msix".into();
        let releases = [
            ("2.5.0", "a"),
            ("2.6.0", "b"),
            ("2.7.0", "c"),
            ("2.8.0", "d"),
            ("2.9.0", "e"),
        ]
        .map(|(v, hash)| release("codex", v, hash));
        let result = expanded_source(&raw.to_string(), &catalog, &releases).unwrap();
        let parsed = verify_and_parse_manifest(
            result.as_bytes(),
            PUBLIC_CATALOG,
            None,
            &CatalogTrustPolicy::default(),
        )
        .unwrap();
        let versions = catalog_window(&parsed)
            .into_iter()
            .filter(|e| e.id == "codex-desktop")
            .map(|e| e.version.as_str())
            .collect::<Vec<_>>();
        assert_eq!(versions, ["2.10.0", "2.9.0", "2.8.0", "2.7.0", "2.6.0"]);
        assert_eq!(
            parsed
                .package_metadata(&parsed.manifest.apps[0])
                .unwrap()
                .package_version
                .as_deref(),
            Some("2.10.5100.0")
        );
    }

    #[test]
    fn history_projection_preserves_package_metadata_only_for_the_original_bytes() {
        let original = catalog();
        let mut raw = serde_json::to_value(&original).unwrap();
        raw["apps"][0]["appVersion"] = "2.10.0".into();
        raw["apps"][0]["packageVersion"] = "2.10.5100.0".into();
        raw["apps"][0]["packageFormat"] = "msix".into();
        let expanded = with_history(&original, &[release("codex", "2.9.0", "d")]);
        let encoded = encode_expanded(&raw.to_string(), &original, &expanded).unwrap();
        let parsed = verify_and_parse_manifest(
            encoded.as_bytes(),
            PUBLIC_CATALOG,
            None,
            &CatalogTrustPolicy::default(),
        )
        .unwrap();
        let metadata = parsed.package_metadata(&parsed.manifest.apps[0]).unwrap();
        assert_eq!(metadata.package_version.as_deref(), Some("2.10.5100.0"));
        let older = parsed.manifest.apps.last().unwrap();
        assert!(parsed
            .package_metadata(older)
            .is_none_or(|m| m.package_version.is_none() && m.app_version.is_none()));
        assert_eq!(older.version, "2.9.0");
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

    #[test]
    fn legacy_history_fills_the_window_before_version_aliases_or_prereleases_can_consume_slots() {
        let mut current = catalog();
        let releases = [
            ("2.9.0", "b"),
            ("2.9", "c"),
            ("2.8", "d"),
            ("2.7", "e"),
            ("2.6", "f"),
            ("2.5", "1"),
        ]
        .map(|(v, d)| release("claude", v, d));
        for version in ["2.10.0", "2.10.0-rc.1"] {
            current.apps[1].version = version.into();
            current.apps[1].sources[0].url = release("claude", version, "a").assets[0]
                .browser_download_url
                .clone();
            let expanded = with_history(&current, &releases);
            let versions = window(&expanded.apps)
                .into_iter()
                .filter(|r| r.id == "claude-desktop")
                .map(|r| r.version.as_str())
                .collect::<Vec<_>>();
            assert_eq!(versions.len(), 5, "{version}: {versions:?}");
            assert_eq!(
                versions.last().copied(),
                Some(if version.contains('-') { "2.5" } else { "2.6" })
            );
        }
    }

    #[test]
    fn history_augmentation_preserves_the_exact_runtime_release() {
        let mut original = catalog();
        let mut runtime = original.apps[0].clone();
        runtime.id = "claude-code-runtime".into();
        runtime.kind = CatalogAppKind::Cli;
        original.apps.push(runtime);
        let mut raw = serde_json::to_value(&original).unwrap();
        let i = original.apps.len() - 1;
        let release = serde_json::json!({"manifest": "exact bytes\n  ", "signature": "detached"});
        raw["apps"][i]["claudeCodeRelease"] = release.clone();
        let expanded = with_history(&original, &[self::release("claude", "2.9.0", "d")]);
        assert!(expanded.apps.len() > original.apps.len());
        let encoded = encode_expanded(&raw.to_string(), &original, &expanded).unwrap();
        let result: serde_json::Value = serde_json::from_str(&encoded).unwrap();
        assert_eq!(result["apps"][i]["claudeCodeRelease"], release);
        assert_eq!(
            serde_json::from_str::<CatalogManifest>(&encoded).unwrap(),
            expanded
        );
    }

    fn release(app: &str, version: &str, hash: &str) -> Release {
        let tag_name = format!("{app}-desktop-{version}");
        let extension = if app == "codex" { "msix" } else { "exe" };
        let url = format!("{ASSET_BASE}{tag_name}/{app}-{version}-windows-x64.{extension}");
        Release {
            tag_name,
            draft: false,
            prerelease: false,
            assets: vec![Asset {
                state: "uploaded".into(),
                size: 50,
                digest: Some(format!("sha256:{}", hash.repeat(64))),
                browser_download_url: url,
            }],
        }
    }

    fn catalog() -> CatalogManifest {
        let apps = ["codex", "claude", "antigravity"].map(|app| {
            let current = release(app, "2.10.0", "a");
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
                    url: current.assets[0].browser_download_url.clone(),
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
    fn old_singleton_catalog_gets_distinct_version_bound_binaries_for_all_three_clients() {
        let mut releases = vec![release("codex", "2.9.0", "a")];
        for app in ["codex", "claude", "antigravity"] {
            releases.push(release(app, "2.7.0", "c"));
            releases.push(release(app, "2.8.0", "b"));
            releases.push(release(app, "2.7.1", "c"));
        }
        let result = with_history(&catalog(), &releases);
        assert_eq!(result.apps[0].version, "2.9.0");
        assert_eq!(result.apps[0].sources.len(), 2);
        assert_eq!(result.apps.len(), 9);
        for app in &result.apps[3..] {
            assert_eq!(app.sources.len(), 1);
            assert!(app.sources[0]
                .url
                .contains(&format!("-{}-windows-x64.", app.version)));
            assert!(app.version == "2.7.0" || app.version == "2.8.0");
        }
        assert_eq!(with_history(&result, &releases), result);
        let verified = verify_and_parse_manifest(
            &serde_json::to_vec(&result).unwrap(),
            PUBLIC_CATALOG,
            None,
            &CatalogTrustPolicy::default(),
        )
        .unwrap();
        assert!(matches!(
            verified.provenance,
            installer::ManifestProvenance::UnverifiedRemote { .. }
        ));
    }

    #[tokio::test]
    #[ignore = "explicit read-only check of public release metadata, no installer downloads"]
    async fn public_catalog_windows_versions() {
        use crate::operation_guard::{OperationPhase, OperationStateTracker};
        let tracker = OperationStateTracker::new();
        let guard = tracker.enter("catalog-fetch", "", OperationPhase::Downloading);
        let (bytes, _) = fetch_bounded_bytes_with_policy(
            PUBLIC_CATALOG,
            MAX_CATALOG_MANIFEST_BYTES,
            20,
            AddressPolicy::PublicHttps,
            guard.token(),
        )
        .await
        .unwrap();
        let policy = CatalogTrustPolicy::default();
        let parsed = verify_and_parse_manifest(&bytes, PUBLIC_CATALOG, None, &policy).unwrap();
        let raw = expand(
            &parsed.manifest,
            std::str::from_utf8(&bytes).unwrap(),
            None,
            &guard,
        )
        .await
        .unwrap();
        let catalog = match raw {
            Some(raw) => {
                verify_and_parse_manifest(raw.as_bytes(), PUBLIC_CATALOG, None, &policy).unwrap()
            }
            None => parsed,
        };
        for client in ["codex-desktop", "claude-desktop", "antigravity-desktop"] {
            let versions: Vec<_> = catalog
                .manifest
                .apps
                .iter()
                .filter(|a| a.id == client && a.platform == "windows-x64")
                .map(|a| a.version.as_str())
                .collect();
            println!("{client}: {versions:?}");
            assert!(versions.len() >= 2);
        }
    }

    #[test]
    fn ignores_missing_digests_wrong_assets_and_newer_tags() {
        let entry = &catalog().apps[0];
        let mut wrong = release("codex", "2.8.0", "b");
        wrong.assets[0].browser_download_url = "https://example.org/x.msix".into();
        assert!(archived(entry, &wrong).is_none());
        let mut wrong = release("codex", "2.8.0", "b");
        wrong.assets[0].digest = None;
        assert!(archived(entry, &wrong).is_none());
        assert!(archived(entry, &release("codex", "2.11.0", "b")).is_none());
        assert!(archived(entry, &release("claude", "2.7.0", "b")).is_none());
        assert!(archived(entry, &release("codex", "2../", "b")).is_none());
    }
}
