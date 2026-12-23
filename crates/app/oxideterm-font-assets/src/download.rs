// Copyright (C) 2026 AnalyseDeCircuit
// SPDX-License-Identifier: GPL-3.0-only

//! Acquisition of on-demand font faces: cache first, then the release channels.
//!
//! The store never hands out unverified bytes and never runs two transfers for
//! the same face. A failed channel is retried with backoff, then the mirror is
//! tried, and only then does the face enter a cooldown so a broken network does
//! not turn every render into another request.

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, LazyLock, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use anyhow::Context as _;
use futures_util::StreamExt as _;
use oxideterm_settings::UpdateSource;
use tokio_util::sync::CancellationToken;

use crate::{
    cache::{cached_path, digest_matches, read_cached},
    manifest::{FontAsset, MANIFEST_TAG},
};

/// Upper bound for one compressed artifact. Guards against error pages and
/// misconfigured mirrors without trusting the server's advertised length.
pub const MAX_FONT_ASSET_BYTES: u64 = 8 * 1024 * 1024;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
const ATTEMPTS_PER_CHANNEL: u32 = 3;
const RETRY_BASE_DELAY: Duration = Duration::from_millis(400);
const RETRY_MAX_DELAY: Duration = Duration::from_secs(8);
/// After both channels fail, leave the face alone for a while.
const FAILURE_COOLDOWN: Duration = Duration::from_secs(300);

/// Where the returned bytes came from.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AcquiredFontSource {
    /// The verified local cache already held the face.
    Cache,
    /// The face was downloaded and installed into the cache.
    Download,
}

/// A verified font together with the manifest entry it satisfies.
#[derive(Clone, Debug)]
pub struct AcquiredFont {
    pub asset: &'static FontAsset,
    pub bytes: Vec<u8>,
    pub source: AcquiredFontSource,
}

