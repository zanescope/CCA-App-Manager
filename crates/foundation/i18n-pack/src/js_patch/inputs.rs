//! Common JS archive input policy. Adapters keep ownership of archive reads,
//! origins and patch outputs, including the dual-ASAR Claude layout.
use super::{
    prioritize_nm_candidates, scan_over_budget_readonly_imports, ArchiveAnalysisLimits,
    ModuleLoaderHints, OverBudgetReadonlyScan,
};
use crate::js_module_resolver::{
    extract_imports_bare_packages, is_readonly_basename, node_modules_pkg_of_archive_path,
    node_modules_suffix, ArchiveModuleIndex,
};
use std::collections::{BTreeMap, HashMap, HashSet};

const MAX_READONLY_FILE_BYTES: usize = 2 * 1024 * 1024;
const MAX_OVER_BUDGET_SCAN_BYTES: usize = 32 * 1024 * 1024;
pub const FULL_LOAD_NM_THRESHOLD: usize = 64;
const MAX_DEMAND_NM_FILES: usize = 256;

#[derive(Debug, PartialEq, Eq)]
pub enum ArchiveSource {
    PackageJson(String),
    Dependency,
    Script { read_only: bool },
    // Retain metadata in case a script explicitly requires this asset.
    Other,
    Omitted,
}

impl ArchiveModuleIndex {
    /// Index scripts and explicitly loadable assets. The asset map is consumed
    /// on lookup, so no second set of loaded paths is needed.
    pub fn for_explicit_imports<T>(
        modules: &[super::ArchiveJsModule],
        assets: &mut HashMap<String, T>,
        package_jsons: &BTreeMap<String, String>,
    ) -> Self {
        let mut index = Self::new(false);
        for module in modules {
            index.add_file(&module.relative_path);
        }
        assets.retain(|path, _| !index.files.contains(path));
        for path in assets.keys() {
            index.add_file(path);
        }
        for (path, raw) in package_jsons {
            index.add_package_json(path, raw);
        }
        index
    }
}

impl ArchiveAnalysisLimits {
    pub fn classify_source(
        &mut self,
        path: &str,
        size: usize,
        unpacked: bool,
        symlink: bool,
        read: impl FnOnce() -> Option<String>,
    ) -> ArchiveSource {
        let name = path
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        let manifest = name == "package.json";
        let script = name.ends_with(".js") || name.ends_with(".mjs") || name.ends_with(".cjs");
        if !manifest && !script && !is_readonly_basename(&name) {
            return ArchiveSource::Other;
        }
        if unpacked || symlink {
            self.omit_unavailable(
                path,
                manifest,
                if unpacked { "unpacked" } else { "symlink" },
            );
            return ArchiveSource::Omitted;
        }
        if manifest {
            if let Some(raw) = read() {
                return ArchiveSource::PackageJson(raw);
            }
            self.omit_unavailable(path, true, "unreadable");
            return ArchiveSource::Omitted;
        }
        let dependency = node_modules_suffix(path).is_some();
        if (dependency || !script) && size > MAX_READONLY_FILE_BYTES {
            self.omit_oversized(path, size, read);
            ArchiveSource::Omitted
        } else if dependency {
            ArchiveSource::Dependency
        } else {
            ArchiveSource::Script { read_only: !script }
        }
    }

    /// Override the usual asset filter only for an explicit import or require.
    pub fn read_explicit_source(
        &mut self,
        path: &str,
        size: usize,
        unpacked: bool,
        symlink: bool,
        read: impl FnOnce() -> Option<String>,
    ) -> Option<String> {
        if unpacked || symlink {
            self.omit_unavailable(path, false, if unpacked { "unpacked" } else { "symlink" });
        } else if size > MAX_READONLY_FILE_BYTES {
            self.omit_oversized(path, size, read);
        } else if let Some(source) = read() {
            return Some(source);
        } else {
            self.omit_unreadable_source(path);
        }
        None
    }

    pub fn omit_unreadable_source(&mut self, path: &str) {
        self.omit_unavailable(path, false, "unreadable");
    }

    fn omit_unavailable(&mut self, path: &str, manifest: bool, reason: &str) {
        if let Some(pkg) = node_modules_pkg_of_archive_path(path) {
            self.omitted_readonly_pkgs.insert(pkg);
        }
        if manifest {
            self.omitted_package_jsons.insert(path.to_owned());
            self.degraded_reasons
                .push(format!("{path}:{reason}_package_json"));
        } else {
            self.omitted_readonly_paths.insert(path.to_owned());
            self.degraded_reasons.push(format!("{path}:{reason}"));
        }
    }

    fn omit_oversized(&mut self, path: &str, size: usize, read: impl FnOnce() -> Option<String>) {
        if let Some(raw) = (size <= MAX_OVER_BUDGET_SCAN_BYTES).then(read).flatten() {
            if let OverBudgetReadonlyScan::BoundedStaticImports(specs) =
                scan_over_budget_readonly_imports(&raw)
            {
                self.omitted_readonly_paths.insert(path.to_owned());
                self.bounded_omitted_imports.insert(path.to_owned(), specs);
                self.degraded_reasons
                    .push(format!("{path}:size_budget_bounded_imports"));
                return;
            }
        }
        self.omit_unavailable(path, false, "size_budget_exceeded");
    }

