//! Reusable front-end state, independent of editor documents and publication policy.
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use camino::{Utf8Path, Utf8PathBuf};

use super::{Compilation, RecoveryCompilation, pipeline, profile};
use crate::error::FosterError;
use crate::package::{ModuleCache, Package, watch_path};
use crate::typecheck::incremental::SharedBodyCache;

/// Thread-local source, library-read, and interactive body caches.
/// Checked results are returned independently; clients own snapshot retention.
/// Strict checks stay fresh and never reuse recovered bodies.
#[derive(Default)]
pub struct CompilerSession {
    sources: ModuleCache,
    bodies: HashMap<Utf8PathBuf, SharedBodyCache>,
}

#[cfg(test)]
mod tests;

impl CompilerSession {
    pub fn new() -> Self {
        Self::default()
    }

    /// Cached parsing and package loading use the existing ModuleCache API.
    pub fn sources(&self) -> &ModuleCache {
        &self.sources
    }

    pub fn sources_mut(&mut self) -> &mut ModuleCache {
        &mut self.sources
    }

    pub fn check(&mut self, package: Package) -> Result<Compilation, FosterError> {
        let diagnostic_package = package.clone();
        profile::compilation("frontend", || {
            pipeline::check(package)
                .map_err(|error| diagnostic_package.locate_compiler_error(FosterError::from(error)))
        })
    }

    pub fn check_recovering(
        &mut self,
        package: Package,
    ) -> Result<RecoveryCompilation, FosterError> {
        // Body guards depend on source text. AST-only clients still get a fresh,
        // checked recovery result instead of reusing results for an unknown body.
        let has_sources = package.modules.values().all(|module| {
            module.origin != crate::package::ModuleOrigin::Input
                || module.program.is_none()
                || module.source.is_some()
        });
        let cache = if has_sources {
            self.bodies.entry(package.root.clone()).or_default().clone()
        } else {
            SharedBodyCache::default()
        };
        super::check_recovering_cached(package, cache)
    }

    /// Includes dependency directories so newly created modules invalidate a package.
    pub fn package_affected(&self, root: &Utf8Path, paths: &[PathBuf]) -> bool {
        paths.iter().any(|path| {
            let path = watch_path(path);
            let overlaps = |input: &Path| {
                let input = watch_path(input);
                path.starts_with(&input) || input.starts_with(&path)
            };
            overlaps(root.as_std_path())
                || self
                    .sources
                    .package_inputs
                    .get(root)
                    .is_some_and(|inputs| inputs.iter().any(|input| overlaps(input)))
        })
    }

    /// Evict changed inputs and any additional packages invalidated by client snapshots.
    pub fn invalidate_paths(&mut self, paths: &[PathBuf], packages: &HashSet<Utf8PathBuf>) {
        let affected = self
            .bodies
            .keys()
            .filter(|root| packages.contains(*root) || self.package_affected(root, paths))
            .cloned()
            .collect::<HashSet<_>>();
        self.bodies.retain(|root, _| !affected.contains(root));
        self.sources.invalidate_paths(paths);
    }

    /// Clients select the working set; the session releases the associated compiler state.
    pub fn retain(&mut self, packages: &HashSet<Utf8PathBuf>, sources: &HashSet<Utf8PathBuf>) {
        self.bodies.retain(|root, _| packages.contains(root));
        self.sources
            .package_inputs
            .retain(|root, _| packages.contains(root));
        self.sources.retain_sources(sources);
    }
}
