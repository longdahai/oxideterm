// Copyright (C) 2026 AnalyseDeCircuit
// SPDX-License-Identifier: GPL-3.0-only

//! Compile-time manifest of font faces that are downloaded on demand.
//!
//! The manifest ships inside the application binary, so a build can only
//! install bytes that belong to that exact release. Entries pin the decoded
//! SFNT payload; the release pipeline compresses the same source file, so a
//! compressed artifact cannot drift from what the binary expects.

/// Release tag holding immutable font artifacts. Published files are never
/// replaced; a new font revision must ship under a new tag.
pub const MANIFEST_TAG: &str = "assets-v1";

/// One downloadable face with its pinned decoded size and digest.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FontAsset {
    /// Source directory below `resources/fonts`, also the family the face belongs to.
    pub family: &'static str,
    /// Repository font file name, reused as the cache file name.
    pub file_name: &'static str,
    /// SHA-256 of the decoded SFNT file installed into the cache.
    pub font_sha256: &'static str,
    /// Exact byte length of the decoded SFNT file.
    pub font_bytes: u64,
}

impl FontAsset {
    /// Name of the Zstd-compressed artifact on the release channel.
    pub fn remote_file_name(&self) -> String {
        format!("{}.zst", self.file_name)
    }
}

pub const MAPLE_BOLD: FontAsset = FontAsset {
    family: "MapleMono",
    file_name: "MapleMono-NF-CN-Subset-Bold.ttf",
    font_sha256: "e7a74072fe5ddefa299c3faa40c19261822bddb7b31ba3bf1b015c1bc4127292",
    font_bytes: 7_849_760,
};

pub const MAPLE_ITALIC: FontAsset = FontAsset {
    family: "MapleMono",
    file_name: "MapleMono-NF-CN-Subset-Italic.ttf",
    font_sha256: "dab20685cb604c8789c7e23fe115372a8e999c6fc33c3f025ad88b406392a92a",
    font_bytes: 8_110_760,
};

pub const MAPLE_BOLD_ITALIC: FontAsset = FontAsset {
    family: "MapleMono",
    file_name: "MapleMono-NF-CN-Subset-BoldItalic.ttf",
    font_sha256: "3d52776480e6622bbed2c4df48e6484a78ac8f331f93dd7e409f96f5f7b5d5f0",
    font_bytes: 8_098_336,
};

pub const MESLO_REGULAR: FontAsset = FontAsset {
    family: "Meslo",
    file_name: "MesloLGMNerdFontMono-Subset-Regular.ttf",
    font_sha256: "c84ba18967dc1026cbfbd2c211bbfaa7b99655c329e057f072e78a1514523dff",
    font_bytes: 882_108,
};

pub const MESLO_BOLD: FontAsset = FontAsset {
    family: "Meslo",
    file_name: "MesloLGMNerdFontMono-Subset-Bold.ttf",
    font_sha256: "cca6f159300d6bcce38cdffc93b0ff1be39ccb6f8df06d090e45ff0f0bf05f1a",
    font_bytes: 884_312,
};

pub const MESLO_ITALIC: FontAsset = FontAsset {
    family: "Meslo",
    file_name: "MesloLGMNerdFontMono-Subset-Italic.ttf",
    font_sha256: "344541e29d08f90772dce38913cc7fea4cb6010dccdac43b04cb19d2c49080d0",
    font_bytes: 858_420,
};

pub const MESLO_BOLD_ITALIC: FontAsset = FontAsset {
    family: "Meslo",
    file_name: "MesloLGMNerdFontMono-Subset-BoldItalic.ttf",
    font_sha256: "dd0a37b5d4010fd34eccbc6c54a71e0d22d00d2eff7c907f1eb95644e17d226a",
    font_bytes: 859_420,
};

const ON_DEMAND_ASSETS: &[FontAsset] = &[
    MAPLE_BOLD,
    MAPLE_ITALIC,
    MAPLE_BOLD_ITALIC,
    MESLO_REGULAR,
    MESLO_BOLD,
    MESLO_ITALIC,
    MESLO_BOLD_ITALIC,
];

/// Every face that is fetched at runtime rather than embedded in the binary.
pub fn on_demand_assets() -> &'static [FontAsset] {
    ON_DEMAND_ASSETS
}

/// Resolves a manifest entry from its repository font file name.
pub fn asset_for_file_name(file_name: &str) -> Option<&'static FontAsset> {
    ON_DEMAND_ASSETS
        .iter()
        .find(|asset| asset.file_name == file_name)
}