    /// Load one generation at a time, preserving entrypoint priority across
    /// packages. Unreadable files and truncated packages remain visible to
    /// the conservative cross-file analysis.
    pub fn load_dependencies(
        &mut self,
        candidates: &mut [(String, usize)],
        package_jsons: &BTreeMap<String, String>,
        mut wanted: HashSet<String>,
        mut dynamic: bool,
        mut load: impl FnMut(&str) -> Option<ModuleLoaderHints>,
    ) {
        prioritize_nm_candidates(candidates, package_jsons);
        wanted.extend(extract_imports_bare_packages(package_jsons));
        let mut pending: Vec<_> = candidates
            .iter()
            .map(|(path, _)| (path, node_modules_pkg_of_archive_path(path)))
            .collect();
        let mut loaded = 0;
        while loaded < MAX_DEMAND_NM_FILES {
            let mut next = HashSet::new();
            pending.retain(|(path, pkg)| {
                if loaded == MAX_DEMAND_NM_FILES
                    || !pkg.as_ref().is_some_and(|p| wanted.contains(p))
                {
                    return true;
                }
                if let Some(hints) = load(path) {
                    loaded += 1;
                    dynamic |= hints.has_dynamic_loader;
                    next.extend(hints.packages.into_iter().filter(|p| !wanted.contains(p)));
                } else {
                    self.omit_unreadable_source(path);
                }
                false
            });
            if next.is_empty() {
                break;
            }
            wanted.extend(next);
        }
        if dynamic && (!pending.is_empty() || !self.omitted_readonly_pkgs.is_empty()) {
            self.has_unloaded_nm_for_dynamic = true;
        }
        for (path, pkg) in pending {
            if let Some(pkg) = pkg.filter(|p| wanted.contains(p)) {
                self.omitted_readonly_pkgs.insert(pkg);
                self.omitted_readonly_paths.insert(path.clone());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_kind_respects_directory_boundaries_and_defers_reads() {
        let mut limits = ArchiveAnalysisLimits::default();
        for (path, expected) in [
            (
                "ion-dist.asar/my_node_modules/a/FILE.CJS",
                ArchiveSource::Script { read_only: false },
            ),
            (
                r"app.asar\NODE_MODULES\@scope\lib\entry.js",
                ArchiveSource::Dependency,
            ),
            (
                "app.asar/view.TSX",
                ArchiveSource::Script { read_only: true },
            ),
            ("app.asar/helpers.d.mts", ArchiveSource::Other),
            ("app.asar/README", ArchiveSource::Other),
        ] {
            assert_eq!(
                limits.classify_source(path, 128, false, false, || panic!()),
                expected
            );
        }
        let path = "app.asar/node_modules/outer/NODE_MODULES/@group/inner/package.json";
        assert_eq!(
            limits.classify_source(path, 128, false, true, || panic!()),
            ArchiveSource::Omitted
        );
        assert!(limits.omitted_package_jsons.contains(path));
        assert!(limits.omitted_readonly_pkgs.contains("@group/inner"));
        assert_eq!(
            limits.degraded_reasons,
            [format!("{path}:symlink_package_json")]
        );
    }

    #[test]
    fn large_dependencies_and_explicit_assets_obey_the_same_scan_budget() {
        let mut limits = ArchiveAnalysisLimits::default();
        let dep = "node_modules/pkg/entry.js";
        let asset = "node_modules/pkg/custom.txt";
        let read = || Some("require('./index.js');".to_owned());
        assert_eq!(
            limits.classify_source(dep, MAX_READONLY_FILE_BYTES + 1, false, false, read),
            ArchiveSource::Omitted
        );
        assert!(limits
            .read_explicit_source(asset, MAX_OVER_BUDGET_SCAN_BYTES, false, false, read)
            .is_none());
        for path in [dep, asset] {
            assert_eq!(
                limits.bounded_omitted_imports[path],
                [("./index.js".to_owned(), false)]
            );
        }
        assert!(limits.omitted_readonly_pkgs.is_empty());
        let huge = "node_modules/pkg/huge.txt";
        assert!(limits
            .read_explicit_source(
                huge,
                MAX_OVER_BUDGET_SCAN_BYTES + 1,
                false,
                false,
                || panic!()
            )
            .is_none());
        assert!(limits.omitted_readonly_pkgs.contains("pkg"));
        assert!(limits.omitted_readonly_paths.contains(huge));
    }

    #[test]
    fn demand_loading_follows_transitive_packages_in_priority_order_once() {
        let mut limits = ArchiveAnalysisLimits::default();
        let mut candidates = [
            "a/index.js",
            "b/index.js",
            "b/a.js",
            "b/z.js",
            "unused/index.js",
        ]
        .map(|p| (format!("node_modules/{p}"), 1));
        let manifests = BTreeMap::from([(
            "node_modules/b/package.json".into(),
            r#"{"main":"z.js"}"#.into(),
        )]);
        let mut seen = Vec::new();
        limits.load_dependencies(
            &mut candidates,
            &manifests,
            HashSet::from(["b".to_owned()]),
            false,
            |path| {
                seen.push(path.to_owned());
                let pkg = if path.contains("/b/") { "a" } else { "b" };
                Some(ModuleLoaderHints {
                    packages: vec![pkg.to_owned()],
                    has_dynamic_loader: path.contains("/a/"),
                    ..Default::default()
                })
            },
        );
        assert_eq!(
            seen,
            [
                "node_modules/b/z.js",
                "node_modules/b/index.js",
                "node_modules/b/a.js",
                "node_modules/a/index.js"
            ]
        );
        assert!(limits.has_unloaded_nm_for_dynamic);
        assert!(limits.omitted_readonly_pkgs.is_empty());
    }
}
