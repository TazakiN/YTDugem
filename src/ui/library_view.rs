//! Filter and sort for the Local music, History and local playlist lists (a YTDugem addition).
use super::*;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum SortKey {
    /// The list's own order: import or add order, or most recently played first for History.
    #[default]
    Default,
    /// The stored order reversed: the last added first.
    Recent,
    Title,
    Artist,
    Duration,
}

/// What a list is filtered and sorted by; kept per list in egui's memory for the session.
#[derive(Clone, Default)]
struct ListView {
    query: String,
    sort: SortKey,
}

/// Cached filtered/sorted result for a list view so repeated passes in the same or subsequent
/// frames (e.g. `as_shown`, `filtered_track_list`, and Liquid Glass's twin pass) do not re-sort.
#[derive(Clone)]
struct ListCache {
    fingerprint: u64,
    query: String,
    sort: SortKey,
    tracks: Arc<Vec<Track>>,
}

fn tracks_fingerprint(tracks: &[Track]) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    tracks.len().hash(&mut h);
    for t in tracks {
        t.id.hash(&mut h);
        t.source.hash(&mut h);
        t.title.hash(&mut h);
        t.artist.hash(&mut h);
        t.album.hash(&mut h);
        t.duration.to_bits().hash(&mut h);
    }
    h.finish()
}

fn matches_words(track: &Track, words: &[String]) -> bool {
    if words.is_empty() {
        return true;
    }
    let haystack = format!("{}\n{}\n{}", track.title, track.artist, track.album).to_lowercase();
    words.iter().all(|word| haystack.contains(word.as_str()))
}

/// The tracks that match `query`, in `sort` order. Sorting is stable, so equal entries keep
/// the list's own order; unknown durations sort last.
pub(super) fn filter_sort(tracks: &[Track], query: &str, sort: SortKey) -> Vec<Track> {
    let words: Vec<String> = query
        .trim()
        .to_lowercase()
        .split_whitespace()
        .map(str::to_owned)
        .collect();
    let mut out: Vec<Track> = if words.is_empty() {
        tracks.to_vec()
    } else {
        tracks
            .iter()
            .filter(|t| matches_words(t, &words))
            .cloned()
            .collect()
    };
    let fold = |s: &str| s.to_lowercase();
    match sort {
        SortKey::Default => {}
        SortKey::Recent => out.reverse(),
        SortKey::Title => out.sort_by_cached_key(|t| fold(&t.title)),
        SortKey::Artist => out.sort_by_cached_key(|t| (fold(&t.artist), fold(&t.title))),
        SortKey::Duration => out.sort_by(|a, b| {
            let key =
                |t: &Track| (t.duration.is_finite() && t.duration > 0.0).then_some(t.duration);
            match (key(a), key(b)) {
                (Some(x), Some(y)) => x.total_cmp(&y),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => std::cmp::Ordering::Equal,
            }
        }),
    }
    out
}

fn list_view_id(origin: &str) -> egui::Id {
    egui::Id::unique(("list-view", origin))
}

fn list_cache_id(origin: &str) -> egui::Id {
    egui::Id::unique(("list-cache", origin))
}

fn cached_filter_sort(
    ctx: &egui::Context,
    tracks: &[Track],
    origin: &str,
    query: &str,
    sort: SortKey,
) -> Arc<Vec<Track>> {
    let fingerprint = tracks_fingerprint(tracks);
    let cache_id = list_cache_id(origin);
    if let Some(cached) = ctx.data(|d| d.get_temp::<ListCache>(cache_id)) {
        if cached.fingerprint == fingerprint && cached.query == query && cached.sort == sort {
            return cached.tracks;
        }
    }
    let result = Arc::new(filter_sort(tracks, query, sort));
    ctx.data_mut(|d| {
        d.insert_temp(
            cache_id,
            ListCache {
                fingerprint,
                query: query.to_owned(),
                sort,
                tracks: Arc::clone(&result),
            },
        );
    });
    result
}

/// `tracks` as the list named `origin` shows them, with its filter and sort, so Play, Shuffle
/// and Ctrl+Enter act on what is on screen.
pub(super) fn as_shown(ctx: &egui::Context, tracks: &[Track], origin: &str) -> Vec<Track> {
    let view: ListView = ctx
        .data(|d| d.get_temp(list_view_id(origin)))
        .unwrap_or_default();
    (*cached_filter_sort(ctx, tracks, origin, &view.query, view.sort)).clone()
}

