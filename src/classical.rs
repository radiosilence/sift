//! Credits for classical releases, from MusicBrainz's relationships rather
//! than its artist credits.
//!
//! MusicBrainz credits a classical release as its sleeve does: "Dvořák;
//! Royal Philharmonic Orchestra, Antal Doráti", with each track credited to
//! the composer alone, and the composer often by a short name ("Dvořák").
//! Written as they stand, every recording of a composer's work files under
//! its own album artist, and no track names who plays it. So a classical
//! release is credited by its relationships instead: the album to its
//! composers, by their own names, and each track to the performers of its
//! recording, soloists first, then ensembles, then the conductor.
//!
//! A release is classical when its recordings are performances of works with
//! composers, and either the release's credit names a composer who does not
//! perform on it beside someone who is not a composer, or MusicBrainz's
//! genres for it, by more than a stray vote, are classical ones. Songs have
//! works too, but their writers perform them, are credited alone, or are not
//! credited on the release, so popular music is left alone.

use crate::musicbrainz::{Artist, Recording, Relation, Release, voted};

/// Genres that mark a release as classical however it is credited.
const GENRES: &[&str] = &[
    "classical",
    "modern classical",
    "contemporary classical",
    "baroque",
    "opera",
    "chamber music",
];

/// How a classical release is credited.
#[derive(Debug, Clone, PartialEq)]
pub struct Credits {
    /// The composer the release's credit names first; where it names none,
    /// the composer of every track, if they share one; otherwise the
    /// release's own credit.
    pub album_artist: String,
    /// Every composer on the release, those credited first, or the
    /// release's credited artists where `album_artist` is its credit.
    pub album_artists: Vec<Artist>,
    /// One for each of [`Release::tracks`], in order.
    pub tracks: Vec<TrackCredits>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TrackCredits {
    /// The performers' names joined: "Heinrich Schiff, Koninklijk
    /// Concertgebouworkest, Sir Colin Davis".
    pub artist: String,
    pub artists: Vec<Artist>,
    pub composers: Vec<String>,
    pub conductors: Vec<String>,
}

/// The release's classical credits, or `None` when it is not classical.
/// A compilation credited to Various Artists is left to its own credits.
pub fn credits(release: &Release) -> Option<Credits> {
    if release.is_compilation() {
        return None;
    }
    let recordings: Vec<&Recording> = release.tracks().map(|(_, t)| &t.recording).collect();
    let composers: Vec<Vec<&Artist>> = recordings.iter().map(|r| composers(r)).collect();
    let all = unique(composers.iter().flatten().copied());
    if all.is_empty() {
        return None;
    }
    let is_composer = |a: &Artist| all.iter().any(|c| c.id == a.id);
    let performers: Vec<Vec<&Artist>> = recordings.iter().map(|r| performers(r)).collect();
    let performs = |a: &Artist| performers.iter().flatten().any(|p| p.id == a.id);
    let credited: Vec<&Artist> = release.artist_credit.iter().map(|c| &c.artist).collect();
    // The sleeve names the composer beside the performers. A songwriter
    // credited alone is not that, however their band's recordings are
    // related: session players count only when the release credits them.
    let by_credit = credited.iter().any(|a| is_composer(a) && !performs(a))
        && credited.iter().any(|a| !is_composer(a));
    let by_genre = [
        Some(release.genres.as_slice()),
        release.release_group.as_ref().map(|g| g.genres.as_slice()),
    ]
    .into_iter()
    .flatten()
    .flat_map(voted)
    .any(|g| GENRES.contains(&g.name.to_lowercase().as_str()));
    if !by_credit && !by_genre {
        return None;
    }

    let credited_composers: Vec<&Artist> = credited
        .iter()
        .copied()
        .filter(|a| is_composer(a))
        .collect();
    // A release whose credit names no composer is filed under one only
    // when every track is that composer's: a recital of several keeps the
    // release's own credit.
    let sole = all.len() == 1 && composers.iter().all(|c| !c.is_empty());
    let (album_artist, album_artists): (String, Vec<Artist>) =
        if !credited_composers.is_empty() || sole {
            let album_artists: Vec<Artist> =
                unique(credited_composers.into_iter().chain(all.iter().copied()))
                    .into_iter()
                    .map(plain)
                    .collect();
            (album_artists[0].name.clone(), album_artists)
        } else {
            (
                release.artist(),
                credited.iter().copied().map(plain).collect(),
            )
        };
    let others = unique(credited.iter().copied().filter(|a| !is_composer(a)));
    let tracks = performers
        .iter()
        .zip(&composers)
        .zip(&recordings)
        .map(|((performers, composers), recording)| {
            let artists: Vec<Artist> = if !performers.is_empty() {
                performers.iter().copied().map(plain).collect()
            } else if !others.is_empty() {
                others.iter().copied().map(plain).collect()
            } else if !composers.is_empty() {
                composers.iter().copied().map(plain).collect()
            } else {
                album_artists.iter().take(1).cloned().collect()
            };
            TrackCredits {
                artist: artists
                    .iter()
                    .map(|a| a.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", "),
                artists,
                composers: composers.iter().map(|a| a.name.clone()).collect(),
                conductors: unique(
                    recording
                        .relations
                        .iter()
                        .filter(|r| r.kind == "conductor")
                        .filter_map(|r| r.artist.as_ref()),
                )
                .into_iter()
                .map(|a| a.name.clone())
                .collect(),
            }
        })
        .collect();
    Some(Credits {
        album_artist,
        album_artists,
        tracks,
    })
}

/// The composers of the works `recording` performs.
fn composers(recording: &Recording) -> Vec<&Artist> {
    unique(
        recording
            .relations
            .iter()
            .filter(|r| r.kind == "performance")
            .filter_map(|r| r.work.as_ref())
            .flat_map(|w| &w.relations)
            .filter(|r| r.kind == "composer")
            .filter_map(|r| r.artist.as_ref()),
    )
}

/// Who performs `recording`: soloists, then orchestras, ensembles and
/// choirs, then the conductor, each once, at the first place they earn.
fn performers(recording: &Recording) -> Vec<&Artist> {
    let mut ranked: Vec<(u8, &Artist)> = recording
        .relations
        .iter()
        .filter_map(|r| Some((rank(r)?, r.artist.as_ref()?)))
        .collect();
    ranked.sort_by_key(|(rank, _)| *rank);
    unique(ranked.into_iter().map(|(_, a)| a))
}

fn rank(r: &Relation) -> Option<u8> {
    let group = || {
        r.artist
            .as_ref()
            .and_then(|a| a.kind.as_deref())
            .is_some_and(|k| matches!(k, "Orchestra" | "Choir" | "Group"))
            || r.attributes.iter().any(|a| a == "choir vocals")
    };
    match r.kind.as_str() {
        "performing orchestra" => Some(1),
        "performer" | "instrument" | "vocal" => Some(if group() { 1 } else { 0 }),
        "conductor" => Some(2),
        _ => None,
    }
}

fn unique<'a>(artists: impl Iterator<Item = &'a Artist>) -> Vec<&'a Artist> {
    let mut out: Vec<&Artist> = Vec::new();
    for a in artists {
        if !out.iter().any(|o| o.id == a.id) {
            out.push(a);
        }
    }
    out
}

