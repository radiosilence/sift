//! Credits for classical releases, from MusicBrainz's relationships rather
//! than its artist credits.
//!
//! MusicBrainz credits a classical release as its sleeve does: "Dvořák;
//! Royal Philharmonic Orchestra, Antal Doráti", with each track credited to
//! the composer alone, and the composer often by a short name ("Dvořák").
//! Written as they stand, no track names who plays it, and one composer goes
//! by several names. So a classical release is credited from its relationships
//! instead, album and track alike as "Composer; soloists, ensembles,
//! conductor", by the artists' own names, in Latin script. The credit tells
//! one recording of a work from another, and [`Credits::album_artists`] names
//! each artist in it, so a player lists the album under its composer.
//!
//! A track carries the album's credit, as on any other album, unless it is
//! by another composer, orchestra or conductor, or has a performer the album
//! does not name. A soloist the album names is on it whether or not they are
//! on every track: movements they sit out are not credited apart.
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
    /// The composers the release's credit names, or the composer of every
    /// track where it names none and they share one; then the performers it
    /// names, or those on every track where it names none: soloists, then
    /// ensembles, then conductors. The release's own
    /// credit for a recital of several composers it does not name.
    pub album_artist: String,
    /// The artists `album_artist` names, in its order.
    pub album_artists: Vec<Artist>,
    /// One for each of [`Release::tracks`], in order.
    pub tracks: Vec<TrackCredits>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TrackCredits {
    /// The album's credit unless the track's artists vary from it, then its
    /// own: "Antonín Dvořák; Heinrich Schiff, Koninklijk
    /// Concertgebouworkest, Sir Colin Davis".
    pub artist: String,
    /// The artists `artist` names, in its order.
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
    // A credit naming no composer gains one only when every track is
    // theirs: a recital of several keeps the release's own credit.
    let sole = all.len() == 1 && composers.iter().all(|c| !c.is_empty());
    let album_composers = if credited_composers.is_empty() && sole {
        all.clone()
    } else {
        unique(credited_composers.into_iter())
    };
    let mut album_performers = unique(credited.iter().copied().filter(|a| !is_composer(a)));
    if album_performers.is_empty() {
        album_performers = performers[0]
            .iter()
            .copied()
            .filter(|a| performers.iter().all(|t| named(t, a)))
            .collect();
    }
    // In the order a track's are, whatever order the sleeve has them in. One
    // who plays on one track and conducts the rest is placed as conductor.
    album_performers.sort_by_key(|a| {
        recordings
            .iter()
            .flat_map(|r| &r.relations)
            .filter(|r| r.artist.as_ref().is_some_and(|p| p.id == a.id))
            .filter_map(rank)
            .max()
            .unwrap_or(1)
    });
    let (album_artist, album_artists) = if album_composers.is_empty() {
        (
            release.artist(),
            credited.iter().copied().map(plain).collect(),
        )
    } else {
        credit(&album_composers, &album_performers)
    };
    let tracks = performers
        .iter()
        .zip(&composers)
        .zip(&recordings)
        .map(|((performers, composers), recording)| {
            // A track MusicBrainz says less about is taken to be as the rest
            // of the album, where that is one composer's.
            let by = match (composers.as_slice(), album_composers.as_slice()) {
                ([], [one]) => vec![*one],
                _ => composers.clone(),
            };
            let with = if performers.is_empty() {
                &album_performers
            } else {
                performers
            };
            let another_composer = !by.is_empty()
                && (by.len() != album_composers.len()
                    || by.iter().any(|a| !named(&album_composers, a)));
            let unnamed = with
                .iter()
                .any(|a| !album_artists.iter().any(|b| b.id == a.id));
            // One of the album's several orchestras or conductors. A track
            // with none related is one MusicBrainz says less about.
            let one_of_several = ["performing orchestra", "conductor"].iter().any(|role| {
                let here = in_role(recording, role);
                !here.is_empty()
                    && album_performers.iter().any(|a| {
                        !named(&here, a) && recordings.iter().any(|r| named(&in_role(r, role), a))
                    })
            });
            let (artist, artists) = if another_composer || unnamed || one_of_several {
                credit(&by, with)
            } else {
                (album_artist.clone(), album_artists.clone())
            };
            TrackCredits {
                artist,
                artists,
                composers: composers.iter().map(|a| a.latin_name()).collect(),
                conductors: in_role(recording, "conductor")
                    .into_iter()
                    .map(Artist::latin_name)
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

/// "Composer, Composer; Performer, Performer", and the artists it names. A
/// composer who also performs is named once, as composer.
fn credit(composers: &[&Artist], performers: &[&Artist]) -> (String, Vec<Artist>) {
    let performers: Vec<&Artist> = performers
        .iter()
        .copied()
        .filter(|p| !composers.iter().any(|c| c.id == p.id))
        .collect();
    let named = |artists: &[&Artist]| {
        artists
            .iter()
            .map(|a| a.latin_name())
            .collect::<Vec<_>>()
            .join(", ")
    };
    let text = [named(composers), named(&performers)]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("; ");
    let artists = composers.iter().copied().chain(performers).map(plain);
    (text, artists.collect())
}

fn named(artists: &[&Artist], a: &Artist) -> bool {
    artists.iter().any(|b| b.id == a.id)
}

/// The artists `recording` relates as `role`.
fn in_role<'a>(recording: &'a Recording, role: &str) -> Vec<&'a Artist> {
    unique(
        recording
            .relations
            .iter()
            .filter(|r| r.kind == role)
            .filter_map(|r| r.artist.as_ref()),
    )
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

/// The artist's id and name as credits spell it, without the type a
/// relationship carries.
fn plain(a: &Artist) -> Artist {
    Artist {
        id: a.id.clone(),
        name: a.latin_name(),
        sort_name: None,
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
        assert_eq!(c.album_artist, "Composer; Orchestra");
        assert_eq!(c.tracks[0].artist, "Composer; Orchestra");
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
    fn a_release_naming_only_its_composer_gains_who_plays_all_of_it() {
        let r = release(
            &[("c", "Composer")],
            serde_json::json!([work(("c", "Composer")), rel("performer", ("p", "Pianist"))]),
        );
        let c = credits(&with_genres(r, &[("classical", 1)])).unwrap();
        assert_eq!(c.album_artist, "Composer; Pianist");
        assert_eq!(c.tracks[0].artist, "Composer; Pianist");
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
        assert_eq!(c.tracks[2].artist, "Maurice Ravel; Martha Argerich");
        assert_eq!(c.tracks[2].composers, ["Maurice Ravel"]);
    }

    #[test]
    fn a_recital_of_one_composer_names_them_first() {
        let chopin = ("c", "Frédéric Chopin");
        let c = credits(&recital(("a", "Martha Argerich"), &[chopin, chopin])).unwrap();
        assert_eq!(c.album_artist, "Frédéric Chopin; Martha Argerich");
        assert_eq!(c.tracks[1].artist, c.album_artist);
    }
    /// "Composer; Soprano, Orchestra, Conductor", each track with `rels`
    /// besides its work.
    fn symphony(tracks: &[Vec<serde_json::Value>]) -> Release {
        let credit = [
            ("c", "Composer"),
            ("s", "Soprano"),
            ("o", "Orchestra"),
            ("d", "Conductor"),
        ]
        .map(|(id, name)| serde_json::json!({"name": name, "artist": {"id": id, "name": name}}));
        let tracks: Vec<_> = tracks
            .iter()
            .enumerate()
            .map(|(i, rels)| {
                let mut rels = rels.clone();
                rels.push(work(("c", "Composer")));
                serde_json::json!({"id": format!("t{i}"), "position": i + 1, "title": "Movement",
                    "recording": {"id": format!("rec{i}"), "relations": rels}})
            })
            .collect();
        serde_json::from_value(serde_json::json!({
            "id": "r", "title": "x", "artist-credit": credit,
            "media": [{"position": 1, "tracks": tracks}]
        }))
        .unwrap()
    }

    #[test]
    fn a_movement_a_named_soloist_sits_out_is_credited_as_the_album() {
        let orchestra = rel("performing orchestra", ("o", "Orchestra"));
        let conductor = rel("conductor", ("d", "Conductor"));
        let soprano = rel("vocal", ("s", "Soprano"));
        let oboe = rel("instrument", ("b", "Oboist"));
        let c = credits(&symphony(&[
            vec![orchestra.clone(), conductor.clone()],
            vec![soprano, orchestra.clone(), conductor.clone()],
            // The conductor is missing from MusicBrainz, not from the track.
            vec![orchestra.clone()],
            vec![oboe, orchestra, conductor],
        ]))
        .unwrap();
        assert_eq!(c.album_artist, "Composer; Soprano, Orchestra, Conductor");
        for t in &c.tracks[..3] {
            assert_eq!(t.artist, c.album_artist);
            assert_eq!(t.artists, c.album_artists);
        }
        assert_eq!(c.tracks[3].artist, "Composer; Oboist, Orchestra, Conductor");
    }
    #[test]
    fn a_name_in_another_script_is_credited_in_latin_script() {
        let person = |id: &str, name: &str, sort: &str| serde_json::json!({"id": id, "name": name, "sort-name": sort, "type": "Person"});
        let composer = person("t", "Пётр Ильич Чайковский", "Tchaikovsky, Pyotr Ilyich");
        let conductor = person("r", "Мстислав Ростропович", "Rostropovich, Mstislav");
        let r: Release = serde_json::from_value(serde_json::json!({
            "id": "r", "title": "x",
            "artist-credit": [{"name": "Tchaikovsky", "artist": composer},
                              {"name": "Rostropovich", "artist": conductor}],
            "media": [{"position": 1, "tracks": [{"id": "t", "position": 1, "title": "Waltz",
                "recording": {"id": "rec", "relations": [
                    {"type": "conductor", "artist": conductor},
                    {"type": "performance", "work": {"id": "w",
                        "relations": [{"type": "composer", "artist": composer}]}}]}}]}]
        }))
        .unwrap();
        let c = credits(&r).unwrap();
        assert_eq!(
            c.album_artist,
            "Pyotr Ilyich Tchaikovsky; Mstislav Rostropovich"
        );
        assert_eq!(c.album_artists[0].name, "Pyotr Ilyich Tchaikovsky");
        assert_eq!(c.tracks[0].artist, c.album_artist);
        assert_eq!(c.tracks[0].composers, ["Pyotr Ilyich Tchaikovsky"]);
        assert_eq!(c.tracks[0].conductors, ["Mstislav Rostropovich"]);
    }
}
