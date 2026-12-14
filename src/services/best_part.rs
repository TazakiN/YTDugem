//! Where a song's best part starts, from YouTube's "Most replayed" heatmap and repeated lines in
//! synced lyrics (upstream `BestPart.kt`).

use serde_json::Value;
use std::collections::HashMap;

/// Nothing in a song's opening seconds counts: everyone "replays" the start.
pub const SKIP_HEAD_MS: u64 = 5_000;
/// A best part needs some song left after it to be worth jumping to.
pub const SKIP_TAIL_MS: u64 = 30_000;
/// Interludes and skits have no best part to skip to.
pub const MIN_SONG_MS: u64 = 60_000;

/// Fewer markers than this means YouTube has too few views on the video to chart.
const MIN_MARKERS: usize = 10;
/// How far, as a share, the peak has to stand above the surrounding trend.
const MIN_RISE: f32 = 0.08;
/// Minimum absolute lift above the surrounding trend, since curves are 0..1.
const MIN_LIFT: f32 = 0.03;
/// Smoothing half-window around a moment so one noisy spike does not beat a chorus.
const SMOOTH_HALF_MS: f64 = 4_500.0;
/// Half-window for the surrounding median trend.
const TREND_HALF_MS: f64 = 45_000.0;
/// Floor on the surrounding trend so a near-silent stretch cannot magnify noise.
const TREND_FLOOR: f32 = 0.05;

/// YouTube's "Most replayed" curve for a video: normalized replay intensity (`0.0..=1.0`) per
/// `segment_ms` slice from start to end.
#[derive(Clone, Debug, PartialEq)]
pub struct Heatmap {
    pub segment_ms: u64,
    pub intensity: Vec<f32>,
}

/// Which signal located the song's best part.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BestPartSource {
    Heatmap,
    Lyrics,
}

/// Detected start timestamp (seconds) and the signal that produced it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BestPartStart {
    pub start_secs: f64,
    pub source: BestPartSource,
}

/// Parses YouTube's `macroMarkersListEntity` heatmap from a `youtube.com/youtubei/v1/next` JSON
/// response, or returns `None` when the video has no usable curve.
pub fn parse_heatmap(response: &Value) -> Option<Heatmap> {
    let entity = find_heatmap_entity(response)?;
    let raw_markers = entity.pointer("/markersList/markers")?.as_array()?;
    let mut markers: Vec<(u64, u64, f32)> = raw_markers
        .iter()
        .filter_map(|marker| {
            let obj = marker.as_object()?;
            let start = json_u64(obj.get("startMillis")?)?;
            let duration = json_u64(obj.get("durationMillis")?)?;
            let heat = json_f32(obj.get("intensityScoreNormalized")?)?.clamp(0.0, 1.0);
            Some((start, duration, heat))
        })
        .collect();
    if markers.len() < MIN_MARKERS {
        return None;
    }
    markers.sort_by_key(|m| m.0);
    // Segments are equal slices (typically 1/100 of the video); use the median in case the final
    // marker is truncated.
    let mut durations: Vec<u64> = markers.iter().map(|m| m.1).collect();
    durations.sort_unstable();
    let segment_ms = durations[durations.len() / 2];
    if segment_ms == 0 {
        return None;
    }
    Some(Heatmap {
        segment_ms,
        intensity: markers.into_iter().map(|m| m.2).collect(),
    })
}