#[derive(Debug, thiserror::Error)]
pub enum FontAssetError {
    #[error("font download cancelled")]
    Cancelled,
    #[error("font channel returned HTTP {status} for {url}")]
    Status { url: String, status: u16 },
    #[error("font transfer failed: {0}")]
    Transport(String),
    #[error("font artifact for {0} exceeds the size limit")]
    TooLarge(&'static str),
    #[error("font artifact for {0} does not match the manifest digest")]
    DigestMismatch(&'static str),
    #[error("font artifact for {0} could not be decoded: {1}")]
    Decode(&'static str, String),
    #[error("font cache is unavailable: {0}")]
    Cache(String),
}

/// Per-face transfer ownership shared by every window of the process.
pub struct FontAssetStore {
    settings_path: PathBuf,
    client: LazyLock<Result<reqwest::Client, String>>,
    gates: Mutex<HashMap<&'static str, Arc<tokio::sync::Mutex<()>>>>,
    cooldowns: Mutex<HashMap<&'static str, Instant>>,
    cancel: CancellationToken,
}

impl FontAssetStore {
    pub fn new(settings_path: PathBuf) -> Arc<Self> {
        Arc::new(Self {
            settings_path,
            client: LazyLock::new(build_client),
            gates: Mutex::new(HashMap::new()),
            cooldowns: Mutex::new(HashMap::new()),
            cancel: CancellationToken::new(),
        })
    }

    /// Stops every pending transfer. Called when the workspace owner goes away.
    pub fn cancel_all(&self) {
        self.cancel.cancel();
    }

    /// Returns verified bytes for `asset`, reading the cache before the network.
    ///
    /// `source` selects the preferred release channel; the other channel is the
    /// fallback. Concurrent calls for the same face share one transfer.
    pub async fn acquire(
        &self,
        asset: &'static FontAsset,
        source: UpdateSource,
    ) -> Result<AcquiredFont, FontAssetError> {
        if let Some(bytes) = self.read_cache(asset).await? {
            return Ok(AcquiredFont {
                asset,
                bytes,
                source: AcquiredFontSource::Cache,
            });
        }

        let gate = self.face_gate(asset);
        let _permit = gate.lock().await;
        // A parallel caller may have finished the transfer while this one waited.
        if let Some(bytes) = self.read_cache(asset).await? {
            return Ok(AcquiredFont {
                asset,
                bytes,
                source: AcquiredFontSource::Cache,
            });
        }
        if self.in_cooldown(asset) {
            return Err(FontAssetError::Transport(format!(
                "{} is cooling down after a failed transfer",
                asset.file_name
            )));
        }

        let bytes = self.download(asset, source).await?;
        Ok(AcquiredFont {
            asset,
            bytes,
            source: AcquiredFontSource::Download,
        })
    }

    fn face_gate(&self, asset: &'static FontAsset) -> Arc<tokio::sync::Mutex<()>> {
        let mut gates = self
            .gates
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        gates
            .entry(asset.file_name)
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone()
    }

    fn in_cooldown(&self, asset: &'static FontAsset) -> bool {
        let cooldowns = self
            .cooldowns
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        cooldowns
            .get(asset.file_name)
            .is_some_and(|started| started.elapsed() < FAILURE_COOLDOWN)
    }

    async fn read_cache(
        &self,
        asset: &'static FontAsset,
    ) -> Result<Option<Vec<u8>>, FontAssetError> {
        let settings_path = self.settings_path.clone();
        let asset = *asset;
        tokio::task::spawn_blocking(move || read_cached(&settings_path, &asset))
            .await
            .map_err(|error| FontAssetError::Cache(error.to_string()))?
            .map_err(|error| FontAssetError::Cache(format!("{error:#}")))
    }

    async fn download(
        &self,
        asset: &'static FontAsset,
        source: UpdateSource,
    ) -> Result<Vec<u8>, FontAssetError> {
        let client = self.client.as_ref().map_err(|error| {
            FontAssetError::Transport(format!("font client unavailable: {error}"))
        })?;
        let mut last_error = None;
        for url in channel_urls(asset, source) {
            let decoded = match self.download_from_channel(client, asset, &url).await {
                Ok(compressed) => match decode_verified(asset, &compressed) {
                    Ok(bytes) => bytes,
                    Err(error) => {
                        // A corrupt artifact may still be correct on the mirror.
                        last_error = Some(error);
                        continue;
                    }
                },
                Err(FontAssetError::Cancelled) => return Err(FontAssetError::Cancelled),
                Err(error) => {
                    last_error = Some(error);
                    continue;
                }
            };
            match self.install(asset, decoded).await {
                Ok(bytes) => {
                    self.clear_failure(asset);
                    return Ok(bytes);
                }
                Err(error) => last_error = Some(error),
            }
        }
        self.record_failure(asset);
        Err(last_error.unwrap_or_else(|| {
            FontAssetError::Transport(format!("no channel for {}", asset.file_name))
        }))
    }

    async fn download_from_channel(
        &self,
        client: &reqwest::Client,
        asset: &'static FontAsset,
        url: &str,
    ) -> Result<Vec<u8>, FontAssetError> {
        let mut delay = RETRY_BASE_DELAY;
        let mut last_error = None;
        for attempt in 0..ATTEMPTS_PER_CHANNEL {
            if attempt > 0 {
                tokio::select! {
                    () = tokio::time::sleep(delay_with_jitter(delay)) => {}
                    () = self.cancel.cancelled() => return Err(FontAssetError::Cancelled),
                }
                delay = (delay * 2).min(RETRY_MAX_DELAY);
            }
            match self.transfer(client, asset, url).await {
                Ok(bytes) => return Ok(bytes),
                Err(FontAssetError::Cancelled) => return Err(FontAssetError::Cancelled),
                Err(error) => {
                    tracing::debug!(
                        font = asset.file_name,
                        %error,
                        attempt,
                        "terminal font channel attempt failed"
                    );
                    last_error = Some(error);
                }
            }
        }
        Err(last_error.unwrap_or_else(|| {
            FontAssetError::Transport(format!("no attempt for {}", asset.file_name))
        }))
    }

    async fn transfer(
        &self,
        client: &reqwest::Client,
        asset: &'static FontAsset,
        url: &str,
    ) -> Result<Vec<u8>, FontAssetError> {
        let request = client.get(url).header(
            reqwest::header::ACCEPT_ENCODING,
            reqwest::header::HeaderValue::from_static("identity"),
        );
        let response = tokio::select! {
            result = request.send() => result.map_err(|error| FontAssetError::Transport(error.to_string()))?,
            () = self.cancel.cancelled() => return Err(FontAssetError::Cancelled),
        };
        let status = response.status();
        if !status.is_success() {
            return Err(FontAssetError::Status {
                url: url.to_string(),
                status: status.as_u16(),
            });
        }
        if response
            .content_length()
            .is_some_and(|length| length > MAX_FONT_ASSET_BYTES)
        {
            return Err(FontAssetError::TooLarge(asset.file_name));
        }

        // Zstd output is smaller than the SFNT payload, so the transfer cap also
        // bounds what this loop can accumulate.
        let mut body = Vec::with_capacity(asset.font_bytes.min(MAX_FONT_ASSET_BYTES) as usize / 2);
        let mut stream = response.bytes_stream();
        loop {
            let next = tokio::select! {
                item = stream.next() => item,
                () = self.cancel.cancelled() => return Err(FontAssetError::Cancelled),
            };
            let Some(chunk) = next else { break };
            let chunk = chunk.map_err(|error| FontAssetError::Transport(error.to_string()))?;
            if body.len() as u64 + chunk.len() as u64 > MAX_FONT_ASSET_BYTES {
                return Err(FontAssetError::TooLarge(asset.file_name));
            }
            body.extend_from_slice(&chunk);
        }

        if body.is_empty() {
            return Err(FontAssetError::Transport(format!(
                "empty artifact for {}",
                asset.file_name
            )));
        }
        Ok(body)
    }

    async fn install(
        &self,
        asset: &'static FontAsset,
        bytes: Vec<u8>,
    ) -> Result<Vec<u8>, FontAssetError> {
        let settings_path = self.settings_path.clone();
        let path = cached_path(&settings_path, asset);
        let written = bytes.clone();
        tokio::task::spawn_blocking(move || {
            oxideterm_atomic_file::durable_write(&path, &written)
                .with_context(|| format!("failed to cache terminal font {}", path.display()))
        })
        .await
        .map_err(|error| FontAssetError::Cache(error.to_string()))?
        .map_err(|error| FontAssetError::Cache(format!("{error:#}")))?;
        Ok(bytes)
    }

    fn clear_failure(&self, asset: &'static FontAsset) {
        self.cooldowns
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(asset.file_name);
    }

    fn record_failure(&self, asset: &'static FontAsset) {
        self.cooldowns
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(asset.file_name, Instant::now());
    }
}

impl Drop for FontAssetStore {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// Decodes a compressed artifact and verifies the SFNT payload against the manifest.
fn decode_verified(
    asset: &'static FontAsset,
    compressed: &[u8],
) -> Result<Vec<u8>, FontAssetError> {
    let size = zstd::zstd_safe::get_frame_content_size(compressed)
        .map_err(|error| FontAssetError::Decode(asset.file_name, error.to_string()))?
        .ok_or_else(|| {
            FontAssetError::Decode(asset.file_name, "frame has no content size".to_string())
        })?;
    let size = usize::try_from(size)
        .map_err(|error| FontAssetError::Decode(asset.file_name, error.to_string()))?;
    if size as u64 != asset.font_bytes {
        return Err(FontAssetError::DigestMismatch(asset.file_name));
    }
    let decoded = zstd::bulk::decompress(compressed, size)
        .map_err(|error| FontAssetError::Decode(asset.file_name, error.to_string()))?;
    if decoded.len() as u64 != asset.font_bytes || !digest_matches(&decoded, asset.font_sha256) {
        return Err(FontAssetError::DigestMismatch(asset.file_name));
    }
    Ok(decoded)
}

/// Channel order for one acquisition: the preferred source first, then the other.
fn channel_urls(asset: &'static FontAsset, source: UpdateSource) -> Vec<String> {
    let file_name = asset.remote_file_name();
    let github = format!(
        "{}{MANIFEST_TAG}/{file_name}",
        oxideterm_update::GITHUB_RELEASE_DOWNLOAD_PREFIX
    );
    let atomgit = format!(
        "{}{MANIFEST_TAG}/{file_name}",
        oxideterm_update::ATOMGIT_RELEASE_DOWNLOAD_PREFIX
    );
    match source {
        // AtomGit users prefer the domestic mirror; Auto keeps the canonical origin.
        UpdateSource::Atomgit => vec![atomgit, github],
        UpdateSource::Auto | UpdateSource::Github => vec![github, atomgit],
    }
}

fn build_client() -> Result<reqwest::Client, String> {
    oxideterm_network_proxy::application_http_client_builder()
        .map_err(|error| error.to_string())?
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(REQUEST_TIMEOUT)
        .user_agent(format!(
            "OxideTerm/{}",
            oxideterm_environment::app_version()
        ))
        .build()
        .map_err(|error| error.to_string())
}

fn delay_with_jitter(base: Duration) -> Duration {
    // Jitter keeps parallel faces from retrying in lockstep after an outage.
    let seed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| u64::from(elapsed.subsec_nanos()))
        .unwrap_or_default();
    let spread = (base.as_millis() as u64 / 2).max(1);
    base + Duration::from_millis(seed % spread)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn compressed(payload: &[u8]) -> Vec<u8> {
        zstd::bulk::compress(payload, 3).expect("test payload must compress")
    }

    #[test]
    fn manifest_channels_follow_the_selected_download_source() {
        let asset = &crate::manifest::MESLO_REGULAR;
        let file_name = asset.remote_file_name();

        let github_first = channel_urls(asset, UpdateSource::Auto);
        assert!(github_first[0].starts_with(oxideterm_update::GITHUB_RELEASE_DOWNLOAD_PREFIX));
        assert!(github_first[1].starts_with(oxideterm_update::ATOMGIT_RELEASE_DOWNLOAD_PREFIX));

        let atomgit_first = channel_urls(asset, UpdateSource::Atomgit);
        assert!(atomgit_first[0].starts_with(oxideterm_update::ATOMGIT_RELEASE_DOWNLOAD_PREFIX));
        assert!(atomgit_first[1].starts_with(oxideterm_update::GITHUB_RELEASE_DOWNLOAD_PREFIX));

        for url in github_first.iter().chain(atomgit_first.iter()) {
            assert!(
                url.ends_with(&format!("{}/{file_name}", crate::manifest::MANIFEST_TAG)),
                "artifacts must be addressed by immutable tag, got {url}"
            );
        }
    }

    #[test]
    fn artifact_decoding_rejects_bytes_that_do_not_match_the_manifest() {
        let asset = &crate::manifest::MESLO_REGULAR;
        let pinned = vec![0u8; asset.font_bytes as usize];

        // Same decoded length as the manifest pins, so only the digest can reject it.
        let error = decode_verified(asset, &compressed(&pinned))
            .expect_err("a payload with the wrong digest must be rejected");

        assert!(
            matches!(error, FontAssetError::DigestMismatch(name) if name == asset.file_name),
            "unexpected rejection: {error}"
        );
    }
}
