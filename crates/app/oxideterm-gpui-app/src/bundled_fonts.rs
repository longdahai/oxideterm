// Copyright (C) 2026 AnalyseDeCircuit
// SPDX-License-Identifier: GPL-3.0-only

//! Bundled terminal font registration for the native GPUI app.
//!
//! Every window needs a monospace face before the first frame, so the JetBrains
//! family and the Maple CJK fallback are embedded. The remaining weights are
//! large and rarely used, so they are resolved as "cache, then download" by
//! [`oxideterm_font_assets`] and registered once verified bytes are available.
//! A face that is not ready yet simply falls back to the embedded family.

use std::{borrow::Cow, collections::HashSet, sync::Mutex};

use anyhow::{Context as _, Result};
use futures_util::future::join_all;
use gpui::{App, TextSystem};
use oxideterm_font_assets::{AcquiredFont, FontAsset, FontAssetStore};
use oxideterm_settings::{FontFamily, PersistedSettings, UpdateSource};

const JETBRAINS_REGULAR: &[u8] =
    include_bytes!("../resources/fonts/JetBrainsMono/JetBrainsMonoNerdFontMono-Subset-Regular.ttf");
const JETBRAINS_BOLD: &[u8] =
    include_bytes!("../resources/fonts/JetBrainsMono/JetBrainsMonoNerdFontMono-Subset-Bold.ttf");
const JETBRAINS_ITALIC: &[u8] =
    include_bytes!("../resources/fonts/JetBrainsMono/JetBrainsMonoNerdFontMono-Subset-Italic.ttf");
const JETBRAINS_BOLD_ITALIC: &[u8] = include_bytes!(
    "../resources/fonts/JetBrainsMono/JetBrainsMonoNerdFontMono-Subset-BoldItalic.ttf"
);
const MAPLE_REGULAR: &[u8] = include_bytes!(concat!(
    env!("OUT_DIR"),
    "/MapleMono-NF-CN-Subset-Regular.ttf.zst"
));

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum BundledTerminalFace {
    JetBrainsRegular,
    JetBrainsBold,
    JetBrainsItalic,
    JetBrainsBoldItalic,
    MesloRegular,
    MesloBold,
    MesloItalic,
    MesloBoldItalic,
    MapleRegular,
    MapleBold,
    MapleItalic,
    MapleBoldItalic,
}