/// Finds the best part start in seconds from `heatmap` and/or synced `lyric_lines` `(time_secs,
/// text)`. Returns `None` for tracks shorter than 60s or when neither signal finds a confident
/// peak.
pub fn find_best_part(
    heatmap: Option<&Heatmap>,
    lyric_lines: &[(f64, &str)],
    duration_secs: f64,
) -> Option<BestPartStart> {
    if !duration_secs.is_finite() || duration_secs < 0.0 {
        return None;
    }
    if duration_secs > 0.0 && duration_secs < (MIN_SONG_MS as f64 / 1000.0) {
        return None;
    }
    let duration_ms = if duration_secs > 0.0 {
        (duration_secs * 1000.0).round() as u64
    } else {
        0
    };
    let synced = lyric_lines.iter().any(|(t, _)| t.is_finite() && *t > 0.0);
    let line_starts: Vec<u64> = if synced {
        lyric_lines
            .iter()
            .filter(|(t, _)| t.is_finite() && *t >= 0.0)
            .map(|(t, _)| (t * 1000.0).round() as u64)
            .collect()
    } else {
        Vec::new()
    };

    if let Some(peak) = heatmap.and_then(|h| peak_ms(h, duration_ms)) {
        return Some(BestPartStart {
            start_secs: snap(peak, &line_starts) as f64 / 1000.0,
            source: BestPartSource::Heatmap,
        });
    }

    if synced {
        if let Some(chorus) = chorus_ms(lyric_lines, duration_ms) {
            return Some(BestPartStart {
                start_secs: snap(chorus, &line_starts) as f64 / 1000.0,
                source: BestPartSource::Lyrics,
            });
        }
    }

    None
}

/// Start of the strongest bump above the decaying trend in `heat`, in milliseconds.
fn peak_ms(heat: &Heatmap, duration_ms: u64) -> Option<u64> {
    let n = heat.intensity.len();
    let seg = heat.segment_ms;
    if seg == 0 || n < MIN_MARKERS {
        return None;
    }
    let duration = if duration_ms > 0 {
        duration_ms
    } else {
        seg.saturating_mul(n as u64)
    };
    if duration < MIN_SONG_MS {
        return None;
    }

    let half = ((SMOOTH_HALF_MS / seg as f64).round() as usize).max(1);
    let smooth: Vec<f32> = (0..n)
        .map(|i| {
            let from = i.saturating_sub(half);
            let to = (i + half).min(n - 1);
            let sum: f32 = heat.intensity[from..=to].iter().sum();
            sum / (to - from + 1) as f32
        })
        .collect();

    let wide = ((TREND_HALF_MS / seg as f64).round() as usize).max(3);
    let mut window = Vec::with_capacity(wide * 2 + 1);
    let trend: Vec<f32> = (0..n)
        .map(|i| {
            // Skip index 0: its intensity reflects everyone starting the track.
            let from = i.saturating_sub(wide).max(1).min(n - 1);
            let to = (i + wide).min(n - 1).max(from);
            window.clear();
            window.extend_from_slice(&smooth[from..=to]);
            window.sort_by(f32::total_cmp);
            window[window.len() / 2]
        })
        .collect();

    let rise = |i: usize| smooth[i] / trend[i].max(TREND_FLOOR) - 1.0;

    let head = SKIP_HEAD_MS.max(seg.saturating_mul(2));
    let tail_limit = duration - SKIP_TAIL_MS;
    let first_cand = (0..n).find(|&i| (i as u64).saturating_mul(seg) >= head)?;
    let last_cand = (0..n).rfind(|&i| (i as u64).saturating_mul(seg) <= tail_limit)?;
    if first_cand > last_cand {
        return None;
    }

    let mut peak = first_cand;
    let mut best_rise = rise(peak);
    for i in (first_cand + 1)..=last_cand {
        let r = rise(i);
        if r > best_rise {
            best_rise = r;
            peak = i;
        }
    }
    if best_rise < MIN_RISE || smooth[peak] - trend[peak] < MIN_LIFT {
        return None;
    }

    // Walk back from the peak to where the heat starts rising towards it: half the peak's rise.
    let floor = best_rise * 0.5;
    let mut start = peak;
    while start > first_cand && rise(start - 1) >= floor {
        start -= 1;
    }
    // The smoothed curve climbs gradually; the unsmoothed curve marks the actual jump.
    let jump = (start..=peak)
        .find(|&i| heat.intensity[i] / trend[i].max(TREND_FLOOR) - 1.0 >= floor)
        .unwrap_or(start);
    Some((jump as u64).saturating_mul(seg))
}

