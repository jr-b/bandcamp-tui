//! Contract tests against the real Bandcamp API, run by a plain `cargo test`.
//!
//! Bandcamp's API is undocumented and changes without notice (in 2026-11 `discover_web` went
//! from `snake_case` to `camelCase` keys, which broke every installed build). These tests make
//! that kind of change show up as a failing test instead of a user's "Couldn't load Discover".
//!
//! A failure here means **Bandcamp changed, not that the sandbox is broken**: fix the wire
//! structs, then refresh the fixtures in `tests/fixtures`.
//!
//! Two kinds of breakage are caught:
//! - the response no longer decodes (renamed/removed/retyped required field, error envelope,
//!   4xx), which fails with `BANDCAMP API CHANGED`;
//! - an *optional* field was renamed, so it still decodes but is now always `None`. The
//!   `expect_seen` checks look for at least one populated value in a full page of results.
//!
//! Without network (or when Bandcamp answers 5xx) the tests print a notice and pass, so offline
//! development and flaky CI don't turn red. Set `BANDCAMP_CONTRACT_STRICT=1` to fail instead.

use std::io::Write as _;

use bandcamp_tui::bandcamp::{
    Album, BandcampClient, DiscoverItem, DiscoverQuery, Error, SearchResult, Slice,
};

/// `Some` when the call worked. Skips (`None`) when Bandcamp can't be reached; panics when
/// Bandcamp answered but not the way the app expects.
fn reach<T>(what: &str, result: Result<T, Error>) -> Option<T> {
    let strict = std::env::var_os("BANDCAMP_CONTRACT_STRICT").is_some();
    match result {
        Ok(value) => Some(value),
        Err(e @ Error::Request { .. }) => unreachable_or_panic(what, &e, strict),
        Err(e @ Error::Status { status, .. }) if status.is_server_error() => {
            unreachable_or_panic(what, &e, strict)
        }
        Err(e) => panic!(
            "BANDCAMP API CHANGED: {what}: {}\n\
             Debug: {e:?}\n\
             Adapt the wire structs in src/bandcamp/ and refresh tests/fixtures.",
            bandcamp_tui::format::error_chain(&e),
        ),
    }
}

fn unreachable_or_panic<T>(what: &str, e: &Error, strict: bool) -> Option<T> {
    let msg = format!(
        "{what}: Bandcamp unreachable ({}); contract not checked",
        bandcamp_tui::format::error_chain(e)
    );
    assert!(!strict, "{msg}");
    // Not `eprintln!`: whether clippy's `print_stderr` fires in a test helper depends on the
    // toolchain, which would make an `#[expect]` unfulfilled on some of them.
    drop(writeln!(std::io::stderr(), "SKIPPED: {msg}"));
    None
}

/// Fails when no item has the field populated: it was most likely renamed upstream.
fn expect_seen(
    what: &str,
    field: &str,
    items: &[DiscoverItem],
    seen: impl Fn(&DiscoverItem) -> bool,
) {
    assert!(
        items.iter().any(seen),
        "BANDCAMP API CHANGED: {what}: none of {} items has `{field}`; the key was probably \
         renamed or removed (it is optional, so decoding hides this)",
        items.len(),
    );
}

#[tokio::test]
async fn discover_keeps_its_shape_for_every_slice() {
    let client = BandcampClient::new().unwrap();
    for slice in [Slice::Top, Slice::New, Slice::Random] {
        for tags in [vec![], vec!["jazz".to_owned()]] {
            let what = format!("discover_web slice={slice:?} tags={tags:?}");
            let query = DiscoverQuery {
                tags,
                slice,
                ..DiscoverQuery::default()
            };
            let Some(page) = reach(&what, client.discover(&query, None).await) else {
                return;
            };
            assert!(
                !page.items.is_empty(),
                "BANDCAMP API CHANGED: {what}: no items"
            );
            assert!(
                page.total > 0,
                "BANDCAMP API CHANGED: {what}: `resultCount` is 0"
            );
            assert!(
                page.next_cursor.is_some(),
                "BANDCAMP API CHANGED: {what}: no `cursor` for the next page"
            );

            let items = &page.items;
            expect_seen(&what, "price", items, |i| i.price.is_some());
            expect_seen(&what, "trackCount", items, |i| i.track_count.is_some());
            expect_seen(&what, "duration", items, |i| i.duration.is_some());
            expect_seen(&what, "releaseDate", items, |i| i.release_date.is_some());
            expect_seen(&what, "primaryImage", items, |i| i.art_id.is_some());
            expect_seen(&what, "bandLocation", items, |i| i.band_location.is_some());
            expect_seen(&what, "albumArtist", items, |i| i.artist != i.band_name);
        }
    }
}

#[tokio::test]
async fn album_details_keep_their_shape() {
    let client = BandcampClient::new().unwrap();
    let query = DiscoverQuery::default();
    let Some(page) = reach("discover_web", client.discover(&query, None).await) else {
        return;
    };

    let mut albums: Vec<Album> = Vec::new();
    for item in page.items.iter().filter(|i| !i.is_preorder).take(10) {
        let what = format!("tralbum_details {}", item.url);
        let Some(album) = reach(&what, client.album(item.band_id, item.id, item.kind).await) else {
            return;
        };
        assert_eq!(album.id, item.id, "{what}: id changed");
        assert!(
            !album.tracks.is_empty(),
            "BANDCAMP API CHANGED: {what}: no tracks"
        );
        albums.push(album);
    }

    let seen = |what: &str, ok: bool| {
        assert!(
            ok,
            "BANDCAMP API CHANGED: tralbum_details: none of {} best-sellers has {what}; the key \
             was probably renamed or removed",
            albums.len()
        );
    };
    seen(
        "a stream URL",
        albums.iter().any(Album::has_playable_tracks),
    );
    seen(
        "a track number",
        albums
            .iter()
            .flat_map(|a| &a.tracks)
            .any(|t| t.number.is_some()),
    );
    seen(
        "a track duration",
        albums
            .iter()
            .flat_map(|a| &a.tracks)
            .any(|t| !t.duration.is_zero()),
    );
    seen("tags", albums.iter().any(|a| !a.tags.is_empty()));
    seen(
        "a release date",
        albums.iter().any(|a| a.release_date.is_some()),
    );
    seen("cover art", albums.iter().any(|a| a.art_id.is_some()));
    seen("an `about` text", albums.iter().any(|a| a.about.is_some()));
}

#[tokio::test]
async fn search_and_artist_keep_their_shape() {
    let client = BandcampClient::new().unwrap();
    let Some(results) = reach("search", client.search("aphex twin").await) else {
        return;
    };
    let artist = results
        .iter()
        .find_map(|r| match r {
            SearchResult::Artist(a) => Some(a),
            SearchResult::Release(_) => None,
        })
        .expect("BANDCAMP API CHANGED: search: no artist in the results for `aphex twin`");
    assert!(
        results
            .iter()
            .any(|r| matches!(r, SearchResult::Release(_))),
        "BANDCAMP API CHANGED: search: no release in the results for `aphex twin`"
    );

    let Some(page) = reach("band_details", client.artist(artist.band_id).await) else {
        return;
    };
    assert!(
        !page.releases.is_empty(),
        "BANDCAMP API CHANGED: band_details: no releases for {}",
        artist.name
    );
}