impl BundledTerminalFace {
    /// Bytes compiled into the binary, or `None` for a downloaded face.
    fn embedded(self) -> Option<&'static [u8]> {
        match self {
            Self::JetBrainsRegular => Some(JETBRAINS_REGULAR),
            Self::JetBrainsBold => Some(JETBRAINS_BOLD),
            Self::JetBrainsItalic => Some(JETBRAINS_ITALIC),
            Self::JetBrainsBoldItalic => Some(JETBRAINS_BOLD_ITALIC),
            // The CJK fallback must exist on the first non-ASCII run, which can
            // happen before any download could finish.
            Self::MapleRegular => Some(MAPLE_REGULAR),
            Self::MesloRegular
            | Self::MesloBold
            | Self::MesloItalic
            | Self::MesloBoldItalic
            | Self::MapleBold
            | Self::MapleItalic
            | Self::MapleBoldItalic => None,
        }
    }

    /// Manifest entry for a face that is fetched instead of embedded.
    fn on_demand(self) -> Option<&'static FontAsset> {
        let file_name = match self {
            Self::MesloRegular => "MesloLGMNerdFontMono-Subset-Regular.ttf",
            Self::MesloBold => "MesloLGMNerdFontMono-Subset-Bold.ttf",
            Self::MesloItalic => "MesloLGMNerdFontMono-Subset-Italic.ttf",
            Self::MesloBoldItalic => "MesloLGMNerdFontMono-Subset-BoldItalic.ttf",
            Self::MapleBold => "MapleMono-NF-CN-Subset-Bold.ttf",
            Self::MapleItalic => "MapleMono-NF-CN-Subset-Italic.ttf",
            Self::MapleBoldItalic => "MapleMono-NF-CN-Subset-BoldItalic.ttf",
            Self::JetBrainsRegular
            | Self::JetBrainsBold
            | Self::JetBrainsItalic
            | Self::JetBrainsBoldItalic
            | Self::MapleRegular => return None,
        };
        oxideterm_font_assets::asset_for_file_name(file_name)
    }

    fn is_compressed(self) -> bool {
        self == Self::MapleRegular
    }

    /// Decodes an embedded face. Downloaded faces report an error so a caller
    /// cannot accidentally treat a missing face as an empty font.
    pub(crate) fn load(self) -> Result<Cow<'static, [u8]>> {
        let bytes = self
            .embedded()
            .with_context(|| format!("{self:?} is not embedded in the binary"))?;
        if self.is_compressed() {
            // The build script writes frames with their original length, allowing one allocation.
            let size = zstd::zstd_safe::get_frame_content_size(bytes)
                .map_err(|error| anyhow::anyhow!("invalid bundled font {self:?}: {error}"))?
                .context("bundled font frame has no content size")?;
            zstd::bulk::decompress(bytes, usize::try_from(size)?)
                .with_context(|| format!("failed to decompress bundled font {self:?}"))
                .map(Cow::Owned)
        } else {
            // Uncompressed faces stay borrowed from static rodata so macOS/Linux
            // font loaders avoid retaining duplicate heap copies.
            Ok(Cow::Borrowed(bytes))
        }
    }
}

#[allow(dead_code)]
const ALL_TERMINAL_FACES: &[BundledTerminalFace] = &[
    BundledTerminalFace::JetBrainsRegular,
    BundledTerminalFace::JetBrainsBold,
    BundledTerminalFace::JetBrainsItalic,
    BundledTerminalFace::JetBrainsBoldItalic,
    BundledTerminalFace::MesloRegular,
    BundledTerminalFace::MesloBold,
    BundledTerminalFace::MesloItalic,
    BundledTerminalFace::MesloBoldItalic,
    BundledTerminalFace::MapleRegular,
    BundledTerminalFace::MapleBold,
    BundledTerminalFace::MapleItalic,
    BundledTerminalFace::MapleBoldItalic,
];

static LOADED_TERMINAL_FACES: Mutex<Option<HashSet<BundledTerminalFace>>> = Mutex::new(None);
static ON_DEMAND_STATE: Mutex<Option<OnDemandState>> = Mutex::new(None);

/// Faces already registered plus faces with an in-flight transfer. Both are
/// process wide: a second window must not start a duplicate download.
#[derive(Default)]
struct OnDemandState {
    loaded: HashSet<BundledTerminalFace>,
    pending: HashSet<BundledTerminalFace>,
}

/// Owner of the cache and the download runtime for lazily fetched faces.
pub(crate) struct OnDemandFonts {
    store: std::sync::Arc<FontAssetStore>,
    runtime: tokio::runtime::Handle,
    text_system: std::sync::Arc<TextSystem>,
}

impl gpui::Global for OnDemandFonts {}

/// Installs the runtime owner used by [`request_on_demand_faces`].
///
/// The cache and the set of loaded faces are process wide because every window
/// shares one text system; reinstalling only replaces the runtime handle.
pub(crate) fn install_on_demand_fonts(
    cx: &mut App,
    settings_path: &std::path::Path,
    runtime: tokio::runtime::Handle,
) {
    let store = match cx.try_global::<OnDemandFonts>() {
        // Keep the existing cache owner and its cooldown history across windows.
        Some(existing) => existing.store.clone(),
        None => FontAssetStore::new(settings_path.to_path_buf()),
    };
    cx.set_global(OnDemandFonts {
        store,
        runtime,
        text_system: cx.text_system().clone(),
    });
}