/// Earliest occurrence of the most repeated chorus block in synced `lines`, in milliseconds.
fn chorus_ms(lines: &[(f64, &str)], duration_ms: u64) -> Option<u64> {
    if duration_ms > 0 && duration_ms < MIN_SONG_MS {
        return None;
    }
    let timed: Vec<(u64, &str)> = lines
        .iter()
        .filter(|(t, text)| t.is_finite() && *t >= 0.0 && !text.trim().is_empty())
        .map(|(t, text)| ((t * 1000.0).round() as u64, *text))
        .collect();
    if timed.len() < 4 {
        return None;
    }
    let keys: Vec<String> = timed.iter().map(|(_, text)| normalize(text)).collect();
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for key in &keys {
        if key.chars().count() >= 4 {
            *counts.entry(key.as_str()).or_insert(0) += 1;
        }
    }
    let most = counts.values().copied().max()?;
    if most < 2 {
        return None;
    }
    let limit = if duration_ms > 0 {
        duration_ms - SKIP_TAIL_MS
    } else {
        u64::MAX
    };
    let first = (0..keys.len()).find(|&i| {
        counts.get(keys[i].as_str()) == Some(&most)
            && timed[i].0 >= SKIP_HEAD_MS
            && timed[i].0 <= limit
    })?;
    // Walk back over lines that repeat about as often so the jump lands on the chorus's first line
    // rather than a hook line mid-chorus.
    let mut start = first;
    while start > 0 {
        let count = counts.get(keys[start - 1].as_str()).copied().unwrap_or(0);
        if count < 2 || count < most - 1 {
            break;
        }
        if timed[start - 1].0 < SKIP_HEAD_MS || first - start >= 4 {
            break;
        }
        start -= 1;
    }
    Some(timed[start].0)
}

/// Pulls `target_ms` back to a nearby lyric line start (preferring lines just before it) with a
/// 250 ms pre-roll, or 1 s before `target_ms` when no line is nearby.
fn snap(target_ms: u64, line_starts: &[u64]) -> u64 {
    let lo = target_ms.saturating_sub(4_000);
    let hi = target_ms.saturating_add(1_500);
    if let Some(&line) = line_starts
        .iter()
        .filter(|&&t| t >= lo && t <= hi)
        .min_by_key(|&&t| t.abs_diff(target_ms) + if t > target_ms { 1_500 } else { 0 })
    {
        return line.saturating_sub(250);
    }
    target_ms.saturating_sub(1_000)
}

fn normalize(text: &str) -> String {
    text.chars()
        .flat_map(char::to_lowercase)
        .filter(|c| c.is_alphanumeric())
        .collect()
}

fn find_heatmap_entity(value: &Value) -> Option<&Value> {
    match value {
        Value::Object(map) => {
            if let Some(entity) = map.get("macroMarkersListEntity") {
                if entity
                    .pointer("/markersList/markerType")
                    .and_then(Value::as_str)
                    == Some("MARKER_TYPE_HEATMAP")
                {
                    return Some(entity);
                }
            }
            map.values().find_map(find_heatmap_entity)
        }
        Value::Array(items) => items.iter().find_map(find_heatmap_entity),
        _ => None,
    }
}

fn json_u64(v: &Value) -> Option<u64> {
    v.as_u64()
        .or_else(|| v.as_i64().and_then(|n| u64::try_from(n).ok()))
        .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
}

