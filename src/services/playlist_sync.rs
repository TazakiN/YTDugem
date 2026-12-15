//! Two-way additive synchronization between local YTDugem playlists and the signed-in
//! Google YouTube Music account's playlists.

use super::{
    add_videos_to_playlist, create_playlist, is_video_id, library_playlists, playlist_all,
    remove_from_playlist, ShelfItem, SIGN_IN_EXPIRED,
};
use crate::model::Track;
use crate::store::{normalize_youtube_playlist_id, Playlist};
use anyhow::{bail, Result};
use std::collections::HashSet;

const CREATE_CHUNK: usize = 50;

/// Pure diff between a local playlist's tracks and a YouTube Music playlist's tracks.
/// Additive merge: YouTube tracks unique to local are pushed; tracks unique to YouTube are pulled;
/// local audio files (non-YouTube tracks) are preserved locally and skipped on YouTube.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MergePlan {
    pub to_push: Vec<String>,
    pub to_pull: Vec<Track>,
    pub skipped_local: usize,
}

#[derive(Clone, Debug)]
pub struct PlaylistSyncOutcome {
    pub local_id: String,
    pub local_name: String,
    pub youtube_id: String,
    pub created_remote: bool,
    pub linked_existing: bool,
    pub pushed: usize,
    pub pulled: usize,
    pub skipped_local: usize,
    pub added_tracks: Vec<Track>,
    /// Updated name from YouTube Music when an already-linked playlist was renamed remotely.
    pub remote_name: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct SyncAllOutcome {
    pub synced: Vec<PlaylistSyncOutcome>,
    pub skipped_playlists: usize,
    pub errors: Vec<(String, String)>,
}

pub fn has_youtube_tracks(tracks: &[Track]) -> bool {
    tracks.iter().any(|t| is_video_id(&t.id))
}

/// Compute the additive merge plan between `local_tracks` and `remote_tracks`.
pub fn plan_merge(local_tracks: &[Track], remote_tracks: &[Track]) -> MergePlan {
    let mut remote_ids: HashSet<&str> = HashSet::new();
    for track in remote_tracks {
        if is_video_id(&track.id) {
            remote_ids.insert(track.id.as_str());
        }
    }

    let mut local_ids: HashSet<&str> = HashSet::new();
    let mut to_push = Vec::new();
    let mut skipped_local = 0;

    for track in local_tracks {
        if is_video_id(&track.id) {
            if local_ids.insert(track.id.as_str()) && !remote_ids.contains(track.id.as_str()) {
                to_push.push(track.id.clone());
            }
        } else {
            skipped_local += 1;
        }
    }

    let mut pulled_ids: HashSet<&str> = HashSet::new();
    let mut to_pull = Vec::new();
    for track in remote_tracks {
        if is_video_id(&track.id)
            && !local_ids.contains(track.id.as_str())
            && pulled_ids.insert(track.id.as_str())
        {
            to_pull.push(track.clone());
        }
    }

    MergePlan {
        to_push,
        to_pull,
        skipped_local,
    }
}

/// Find an unclaimed YouTube Music playlist in `remote_playlists` whose title matches `local_name`
/// (case-insensitive, trimmed). Never matches the special Liked Music playlist (`LM`).
pub fn find_matching_remote_playlist(
    local_name: &str,
    remote_playlists: &[ShelfItem],
    claimed_yt_ids: &HashSet<String>,
) -> Option<String> {
    let target = local_name.trim().to_lowercase();
    if target.is_empty() {
        return None;
    }
    for item in remote_playlists {
        let Some(browse_id) = item.browse_id.as_deref() else {
            continue;
        };
        let Some(yt_id) = normalize_youtube_playlist_id(browse_id) else {
            continue;
        };
        if yt_id == "LM" || claimed_yt_ids.contains(&yt_id) {
            continue;
        }
        if item.title.trim().to_lowercase() == target {
            return Some(yt_id);
        }
    }
    None
}

/// Sync a single local playlist with YouTube Music.
///
/// - If `local.youtube_id` is set, fetches that remote playlist and performs an additive merge.
/// - Otherwise, checks `remote_list` (fetching `library_playlists()` if `None`) for an unclaimed
///   editable playlist with the same name to link; if none exists, creates a new private YouTube
///   Music playlist seeded with the local YouTube tracks.
pub fn sync_playlist(
    local: &Playlist,
    remote_list: Option<&[ShelfItem]>,
    claimed_yt_ids: &mut HashSet<String>,
) -> Result<PlaylistSyncOutcome> {
    if let Some(yt_id) = local
        .youtube_id
        .as_deref()
        .and_then(normalize_youtube_playlist_id)
    {
        return sync_linked_playlist(local, &yt_id, false, claimed_yt_ids);
    }

    let fetched;
    let remotes = match remote_list {
        Some(list) => list,
        None => {
            fetched = library_playlists()?;
            &fetched
        }
    };

    if let Some(matched_id) = find_matching_remote_playlist(&local.name, remotes, claimed_yt_ids) {
        if let Ok(outcome) = sync_linked_playlist(local, &matched_id, true, claimed_yt_ids) {
            return Ok(outcome);
        }
    }

    let plan = plan_merge(&local.tracks, &[]);
    let first_chunk = &plan.to_push[..plan.to_push.len().min(CREATE_CHUNK)];
    let new_id = create_playlist(&local.name, "PRIVATE", first_chunk)?;
    let normalized = normalize_youtube_playlist_id(&new_id).unwrap_or(new_id);
    if plan.to_push.len() > CREATE_CHUNK {
        add_videos_to_playlist(&normalized, &plan.to_push[CREATE_CHUNK..])?;
    }
    claimed_yt_ids.insert(normalized.clone());

    Ok(PlaylistSyncOutcome {
        local_id: local.id.clone(),
        local_name: local.name.clone(),
        youtube_id: normalized,
        created_remote: true,
        linked_existing: false,
        pushed: plan.to_push.len(),
        pulled: 0,
        skipped_local: plan.skipped_local,
        added_tracks: vec![],
        remote_name: None,
    })
}

fn sync_linked_playlist(
    local: &Playlist,
    yt_id: &str,
    newly_linked: bool,
    claimed_yt_ids: &mut HashSet<String>,
) -> Result<PlaylistSyncOutcome> {
    let remote = playlist_all(&format!("VL{yt_id}"))?;
    if !remote.editable {
        bail!(
            "YouTube Music playlist “{}” cannot be edited by this account",
            remote.title
        );
    }
    let plan = plan_merge(&local.tracks, &remote.tracks);
    if !plan.to_push.is_empty() {
        add_videos_to_playlist(yt_id, &plan.to_push)?;
    }
    claimed_yt_ids.insert(yt_id.to_owned());

    let remote_name = (!newly_linked
        && !remote.title.trim().is_empty()
        && remote.title.trim() != local.name.trim())
    .then(|| remote.title.trim().to_owned());

    Ok(PlaylistSyncOutcome {
        local_id: local.id.clone(),
        local_name: local.name.clone(),
        youtube_id: yt_id.to_owned(),
        created_remote: false,
        linked_existing: newly_linked,
        pushed: plan.to_push.len(),
        pulled: plan.to_pull.len(),
        skipped_local: plan.skipped_local,
        added_tracks: plan.to_pull,
        remote_name,
    })
}

/// Sync all eligible local playlists with YouTube Music.
/// Unlinked playlists that contain no YouTube tracks (local audio files only or empty) are skipped
/// during bulk sync so they do not create empty playlists on YouTube Music.
pub fn sync_all_playlists(locals: &[Playlist]) -> Result<SyncAllOutcome> {
    let remotes = library_playlists()?;
    let mut claimed: HashSet<String> = locals
        .iter()
        .filter_map(|p| {
            p.youtube_id
                .as_deref()
                .and_then(normalize_youtube_playlist_id)
        })
        .collect();

    let mut out = SyncAllOutcome::default();
    for local in locals {
        if local.youtube_id.is_none() && !has_youtube_tracks(&local.tracks) {
            out.skipped_playlists += 1;
            continue;
        }
        match sync_playlist(local, Some(&remotes), &mut claimed) {
            Ok(outcome) => out.synced.push(outcome),
            Err(e) => {
                let msg = format!("{e:#}");
                if msg == SIGN_IN_EXPIRED {
                    return Err(e);
                }
                out.errors.push((local.name.clone(), msg));
            }
        }
    }
    Ok(out)
}

/// Remove a track by its YouTube `video_id` from a linked YouTube playlist by looking up its
/// current `playlistSetVideoId`. Returns `Ok(false)` if the track is not on the remote playlist.
pub fn remove_video_by_id(playlist_id: &str, video_id: &str) -> Result<bool> {
    if !is_video_id(video_id) {
        return Ok(false);
    }
    let clean = normalize_youtube_playlist_id(playlist_id)
        .ok_or_else(|| anyhow::anyhow!("Invalid YouTube playlist id"))?;
    let remote = playlist_all(&format!("VL{clean}"))?;
    let Some(set_id) = remote.set_ids.get(video_id) else {
        return Ok(false);
    };
    remove_from_playlist(&clean, video_id, set_id)?;
    Ok(true)
}

/// Human-readable toast message for a single playlist sync outcome.
pub fn format_outcome(o: &PlaylistSyncOutcome) -> String {
    let mut parts = Vec::new();
    if o.created_remote {
        parts.push("created on YouTube Music".to_owned());
    } else if o.linked_existing {
        parts.push("linked to YouTube Music".to_owned());
    }
    if o.pushed > 0 {
        parts.push(format!("{} added to YouTube", o.pushed));
    }
    if o.pulled > 0 {
        parts.push(format!("{} pulled from YouTube", o.pulled));
    }
    if o.skipped_local > 0 {
        parts.push(format!("{} local-only kept here", o.skipped_local));
    }
    if parts.is_empty() {
        format!("“{}” is already up to date", o.local_name)
    } else {
        format!("Synced “{}”: {}", o.local_name, parts.join(", "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn yt_track(id: &str, title: &str) -> Track {
        Track {
            id: id.into(),
            title: title.into(),
            ..Default::default()
        }
    }

    fn local_track(path: &str, title: &str) -> Track {
        Track {
            id: String::new(),
            title: title.into(),
            source: path.into(),
            ..Default::default()
        }
    }

    #[test]
    fn plan_merge_is_additive_and_preserves_local_files() {
        let local = vec![
            yt_track("aaaaaaaaaaa", "Shared"),
            local_track("C:\\music\\song.mp3", "Local MP3"),
            yt_track("bbbbbbbbbbb", "Local Only YT"),
            yt_track("bbbbbbbbbbb", "Duplicate Local YT"),
        ];
        let remote = vec![
            yt_track("aaaaaaaaaaa", "Shared"),
            yt_track("ccccccccccc", "Remote Only YT"),
            yt_track("ccccccccccc", "Duplicate Remote YT"),
        ];
        let plan = plan_merge(&local, &remote);
        assert_eq!(plan.to_push, vec!["bbbbbbbbbbb"]);
        assert_eq!(plan.to_pull.len(), 1);
        assert_eq!(plan.to_pull[0].id, "ccccccccccc");
        assert_eq!(plan.skipped_local, 1);
    }

    #[test]
    fn find_matching_remote_playlist_matches_case_insensitively_and_skips_lm_and_claimed() {
        let remotes = vec![
            ShelfItem {
                title: "Liked Music".into(),
                browse_id: Some("VLLM".into()),
                ..Default::default()
            },
            ShelfItem {
                title: "Chill Vibes".into(),
                browse_id: Some("VLPL111".into()),
                ..Default::default()
            },
            ShelfItem {
                title: "Workout".into(),
                browse_id: Some("VLPL222".into()),
                ..Default::default()
            },
        ];
        let mut claimed = HashSet::new();
        assert_eq!(
            find_matching_remote_playlist("Liked Music", &remotes, &claimed),
            None
        );
        assert_eq!(
            find_matching_remote_playlist("  chill vibes ", &remotes, &claimed).as_deref(),
            Some("PL111")
        );
        claimed.insert("PL111".into());
        assert_eq!(
            find_matching_remote_playlist("Chill Vibes", &remotes, &claimed),
            None
        );
        assert_eq!(
            find_matching_remote_playlist("WORKOUT", &remotes, &claimed).as_deref(),
            Some("PL222")
        );
    }

    #[test]
    fn format_outcome_describes_changes_clearly() {
        let up_to_date = PlaylistSyncOutcome {
            local_id: "local-1".into(),
            local_name: "Mix".into(),
            youtube_id: "PL1".into(),
            created_remote: false,
            linked_existing: false,
            pushed: 0,
            pulled: 0,
            skipped_local: 0,
            added_tracks: vec![],
            remote_name: None,
        };
        assert_eq!(format_outcome(&up_to_date), "“Mix” is already up to date");

        let created = PlaylistSyncOutcome {
            created_remote: true,
            pushed: 3,
            skipped_local: 1,
            ..up_to_date
        };
        assert_eq!(
            format_outcome(&created),
            "Synced “Mix”: created on YouTube Music, 3 added to YouTube, 1 local-only kept here"
        );
    }
}