pub(crate) fn load_ui_startup_fonts(
    settings: &PersistedSettings,
    text_system: &TextSystem,
) -> Result<()> {
    register_embedded_faces(text_system, &embedded_faces_for_settings(settings))
}

pub(crate) fn load_terminal_cjk_fallback_regular(text_system: &TextSystem) {
    if let Err(error) = register_embedded_faces(text_system, &[BundledTerminalFace::MapleRegular]) {
        tracing::warn!(
            error = %format!("{error:#}"),
            "failed to load bundled CJK terminal fallback; falling back to system fonts"
        );
    }
}

fn embedded_faces_for_family(family: FontFamily) -> &'static [BundledTerminalFace] {
    match family {
        // Tauri prepares regular+bold for Latin bundled fonts before open.
        FontFamily::Jetbrains => &[
            BundledTerminalFace::JetBrainsRegular,
            BundledTerminalFace::JetBrainsBold,
        ],
        // Meslo and the heavier Maple weights arrive from the font cache, so the
        // embedded Latin family is the only guaranteed face at terminal open.
        FontFamily::Meslo | FontFamily::Maple => &[BundledTerminalFace::JetBrainsRegular],
        FontFamily::Cascadia | FontFamily::Consolas | FontFamily::Menlo | FontFamily::Custom => &[],
    }
}

fn embedded_faces_for_settings(settings: &PersistedSettings) -> Vec<BundledTerminalFace> {
    // The editor and Markdown code surfaces always use the bundled JetBrains family,
    // independently of the terminal's selected family.
    let mut faces = vec![BundledTerminalFace::JetBrainsRegular];
    let terminal_faces = embedded_faces_for_family(settings.terminal.font_family);
    let terminal_faces = if terminal_faces.is_empty() {
        // System and custom choices still need a bundled monospace fallback if lookup fails.
        embedded_faces_for_family(FontFamily::Jetbrains)
    } else {
        terminal_faces
    };
    for face in terminal_faces {
        if !faces.contains(face) {
            faces.push(*face);
        }
    }
    if settings.terminal.cjk_font_family.trim() == oxideterm_settings::MAPLE_MONO_SUBSET_FAMILY
        && !faces.contains(&BundledTerminalFace::MapleRegular)
    {
        // Explicit CJK fallback selection should be ready with the terminal,
        // while Auto can wait until a terminal text run needs the fallback.
        faces.push(BundledTerminalFace::MapleRegular);
    }
    faces
}

fn on_demand_faces_for_settings(settings: &PersistedSettings) -> Vec<BundledTerminalFace> {
    let mut faces = Vec::new();
    let wants_maple = settings.terminal.font_family == FontFamily::Maple
        || settings.terminal.cjk_font_family.trim() == oxideterm_settings::MAPLE_MONO_SUBSET_FAMILY;
    if wants_maple {
        faces.extend([
            BundledTerminalFace::MapleBold,
            BundledTerminalFace::MapleItalic,
            BundledTerminalFace::MapleBoldItalic,
        ]);
    }
    if settings.terminal.font_family == FontFamily::Meslo {
        faces.extend([
            BundledTerminalFace::MesloRegular,
            BundledTerminalFace::MesloBold,
            BundledTerminalFace::MesloItalic,
            BundledTerminalFace::MesloBoldItalic,
        ]);
    }
    faces
}

/// Registers every face that the current settings can render.
///
/// Embedded faces install immediately; the rest are requested in the background
/// and appear once verified. Callers never wait for a download here.
pub(crate) fn apply_terminal_font_settings(settings: &PersistedSettings, cx: &mut App) {
    let text_system = cx.text_system().clone();
    if let Err(error) =
        register_embedded_faces(&text_system, &embedded_faces_for_settings(settings))
    {
        tracing::warn!(
            error = %format!("{error:#}"),
            "failed to load selected bundled terminal font; falling back to system fonts"
        );
    }
    if settings.general.effective_offline_mode() {
        // Offline mode is an explicit "no network" contract; a cached face is
        // still picked up by the next online pass, so nothing is lost here.
        return;
    }
    request_on_demand_faces(
        cx,
        &on_demand_faces_for_settings(settings),
        settings.general.update_source,
    );
}