/// The artist's id and own name, without the type a relationship carries.
fn plain(a: &Artist) -> Artist {
    Artist {
        id: a.id.clone(),
        name: a.name.clone(),
        kind: None,
        genres: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(credit: &[(&str, &str)], rels: serde_json::Value) -> Release {
        let credit: Vec<_> = credit
            .iter()
            .map(|(id, name)| serde_json::json!({"name": name, "joinphrase": "", "artist": {"id": id, "name": name}}))
            .collect();
        serde_json::from_value(serde_json::json!({
            "id": "r", "title": "x", "artist-credit": credit,
            "media": [{"position": 1, "tracks": [
                {"id": "t", "position": 1, "title": "Song", "recording": {"id": "rec", "relations": rels}}
            ]}]
        }))
        .unwrap()
    }

    fn work(composer: (&str, &str)) -> serde_json::Value {
        serde_json::json!({"type": "performance", "target-type": "work", "work": {"id": "w", "title": "Song",
            "relations": [{"type": "composer", "target-type": "artist", "artist": {"id": composer.0, "name": composer.1}}]}})
    }

    fn rel(kind: &str, artist: (&str, &str)) -> serde_json::Value {
        serde_json::json!({"type": kind, "target-type": "artist", "artist": {"id": artist.0, "name": artist.1, "type": "Person"}})
    }

    #[test]
    fn a_songwriter_performing_their_own_songs_is_not_classical() {
        let elton = ("e", "Elton John");
        let r = release(
            &[elton],
            serde_json::json!([work(elton), rel("vocal", elton), rel("instrument", elton)]),
        );
        assert_eq!(credits(&r), None);
        // Nor without performer relationships, credited alone.
        assert_eq!(
            credits(&release(&[elton], serde_json::json!([work(elton)]))),
            None
        );
    }

    #[test]
    fn a_composer_credited_beside_performers_without_relationships_is_classical() {
        let r = release(
            &[("c", "Composer"), ("o", "Orchestra")],
            serde_json::json!([work(("c", "Composer"))]),
        );
        let c = credits(&r).unwrap();
        assert_eq!(c.album_artist, "Composer");
        assert_eq!(c.tracks[0].artist, "Orchestra");
    }

    #[test]
    fn a_songwriter_credited_alone_beside_their_session_players_is_not_classical() {
        // Elton John's own performances unrelated, his band's related.
        let elton = ("e", "Elton John");
        let r = release(
            &[elton],
            serde_json::json!([
                work(elton),
                rel("instrument", ("d", "Davey Johnstone")),
                rel("vocal", ("n", "Nigel Olsson"))
            ]),
        );
        assert_eq!(credits(&r), None);
    }

    fn with_genres(mut r: Release, genres: &[(&str, u32)]) -> Release {
        r.genres = genres
            .iter()
            .map(|(name, count)| crate::musicbrainz::Genre {
                name: name.to_string(),
                count: *count,
            })
            .collect();
        r
    }

    #[test]
    fn a_stray_classical_vote_does_not_make_a_release_classical() {
        let metallica = ("m", "Metallica");
        let r = || {
            release(
                &[metallica],
                serde_json::json!([work(metallica), rel("performer", metallica)]),
            )
        };
        assert_eq!(
            credits(&with_genres(
                r(),
                &[("heavy metal", 10), ("classical", 1), ("opera", 3)]
            )),
            None
        );
        assert!(credits(&with_genres(r(), &[("heavy metal", 6), ("classical", 2)])).is_some());
    }

    #[test]
    fn a_release_naming_only_its_composer_is_credited_to_the_composer() {
        let r = release(
            &[("c", "Composer")],
            serde_json::json!([work(("c", "Composer")), rel("performer", ("p", "Pianist"))]),
        );
        let c = credits(&with_genres(r, &[("classical", 1)])).unwrap();
        assert_eq!(c.album_artist, "Composer");
        assert_eq!(c.tracks[0].artist, "Pianist");
        assert_eq!(c.tracks[0].composers, ["Composer"]);
    }

    /// A release credited to `credit`, classical by its genres, each track
    /// a work by the matching composer played by Martha Argerich.
    fn recital(credit: (&str, &str), composers: &[(&str, &str)]) -> Release {
        let tracks: Vec<_> = composers
            .iter()
            .enumerate()
            .map(|(i, c)| serde_json::json!({"id": format!("t{i}"), "position": i + 1, "title": "Piece",
                "recording": {"id": format!("rec{i}"), "relations": [work(*c), rel("instrument", ("a", "Martha Argerich"))]}}))
            .collect();
        let r: Release = serde_json::from_value(serde_json::json!({
            "id": "r", "title": "x",
            "artist-credit": [{"name": credit.1, "joinphrase": "", "artist": {"id": credit.0, "name": credit.1}}],
            "media": [{"position": 1, "tracks": tracks}]
        }))
        .unwrap();
        with_genres(r, &[("classical", 4)])
    }

    #[test]
    fn a_recital_of_several_composers_keeps_the_release_credit() {
        let argerich = ("a", "Martha Argerich");
        let c = credits(&recital(
            argerich,
            &[
                ("c", "Frédéric Chopin"),
                ("l", "Franz Liszt"),
                ("r", "Maurice Ravel"),
            ],
        ))
        .unwrap();
        assert_eq!(c.album_artist, "Martha Argerich");
        assert_eq!(c.album_artists.len(), 1);
        assert_eq!(c.tracks[2].artist, "Martha Argerich");
        assert_eq!(c.tracks[2].composers, ["Maurice Ravel"]);
    }

    #[test]
    fn a_recital_of_one_composer_is_filed_under_them() {
        let chopin = ("c", "Frédéric Chopin");
        let c = credits(&recital(("a", "Martha Argerich"), &[chopin, chopin])).unwrap();
        assert_eq!(c.album_artist, "Frédéric Chopin");
        assert_eq!(c.tracks[1].artist, "Martha Argerich");
    }
}