impl YTDugem {
    /// A filter box and sort menu over `tracks`, then the matching rows. `recent_first` lists
    /// (History) are already newest first, so they offer no "Recently added" order.
    pub(super) fn filtered_track_list(
        &mut self,
        ui: &mut egui::Ui,
        tracks: &[Track],
        origin: &str,
        header: bool,
        recent_first: bool,
    ) {
        if tracks.is_empty() {
            self.track_list_with(ui, Vec::new(), origin, header, 0);
            return;
        }
        let id = list_view_id(origin);
        let mut view: ListView = ui.data(|d| d.get_temp(id)).unwrap_or_default();
        let default_label = if recent_first {
            "Recently played"
        } else {
            "Order added"
        };
        let label = |sort: SortKey| match sort {
            SortKey::Default => default_label,
            SortKey::Recent => "Recently added",
            SortKey::Title => "Title",
            SortKey::Artist => "Artist",
            SortKey::Duration => "Duration",
        };
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut view.query)
                    .margin(TEXT_MARGIN)
                    .desired_width(320.0)
                    .hint_text("Filter by title, artist or album")
                    .id(id.with("query")),
            );
            if !view.query.is_empty()
                && widgets::button(ui, Icon::Close, 28.0, false, "Clear filter").clicked()
            {
                view.query.clear();
            }
            ui.add_space(8.0);
            let sort_label = ui.label(RichText::new("Sort").color(MUTED));
            egui::ComboBox::from_id_salt(id.with("sort"))
                .selected_text(label(view.sort))
                .show_ui(ui, |ui| {
                    for sort in [
                        SortKey::Default,
                        SortKey::Recent,
                        SortKey::Title,
                        SortKey::Artist,
                        SortKey::Duration,
                    ] {
                        if sort == SortKey::Recent && recent_first {
                            continue;
                        }
                        ui.selectable_value(&mut view.sort, sort, label(sort));
                    }
                })
                .response
                .labelled_by(sort_label.id);
        });
        ui.add_space(10.0);
        let shown = cached_filter_sort(ui.ctx(), tracks, origin, &view.query, view.sort);
        let empty = shown.is_empty();
        ui.data_mut(|d| d.insert_temp(id, view));
        if empty {
            ui.add_space(20.0);
            ui.label(RichText::new("No songs match the filter").color(MUTED));
            return;
        }
        self.track_list_with(ui, (*shown).clone(), origin, header, 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(title: &str, artist: &str, album: &str, duration: f64) -> Track {
        Track {
            id: title.into(),
            title: title.into(),
            artist: artist.into(),
            album: album.into(),
            duration,
            ..Default::default()
        }
    }

    fn titles(tracks: &[Track]) -> Vec<&str> {
        tracks.iter().map(|t| t.title.as_str()).collect()
    }

    #[test]
    fn filter_is_case_insensitive_over_title_artist_and_album() {
        let list = [
            track("Blue Monday", "New Order", "Power", 448.0),
            track("Song 2", "Blur", "Blur", 122.0),
            track("Hey", "Pixies", "Doolittle", 0.0),
        ];
        let filter = |q: &str| filter_sort(&list, q, SortKey::Default);
        assert_eq!(filter("").len(), 3);
        assert_eq!(titles(&filter("BLU")), ["Blue Monday", "Song 2"]);
        assert_eq!(titles(&filter("doolittle")), ["Hey"]);
        assert_eq!(titles(&filter("new power")), ["Blue Monday"]);
        assert!(filter("nothing").is_empty());
    }

    #[test]
    fn sorts_by_title_artist_duration_and_recent() {
        let list = [
            track("b", "Zed", "", 200.0),
            track("A", "zed", "", 0.0),
            track("c", "Abe", "", 100.0),
        ];
        let sort = |s: SortKey| filter_sort(&list, "", s);
        assert_eq!(titles(&sort(SortKey::Default)), ["b", "A", "c"]);
        assert_eq!(titles(&sort(SortKey::Recent)), ["c", "A", "b"]);
        assert_eq!(titles(&sort(SortKey::Title)), ["A", "b", "c"]);
        assert_eq!(titles(&sort(SortKey::Artist)), ["c", "A", "b"]);
        assert_eq!(titles(&sort(SortKey::Duration)), ["c", "b", "A"]);
    }

    #[test]
    fn cached_filter_sort_reuses_result_and_invalidates_on_change() {
        let ctx = egui::Context::default();
        let list = [track("b", "Zed", "", 200.0), track("A", "Abe", "", 100.0)];
        let first = cached_filter_sort(&ctx, &list, "Local music", "", SortKey::Title);
        let second = cached_filter_sort(&ctx, &list, "Local music", "", SortKey::Title);
        assert!(Arc::ptr_eq(&first, &second), "identical inputs hit cache");
        assert_eq!(titles(&first), ["A", "b"]);

        let filtered = cached_filter_sort(&ctx, &list, "Local music", "zed", SortKey::Title);
        assert!(!Arc::ptr_eq(&first, &filtered));
        assert_eq!(titles(&filtered), ["b"]);

        let updated = [track("c", "Mid", "", 150.0)];
        let after_edit = cached_filter_sort(&ctx, &updated, "Local music", "", SortKey::Title);
        assert_eq!(titles(&after_edit), ["c"]);
    }
}
