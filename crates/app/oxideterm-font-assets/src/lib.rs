// Copyright (C) 2026 AnalyseDeCircuit
// SPDX-License-Identifier: GPL-3.0-only

//! On-demand terminal font assets: immutable manifest, verified local cache, and
//! resumable downloads from the release asset channels.
//!
//! Only font data lives here. Registering faces with a text system and any user
//! interface stay in the GPUI application crate.

mod cache;
mod download;
mod manifest;

pub use cache::{cache_directory, cached_path, read_cached, sha256_hex};
pub use download::{
    AcquiredFont, AcquiredFontSource, FontAssetError, FontAssetStore, MAX_FONT_ASSET_BYTES,
};
pub use manifest::{FontAsset, MANIFEST_TAG, asset_for_file_name, on_demand_assets};