fn register_embedded_faces(text_system: &TextSystem, faces: &[BundledTerminalFace]) -> Result<()> {
    let mut inserted_faces = Vec::new();
    let fonts = {
        let mut loaded = LOADED_TERMINAL_FACES
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let loaded = loaded.get_or_insert_with(HashSet::new);
        let mut fonts = Vec::new();
        for face in faces {
            if loaded.contains(face) || inserted_faces.contains(face) {
                continue;
            }
            if face.embedded().is_none() {
                // Downloading is asynchronous; a synchronous caller keeps the fallback.
                continue;
            }
            fonts.push(face.load()?);
            inserted_faces.push(*face);
        }
        // A decode failure must leave every face retryable, including earlier faces in this batch.
        loaded.extend(inserted_faces.iter().copied());
        fonts
    };
    if fonts.is_empty() {
        return Ok(());
    }
    if let Err(error) = text_system.add_fonts(fonts) {
        let mut loaded = LOADED_TERMINAL_FACES
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let loaded = loaded.get_or_insert_with(HashSet::new);
        for face in inserted_faces {
            loaded.remove(&face);
        }
        return Err(error);
    }
    Ok(())
}

/// Starts background acquisition for `faces` that are neither loaded nor pending.
///
/// Everything runs after the current frame, so a first render never waits on the
/// network. Failures are logged at debug level only: the embedded family keeps
/// rendering, and the store retries after its cooldown expires.
pub(crate) fn request_on_demand_faces(
    cx: &mut App,
    faces: &[BundledTerminalFace],
    source: UpdateSource,
) {
    let Some(fonts) = cx.try_global::<OnDemandFonts>() else {
        return;
    };
    let mut claimed = Vec::new();
    let assets: Vec<&'static FontAsset> = {
        let mut state = ON_DEMAND_STATE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let state = state.get_or_insert_with(OnDemandState::default);
        let mut assets = Vec::new();
        for face in faces {
            if state.loaded.contains(face) || state.pending.contains(face) {
                continue;
            }
            let Some(asset) = face.on_demand() else {
                continue;
            };
            state.pending.insert(*face);
            claimed.push(*face);
            assets.push(asset);
        }
        assets
    };
    if assets.is_empty() {
        return;
    }

    let store = fonts.store.clone();
    let runtime = fonts.runtime.clone();
    let text_system = fonts.text_system.clone();
    let transfer = runtime.spawn({
        let assets = assets.clone();
        async move { join_all(assets.into_iter().map(|asset| store.acquire(asset, source))).await }
    });

    cx.spawn(async move |cx| {
        // A closed window drops this task before the transfer completes; the guard
        // then releases the in-flight markers so a later window can retry them.
        let _pending = PendingFaces::new(claimed);
        let Ok(results) = transfer.await else {
            return;
        };
        let acquired: Vec<AcquiredFont> = results
            .into_iter()
            .inspect(|result: &std::result::Result<AcquiredFont, _>| {
                if let Err(error) = result {
                    tracing::debug!(%error, "terminal font is not available yet");
                }
            })
            .filter_map(Result::ok)
            .collect();
        if acquired.is_empty() {
            return;
        }
        let registered: Vec<BundledTerminalFace> = acquired
            .iter()
            .filter_map(|font| {
                ALL_TERMINAL_FACES
                    .iter()
                    .copied()
                    .find(|face| face.on_demand() == Some(font.asset))
            })
            .collect();
        let installed = acquired
            .into_iter()
            .map(|font| Cow::Owned(font.bytes))
            .collect::<Vec<_>>();

        let added = text_system.add_fonts(installed);
        if let Err(error) = &added {
            tracing::warn!(
                error = %format!("{error:#}"),
                "failed to register downloaded terminal fonts"
            );
        }
        let _ = cx.update(|cx| {
            if added.is_ok() {
                ON_DEMAND_STATE
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .get_or_insert_with(OnDemandState::default)
                    .loaded
                    .extend(registered);
                // A new face changes text metrics, so every window must shape again.
                cx.refresh_windows();
            }
        });
    })
    .detach();
}

