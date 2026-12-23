// Copyright (C) 2026 AnalyseDeCircuit
// SPDX-License-Identifier: GPL-3.0-only

//! Local cache layout for on-demand font files.
//!
//! Cached fonts live next to the settings file so portable installs and custom
//! data directories keep their assets with the rest of the user data.

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};
use sha2::{Digest as _, Sha256};

use crate::manifest::{FontAsset, MANIFEST_TAG};

/// Directory holding every cached font of the immutable manifest revision.
pub fn cache_directory(settings_path: &Path) -> PathBuf {
    let data_dir = settings_path.parent().unwrap_or_else(|| Path::new("."));
    data_dir.join("assets").join("fonts").join(MANIFEST_TAG)
}

/// Path of the cached decoded font file for `asset`.
pub fn cached_path(settings_path: &Path, asset: &FontAsset) -> PathBuf {
    cache_directory(settings_path).join(asset.file_name)
}

/// Reads a cached font and verifies it against the manifest digest.
///
/// A file whose contents do not match is removed so the next acquisition can
/// replace it instead of failing verification on every attempt.
pub fn read_cached(settings_path: &Path, asset: &FontAsset) -> Result<Option<Vec<u8>>> {
    let path = cached_path(settings_path, asset);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(error)
                .with_context(|| format!("failed to read cached font {}", path.display()));
        }
    };
    if bytes.len() as u64 != asset.font_bytes || !digest_matches(&bytes, asset.font_sha256) {
        tracing::debug!(
            font = asset.file_name,
            "discarding cached terminal font that no longer matches the manifest"
        );
        let _ = oxideterm_atomic_file::durable_remove(&path);
        return Ok(None);
    }
    Ok(Some(bytes))
}

pub(crate) fn digest_matches(bytes: &[u8], expected_hex: &str) -> bool {
    sha256_hex(bytes) == expected_hex
}

/// Lowercase SHA-256 hex digest used by the manifest and the publishing checks.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;

    const FONT_BYTES: &[u8] = b"verified sfnt payload";

    fn test_asset() -> FontAsset {
        FontAsset {
            family: "TestFamily",
            file_name: "TestFamily-Regular.ttf",
            // Leaked so the test keeps the manifest's `'static` shape.
            font_sha256: Box::leak(sha256_hex(FONT_BYTES).into_boxed_str()),
            font_bytes: FONT_BYTES.len() as u64,
        }
    }

    fn settings_path(dir: &tempfile::TempDir) -> PathBuf {
        dir.path().join("settings.json")
    }

    #[test]
    fn cached_font_is_reused_when_it_matches_the_manifest() {
        let dir = tempfile::tempdir().unwrap();
        let asset = test_asset();
        let path = cached_path(&settings_path(&dir), &asset);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, FONT_BYTES).unwrap();

        let cached = read_cached(&settings_path(&dir), &asset).unwrap();

        assert_eq!(cached.as_deref(), Some(FONT_BYTES));
    }

    #[test]
    fn corrupt_cached_font_is_discarded_so_it_can_be_fetched_again() {
        let dir = tempfile::tempdir().unwrap();
        let asset = test_asset();
        let path = cached_path(&settings_path(&dir), &asset);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut file = std::fs::File::create(&path).unwrap();
        // Same length as the manifest pins, so only the digest can reject it.
        file.write_all(&vec![0u8; FONT_BYTES.len()]).unwrap();
        drop(file);

        let cached = read_cached(&settings_path(&dir), &asset).unwrap();

        assert!(
            cached.is_none(),
            "a corrupt cache entry must not be returned"
        );
        assert!(
            !path.exists(),
            "a corrupt cache entry must be removed so the next acquisition can replace it"
        );
    }

    #[test]
    fn cache_directory_follows_the_settings_directory() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            cache_directory(&settings_path(&dir)),
            dir.path().join("assets/fonts").join(MANIFEST_TAG)
        );
    }
}