fn json_f32(v: &Value) -> Option<f32> {
    v.as_f64()
        .map(|n| n as f32)
        .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
        .filter(|n| n.is_finite())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const SEGMENT_MS: u64 = 2_400;

    fn decaying_heatmap(bump: Option<std::ops::RangeInclusive<usize>>) -> Heatmap {
        let intensity = (0..100)
            .map(|i| {
                let base = if i == 0 { 1.0 } else { 0.6 - 0.003 * i as f32 };
                let boost = if bump.as_ref().is_some_and(|r| r.contains(&i)) {
                    0.25
                } else {
                    0.0
                };
                (base + boost).clamp(0.0, 1.0)
            })
            .collect();
        Heatmap {
            segment_ms: SEGMENT_MS,
            intensity,
        }
    }

    fn next_response(markers: &[f32], marker_type: &str) -> Value {
        let items: Vec<Value> = markers
            .iter()
            .enumerate()
            .map(|(i, heat)| {
                json!({
                    "startMillis": (i as u64 * SEGMENT_MS).to_string(),
                    "durationMillis": SEGMENT_MS.to_string(),
                    "intensityScoreNormalized": heat,
                })
            })
            .collect();
        json!({
            "frameworkUpdates": {
                "entityBatchUpdate": {
                    "mutations": [
                        // Chapters share `macroMarkersListEntity` and must be skipped.
                        {
                            "payload": {
                                "macroMarkersListEntity": {
                                    "markersList": {
                                        "markerType": "MARKER_TYPE_CHAPTERS",
                                        "markers": []
                                    }
                                }
                            }
                        },
                        {
                            "payload": {
                                "macroMarkersListEntity": {
                                    "markersList": {
                                        "markerType": marker_type,
                                        "markers": items
                                    }
                                }
                            }
                        }
                    ]
                }
            }
        })
    }

    fn sample_lyrics() -> Vec<(f64, &'static str)> {
        vec![
            (10.0, "Woke up early in the morning"),
            (14.0, "Coffee on the window sill"),
            (18.0, "Every road is getting longer"),
            (22.0, ""),
            (30.0, "Hold on to me"),
            (34.0, "Never let go"),
            (50.0, "Streetlights humming out of tune"),
            (54.0, "Somebody singing on the bus"),
            (70.0, "Hold on to me"),
            (74.0, "Never let go"),
            (110.0, "Hold on, to me!"),
            (114.0, "Never let go"),
        ]
    }

    #[test]
    fn parses_macro_markers_list_entity_heatmap() {
        let heat = decaying_heatmap(Some(40..=50));
        let parsed = parse_heatmap(&next_response(&heat.intensity, "MARKER_TYPE_HEATMAP"))
            .expect("heatmap should parse");
        assert_eq!(parsed.segment_ms, SEGMENT_MS);
        assert_eq!(parsed.intensity.len(), 100);
        assert_eq!(parsed.intensity[0], 1.0);
    }

    #[test]
    fn rejects_missing_non_heatmap_or_short_markers() {
        let heat = decaying_heatmap(None);
        assert!(parse_heatmap(&next_response(&heat.intensity, "MARKER_TYPE_CHAPTERS")).is_none());
        assert!(parse_heatmap(&json!({"contents": "nothing"})).is_none());
        assert!(parse_heatmap(&next_response(&[0.5; 6], "MARKER_TYPE_HEATMAP")).is_none());
    }

    #[test]
    fn peak_skips_opening_and_finds_chorus_bump() {
        let heat = decaying_heatmap(Some(40..=50));
        let best = find_best_part(Some(&heat), &[], 240.0).expect("peak should be detected");
        assert_eq!(best.source, BestPartSource::Heatmap);
        // Climb starts around segment 38..41, minus 1s snap without lyrics.
        let low = (38 * SEGMENT_MS - 1_000) as f64 / 1000.0;
        let high = (41 * SEGMENT_MS - 1_000) as f64 / 1000.0;
        assert!(
            (low..=high).contains(&best.start_secs),
            "unexpected start {}s (expected {low}..={high})",
            best.start_secs
        );
    }

    #[test]
    fn flat_curve_and_tail_bump_return_none_without_lyrics() {
        let flat = Heatmap {
            segment_ms: SEGMENT_MS,
            intensity: vec![0.4; 100],
        };
        assert!(find_best_part(Some(&flat), &[], 240.0).is_none());

        // Segments 97..=99 fall in the final 7.2 seconds, inside SKIP_TAIL_MS.
        let tail_only = decaying_heatmap(Some(97..=99));
        assert!(find_best_part(Some(&tail_only), &[], 240.0).is_none());
    }

    #[test]
    fn detects_repeated_chorus_from_synced_lyrics_and_walks_back_block() {
        let lyrics = sample_lyrics();
        let best = find_best_part(None, &lyrics, 180.0).expect("chorus should be detected");
        assert_eq!(best.source, BestPartSource::Lyrics);
        // Snapped to the 30.0s line minus 250ms pre-roll.
        assert!((best.start_secs - 29.75).abs() < 1e-6);

        // Flat heatmap still falls back to synced-lyrics chorus.
        let flat = Heatmap {
            segment_ms: SEGMENT_MS,
            intensity: vec![0.4; 100],
        };
        let from_flat = find_best_part(Some(&flat), &lyrics, 240.0).expect("chorus fallback");
        assert_eq!(from_flat.source, BestPartSource::Lyrics);

        // When a chorus starts with a line that repeats twice before a hook line repeating three
        // times, walk back to the start of the chorus block.
        let block_lyrics = vec![
            (10.0, "Opening verse line one"),
            (14.0, "Opening verse line two"),
            (30.0, "First chorus line"),
            (34.0, "Catchy hook line"),
            (60.0, "Second verse line one"),
            (90.0, "First chorus line"),
            (94.0, "Catchy hook line"),
            (130.0, "Catchy hook line"),
        ];
        let block_best =
            find_best_part(None, &block_lyrics, 180.0).expect("chorus block should walk back");
        assert_eq!(block_best.source, BestPartSource::Lyrics);
        assert!((block_best.start_secs - 29.75).abs() < 1e-6);
    }

    #[test]
    fn unsynced_or_unrepeated_lyrics_return_none() {
        let verses = vec![
            (10.0, "Woke up early in the morning"),
            (14.0, "Coffee on the window sill"),
            (18.0, "Every road is getting longer"),
            (50.0, "Streetlights humming out of tune"),
            (54.0, "Somebody singing on the bus"),
        ];
        assert!(find_best_part(None, &verses, 180.0).is_none());

        // Plain lyrics have 0.0 timestamps on every line and must never trigger.
        let plain = vec![
            (0.0, "Hold on to me"),
            (0.0, "Never let go"),
            (0.0, "Hold on to me"),
            (0.0, "Never let go"),
        ];
        assert!(find_best_part(None, &plain, 180.0).is_none());
    }

    #[test]
    fn heatmap_peak_snaps_to_nearest_preceding_synced_lyric() {
        let heat = decaying_heatmap(Some(40..=50));
        // Unsnapped peak sits around segments 39..40 (~93.6s..96s); place a lyric right before.
        let unsnapped = find_best_part(Some(&heat), &[], 240.0).unwrap().start_secs + 1.0;
        let before = unsnapped - 0.8;
        let after = unsnapped + 0.5;
        let lyrics = vec![
            (10.0, "Verse line one"),
            (15.0, "Verse line two"),
            (before, "Chorus starts here"),
            (after, "Second chorus line"),
        ];
        let snapped = find_best_part(Some(&heat), &lyrics, 240.0).unwrap();
        assert_eq!(snapped.source, BestPartSource::Heatmap);
        // Should snap to `before` (- 0.25s) rather than `after`, even though `after` is closer.
        assert!((snapped.start_secs - (before - 0.25)).abs() < 0.01);
    }

    #[test]
    fn short_track_under_60_seconds_returns_none() {
        let heat = decaying_heatmap(Some(40..=50));
        let lyrics = sample_lyrics();
        assert!(find_best_part(Some(&heat), &lyrics, 59.5).is_none());
        assert!(find_best_part(None, &lyrics, 45.0).is_none());

        // Unknown duration (0.0) with a < 60s heatmap also returns None.
        let short_heat = Heatmap {
            segment_ms: 500,
            intensity: vec![0.3; 100],
        };
        assert!(find_best_part(Some(&short_heat), &[], 0.0).is_none());
    }
}