/// Releases the process-wide in-flight markers owned by one acquisition task.
///
/// Without this a closed window would leave a face marked pending forever and
/// no later window could ever retry it. Registering the bytes happens before the
/// guard drops, so a successful face moves to `loaded` first.
struct PendingFaces {
    faces: Vec<BundledTerminalFace>,
}

impl PendingFaces {
    fn new(faces: Vec<BundledTerminalFace>) -> Self {
        Self { faces }
    }
}

impl Drop for PendingFaces {
    fn drop(&mut self) {
        if self.faces.is_empty() {
            return;
        }
        let mut state = ON_DEMAND_STATE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(state) = state.as_mut() else {
            return;
        };
        for face in self.faces.drain(..) {
            state.pending.remove(&face);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_maple_regular_preserves_the_complete_original_font() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("resources/fonts/MapleMono/MapleMono-NF-CN-Subset-Regular.ttf");
        let original = std::fs::read(path).unwrap();
        let decoded = BundledTerminalFace::MapleRegular.load().unwrap();
        assert!(
            decoded.as_ref() == original.as_slice(),
            "the embedded CJK fallback must preserve every original byte"
        );
        assert!(
            BundledTerminalFace::MapleRegular.embedded().unwrap().len() < original.len(),
            "the embedded CJK fallback must stay compressed"
        );
    }

    #[test]
    fn on_demand_faces_match_the_repository_sources() {
        for face in ALL_TERMINAL_FACES {
            match (face.embedded(), face.on_demand()) {
                (Some(_), None) => {}
                (None, Some(asset)) => {
                    // The manifest pins decoded bytes; the release pipeline compresses
                    // this exact file, so a stale pin would publish an unusable artifact.
                    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                        .join("resources/fonts")
                        .join(asset.family)
                        .join(asset.file_name);
                    let original = std::fs::read(&path).unwrap_or_else(|error| {
                        panic!("missing repository font {}: {error}", path.display())
                    });
                    assert_eq!(
                        original.len() as u64,
                        asset.font_bytes,
                        "{face:?} must pin the repository file length"
                    );
                    assert_eq!(
                        oxideterm_font_assets::sha256_hex(&original),
                        asset.font_sha256,
                        "{face:?} must pin the repository file digest"
                    );
                }
                (Some(_), Some(_)) => panic!("{face:?} cannot be both embedded and downloaded"),
                (None, None) => panic!("{face:?} has no source"),
            }
        }
    }

    #[test]
    fn on_demand_faces_cover_every_manifest_entry() {
        for asset in oxideterm_font_assets::on_demand_assets() {
            let face = ALL_TERMINAL_FACES
                .iter()
                .find(|face| face.on_demand() == Some(asset))
                .unwrap_or_else(|| panic!("{} has no face", asset.file_name));
            assert!(
                face.embedded().is_none(),
                "{face:?} must be downloaded, not embedded"
            );
            assert_eq!(
                asset.remote_file_name(),
                format!("{}.zst", asset.file_name),
                "{face:?} must be published as a Zstd artifact"
            );
        }
    }

    #[test]
    fn bundled_terminal_faces_use_one_runtime_family_name() {
        for face in ALL_TERMINAL_FACES {
            let expected_family = match face {
                BundledTerminalFace::JetBrainsRegular
                | BundledTerminalFace::JetBrainsBold
                | BundledTerminalFace::JetBrainsItalic
                | BundledTerminalFace::JetBrainsBoldItalic => {
                    oxideterm_settings::JETBRAINS_MONO_SUBSET_FAMILY
                }
                BundledTerminalFace::MesloRegular
                | BundledTerminalFace::MesloBold
                | BundledTerminalFace::MesloItalic
                | BundledTerminalFace::MesloBoldItalic => oxideterm_settings::MESLO_SUBSET_FAMILY,
                BundledTerminalFace::MapleRegular
                | BundledTerminalFace::MapleBold
                | BundledTerminalFace::MapleItalic
                | BundledTerminalFace::MapleBoldItalic => {
                    oxideterm_settings::MAPLE_MONO_SUBSET_FAMILY
                }
            };

            let bytes = match face.embedded() {
                Some(_) => face.load().unwrap(),
                None => {
                    let asset = face.on_demand().unwrap();
                    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                        .join("resources/fonts")
                        .join(asset.family)
                        .join(asset.file_name);
                    Cow::Owned(std::fs::read(&path).unwrap())
                }
            };
            let runtime_family_names = sfnt_runtime_family_names(&bytes);
            assert!(
                !runtime_family_names.is_empty(),
                "{face:?} must declare a runtime family name"
            );
            assert!(
                runtime_family_names
                    .iter()
                    .all(|family| family == expected_family),
                "{face:?} declares conflicting runtime family names: {runtime_family_names:?}"
            );
        }
    }

    #[test]
    fn terminal_open_keeps_only_embedded_faces() {
        use BundledTerminalFace::{JetBrainsRegular, MapleRegular, MesloRegular};
        let mut auto = PersistedSettings::default();
        auto.terminal.font_family = FontFamily::Jetbrains;
        auto.terminal.cjk_font_family.clear();
        assert_eq!(embedded_faces_for_settings(&auto), [JetBrainsRegular]);
        assert!(on_demand_faces_for_settings(&auto).is_empty());

        let mut meslo = PersistedSettings::default();
        meslo.terminal.font_family = FontFamily::Meslo;
        assert_eq!(embedded_faces_for_settings(&meslo), [JetBrainsRegular]);
        assert!(on_demand_faces_for_settings(&meslo).contains(&MesloRegular));

        let mut maple_cjk = PersistedSettings::default();
        maple_cjk.terminal.cjk_font_family = oxideterm_settings::MAPLE_MONO_SUBSET_FAMILY.into();
        assert!(embedded_faces_for_settings(&maple_cjk).contains(&MapleRegular));
        assert_eq!(
            on_demand_faces_for_settings(&maple_cjk),
            [
                BundledTerminalFace::MapleBold,
                BundledTerminalFace::MapleItalic,
                BundledTerminalFace::MapleBoldItalic
            ]
        );
    }

    #[test]
    fn app_code_font_is_loaded_for_every_terminal_family() {
        for family in [
            FontFamily::Jetbrains,
            FontFamily::Meslo,
            FontFamily::Maple,
            FontFamily::Cascadia,
            FontFamily::Consolas,
            FontFamily::Menlo,
            FontFamily::Custom,
        ] {
            let mut settings = PersistedSettings::default();
            settings.terminal.font_family = family;

            assert!(
                embedded_faces_for_settings(&settings)
                    .contains(&BundledTerminalFace::JetBrainsRegular),
                "{family:?} must keep the app code font available"
            );
        }
    }

    fn sfnt_runtime_family_names(bytes: &[u8]) -> Vec<String> {
        let Ok(face) = ttf_parser::Face::parse(bytes, 0) else {
            return Vec::new();
        };
        face.names()
            .into_iter()
            .filter(|name| {
                name.name_id == ttf_parser::name_id::FAMILY
                    || name.name_id == ttf_parser::name_id::TYPOGRAPHIC_FAMILY
            })
            .filter_map(|name| name.to_string())
            .collect()
    }
}
