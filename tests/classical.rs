#![cfg(feature = "tagger")]

//! Classical releases credited from MusicBrainz's relationships, against a
//! local server answering with real release lookups (trimmed of fields sift
//! does not read): album and track to the composer and the performers.

use std::path::{Path, PathBuf};

use serde_json::Value;
use sift::musicbrainz::MusicBrainz;
use sift::{Config, Importer, Outcome, meta};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures");
const DVORAK: &str = "819eaeb2-8dd8-48a5-ad07-0bcd137985ef";
const DORÁTI: &str = "Antonín Dvořák; Philharmonia Orchestra, Antal Doráti";

/// Answers every request with `body`.
async fn serve(body: String) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/ws/2", listener.local_addr().unwrap());
    tokio::spawn(async move {
        loop {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 4096];
            let mut req = Vec::new();
            while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = sock.read(&mut buf).await.unwrap();
                if n == 0 {
                    break;
                }
                req.extend_from_slice(&buf[..n]);
            }
            let head = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                body.len()
            );
            let _ = sock.write_all(head.as_bytes()).await;
            let _ = sock.write_all(body.as_bytes()).await;
        }
    });
    base
}

/// A release fixture, its track lengths set to the silent file's, so the
/// files match it on length as well as title.
fn fixture(name: &str) -> Value {
    let text = std::fs::read_to_string(Path::new(FIXTURES).join(name)).unwrap();
    let mut release: Value = serde_json::from_str(&text).unwrap();
    let ms = meta::read(&Path::new(FIXTURES).join("silence.flac"))
        .unwrap()
        .duration
        .as_millis() as u64;
    for medium in release["media"].as_array_mut().unwrap() {
        for track in medium["tracks"].as_array_mut().unwrap() {
            track["length"] = ms.into();
            track["recording"]["length"] = ms.into();
        }
    }
    release
}

/// One file for each of the release's tracks in `dir`, tagged with its
/// title and number and nothing that names an artist correctly.
fn album(dir: &Path, release: &Value, composer: Option<&str>) {
    std::fs::create_dir_all(dir).unwrap();
    let media = release["media"].as_array().unwrap();
    for medium in media {
        let disc = medium["position"].as_u64().unwrap() as u32;
        let tracks = medium["tracks"].as_array().unwrap();
        for track in tracks {
            let n = track["position"].as_u64().unwrap() as u32;
            let path = dir.join(format!("{disc}-{n:02}.flac"));
            std::fs::copy(Path::new(FIXTURES).join("silence.flac"), &path).unwrap();
            meta::write(
                &path,
                &meta::Tags {
                    title: track["title"].as_str().unwrap().into(),
                    artist: "Unknown".into(),
                    album: release["title"].as_str().unwrap().into(),
                    album_artist: "Unknown".into(),
                    track: n,
                    track_total: tracks.len() as u32,
                    disc,
                    disc_total: media.len() as u32,
                    composers: composer.map(|c| vec![c.to_string()]).unwrap_or_default(),
                    ..Default::default()
                },
                None,
                false,
            )
            .unwrap();
        }
    }
}

async fn importer(lib: &Path, release: &Value) -> Importer {
    let cfg = Config {
        directory: lib.to_path_buf(),
        fetch_art: false,
        cache_dir: None,
        original_date: true,
        path_default: sift::config::translate(
            "$albumartist/%if{$year,($year) }$album%aunique{} [$format]/$disc$track. $artist - $title",
        ),
        ..Config::default()
    };
    let base = serve(release.to_string()).await;
    Importer::with_musicbrainz(cfg, MusicBrainz::with_base(&base, "test"))
}

/// Re-import `release` over a copy of it in a fresh library under `root`:
/// where it was filed, and each file's tags, in track order.
async fn reimport(
    root: &Path,
    release: &Value,
    composer: Option<&str>,
) -> (PathBuf, Vec<meta::Track>) {
    let lib = root.join("lib");
    let old = lib.join("Unknown").join("Album");
    album(&old, release, composer);
    let id = release["id"].as_str().unwrap();
    let outcome = importer(&lib, release)
        .await
        .reimport(&old, Some(id))
        .await
        .unwrap();
    let Outcome::Imported { dir, .. } = outcome else {
        panic!("expected an import, got {outcome:?}");
    };
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    files.sort();
    let tracks = files.iter().map(|f| meta::read(f).unwrap()).collect();
    (dir.strip_prefix(&lib).unwrap().to_path_buf(), tracks)
}

fn names(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

#[tokio::test]
async fn an_orchestral_release_is_credited_alike_on_album_and_track() {
    let root = tempfile::tempdir().unwrap();
    let (dir, tracks) = reimport(root.path(), &fixture("mb-dvorak-symphony.json"), None).await;
    assert_eq!(
        dir,
        Path::new(DORÁTI).join("(1967) Symphony no. 9 _From the New World_ [FLAC]")
    );
    assert_eq!(tracks.len(), 4);
    for t in &tracks {
        assert_eq!(t.album_artist.as_deref(), Some(DORÁTI));
        assert_eq!(
            t.album_artists,
            names(&["Antonín Dvořák", "Philharmonia Orchestra", "Antal Doráti"])
        );
        assert_eq!(t.mb_album_artist_ids.len(), 3);
        assert_eq!(t.mb_album_artist_ids[0], DVORAK);
        assert_eq!(t.artist, t.album_artist);
        assert_eq!(t.artists, t.album_artists);
        assert_eq!(t.mb_artist_ids, t.mb_album_artist_ids);
        assert_eq!(t.composers, names(&["Antonín Dvořák"]));
        assert_eq!(t.conductors, names(&["Antal Doráti"]));
    }
    assert!(
        tracks[0]
            .path
            .ends_with("0101. Antonín Dvořák; Philharmonia Orchestra, Antal Doráti - Symphony no. 9. in E minor, op. 95_ 1st Movement. Adagio - Allegro molto.flac"),
        "{}",
        tracks[0].path.display()
    );
}

#[tokio::test]
async fn an_album_tagged_this_way_matches_its_release_again() {
    let root = tempfile::tempdir().unwrap();
    let release = fixture("mb-dvorak-symphony.json");
    let (dir, tracks) = reimport(root.path(), &release, None).await;
    let lib = root.path().join("lib");
    // As sift credits it, and as it is with the composer alone.
    for album_artist in [DORÁTI, "Antonín Dvořák"] {
        for t in &tracks {
            meta::set(
                &t.path,
                &[("albumartist".into(), Some(album_artist.into()))],
            )
            .unwrap();
        }
        let outcome = importer(&lib, &release)
            .await
            .reimport(&lib.join(&dir), None)
            .await
            .unwrap();
        let Outcome::Imported { dir: again, .. } = outcome else {
            panic!("{album_artist} counts against nothing: {outcome:?}");
        };
        assert_eq!(again, lib.join(&dir));
    }
}

#[tokio::test]
async fn a_track_names_its_own_performers_where_they_are_not_the_albums() {
    // MusicBrainz credits this release to "Dvořák; Heinrich Schiff, Royal
    // Concertgebouw Orchestra, Sir Colin Davis, Antal Doráti".
    let root = tempfile::tempdir().unwrap();
    let (dir, tracks) = reimport(root.path(), &fixture("mb-dvorak-concerto.json"), None).await;
    assert!(dir.starts_with("Antonín Dvořák"), "{}", dir.display());
    assert_eq!(tracks.len(), 7);
    assert_eq!(
        tracks[0].artist.as_deref(),
        Some("Antonín Dvořák; Heinrich Schiff, Koninklijk Concertgebouworkest, Sir Colin Davis"),
        "soloist, orchestra, conductor; the producer is not a performer"
    );
    assert_eq!(tracks[0].conductors, names(&["Sir Colin Davis"]));
    assert_eq!(
        tracks[3].artist.as_deref(),
        Some("Antonín Dvořák; Koninklijk Concertgebouworkest, Antal Doráti")
    );
    assert_eq!(tracks[3].conductors, names(&["Antal Doráti"]));
    for t in &tracks {
        assert_eq!(
            t.album_artist.as_deref(),
            Some(
                "Antonín Dvořák; Heinrich Schiff, Koninklijk Concertgebouworkest, Sir Colin Davis, Antal Doráti"
            )
        );
        assert_eq!(t.composers, names(&["Antonín Dvořák"]));
    }
}

#[tokio::test]
async fn an_album_of_several_orchestras_names_each_on_its_tracks() {
    // MusicBrainz credits this release to "Vaughan Williams; Sir Adrian
    // Boult", who conducts three orchestras on it.
    let root = tempfile::tempdir().unwrap();
    let (_, tracks) = reimport(
        root.path(),
        &fixture("mb-boult-vaughan-williams.json"),
        None,
    )
    .await;
    for t in &tracks {
        assert_eq!(
            t.album_artist.as_deref(),
            Some("Ralph Vaughan Williams; Sir Adrian Boult")
        );
        assert_eq!(t.conductors, names(&["Sir Adrian Boult"]));
    }
    assert_eq!(
        tracks[1].artist.as_deref(),
        Some("Ralph Vaughan Williams; London Symphony Orchestra, Sir Adrian Boult")
    );
    assert_eq!(
        tracks[7].artist.as_deref(),
        Some("Ralph Vaughan Williams; Hugh Bean, Philharmonia Orchestra, Sir Adrian Boult")
    );
}

#[tokio::test]
async fn a_release_of_several_composers_names_each_on_their_own_tracks() {
    let root = tempfile::tempdir().unwrap();
    let (dir, tracks) = reimport(
        root.path(),
        &fixture("mb-gershwin-barber-copland.json"),
        None,
    )
    .await;
    let album = "George Gershwin, Samuel Barber, Aaron Copland; Los Angeles Philharmonic, Leonard Bernstein";
    assert!(dir.starts_with(album), "{}", dir.display());
    let composers = ["George Gershwin", "Samuel Barber", "Aaron Copland"];
    for (t, composer) in tracks.iter().zip(composers) {
        assert_eq!(t.album_artist.as_deref(), Some(album));
        assert_eq!(t.album_artists[..3], names(&composers));
        assert_eq!(t.mb_album_artist_ids.len(), 5);
        assert_eq!(t.composers, names(&[composer]));
        assert_eq!(t.conductors, names(&["Leonard Bernstein"]));
    }
    // Bernstein plays the piano and conducts: credited once, as soloist.
    assert_eq!(
        tracks[0].artist.as_deref(),
        Some("George Gershwin; Leonard Bernstein, Los Angeles Philharmonic")
    );
    assert_eq!(
        tracks[1].artist.as_deref(),
        Some("Samuel Barber; Los Angeles Philharmonic, Leonard Bernstein")
    );
}

/// The release as sift fetched it before it asked for relationships and
/// genres.
fn without_relationships(mut release: Value) -> Value {
    release.as_object_mut().unwrap().remove("genres");
    release["release-group"]
        .as_object_mut()
        .unwrap()
        .remove("genres");
    for medium in release["media"].as_array_mut().unwrap() {
        for track in medium["tracks"].as_array_mut().unwrap() {
            track["recording"]
                .as_object_mut()
                .unwrap()
                .remove("relations");
        }
    }
    release
}

#[tokio::test]
async fn a_pop_release_whose_songs_have_works_is_credited_as_before() {
    let monster = fixture("mb-rem-monster.json");
    let (now, then) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (dir, tracks) = reimport(now.path(), &monster, Some("Another Tagger")).await;
    let (before_dir, before) = reimport(
        then.path(),
        &without_relationships(monster),
        Some("Another Tagger"),
    )
    .await;
    assert_eq!(dir, before_dir);
    assert_eq!(dir, Path::new("R.E.M_").join("(1994) Monster [FLAC]"));
    for (t, b) in tracks.iter().zip(&before) {
        assert_eq!(
            format!("{:?}", t.path.file_name()),
            format!("{:?}", b.path.file_name())
        );
        let strip = |t: &meta::Track| meta::Track {
            path: PathBuf::new(),
            ..t.clone()
        };
        assert_eq!(format!("{:?}", strip(t)), format!("{:?}", strip(b)));
        assert_eq!(t.artist.as_deref(), Some("R.E.M."));
        assert_eq!(
            t.composers,
            names(&["Another Tagger"]),
            "a composer sift does not credit is left as the file has it"
        );
        assert!(t.conductors.is_empty());
    }
}

#[tokio::test]
async fn two_recordings_of_one_work_in_different_years_file_apart() {
    let root = tempfile::tempdir().unwrap();
    let lib = root.path().join("lib");
    let doráti = fixture("mb-dvorak-symphony.json");
    let mut other = doráti.clone();
    other["id"] = "another-release".into();
    other["date"] = "1959".into();
    other["release-group"]["id"] = "another-group".into();
    other["release-group"]["first-release-date"] = "1959".into();
    let mut filed = Vec::new();
    for release in [&doráti, &other] {
        let src = root.path().join(release["id"].as_str().unwrap());
        album(&src, release, None);
        let outcome = importer(&lib, release)
            .await
            .import(&src, Some(release["id"].as_str().unwrap()))
            .await
            .unwrap();
        let Outcome::Imported { dir, .. } = outcome else {
            panic!("expected an import, got {outcome:?}");
        };
        filed.push(dir.strip_prefix(&lib).unwrap().to_path_buf());
    }
    let composer = Path::new(DORÁTI);
    assert_eq!(
        filed,
        [
            composer.join("(1967) Symphony no. 9 _From the New World_ [FLAC]"),
            composer.join("(1959) Symphony no. 9 _From the New World_ [FLAC]"),
        ]
    );
}

#[tokio::test]
async fn a_songwriter_credited_alone_beside_session_players_is_credited_as_before() {
    // Goodbye Yellow Brick Road with Elton John's own vocal and instrument
    // relationships taken out, as many of his releases have them: the
    // composer credited alone, performing on nothing, his band related.
    let gybr = fixture("mb-elton-gybr.json");
    let (now, then) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (dir, tracks) = reimport(now.path(), &gybr, None).await;
    let (before_dir, before) = reimport(then.path(), &without_relationships(gybr), None).await;
    assert_eq!(dir, before_dir);
    assert_eq!(
        dir,
        Path::new("Elton John").join("(1973) Goodbye Yellow Brick Road [FLAC]")
    );
    for (t, b) in tracks.iter().zip(&before) {
        assert_eq!(t.artist.as_deref(), Some("Elton John"));
        assert_eq!(t.album_artist, b.album_artist);
        assert_eq!(t.artists, b.artists);
        assert!(t.composers.is_empty());
    }
}

/// An importer filing by sift's own default path, which has no year.
async fn default_importer(lib: &Path, release: &Value) -> Importer {
    let cfg = Config {
        directory: lib.to_path_buf(),
        fetch_art: false,
        cache_dir: None,
        ..Config::default()
    };
    let base = serve(release.to_string()).await;
    Importer::with_musicbrainz(cfg, MusicBrainz::with_base(&base, "test"))
}

#[tokio::test]
async fn under_the_default_path_another_recording_of_a_work_files_beside_the_first() {
    let root = tempfile::tempdir().unwrap();
    let lib = root.path().join("lib");
    let doráti = fixture("mb-dvorak-symphony.json");
    let another = |id: &str, year: &str| {
        let mut r = doráti.clone();
        r["id"] = id.into();
        r["date"] = year.into();
        r["release-group"]["id"] = format!("{id}-group").into();
        r["release-group"]["first-release-date"] = year.into();
        r
    };
    let releases = [
        doráti.clone(),
        another("second", "1959"),
        another("third", "1959"),
        // The first again, from another copy: already in the library.
        doráti.clone(),
    ];
    let mut filed = Vec::new();
    for (i, release) in releases.iter().enumerate() {
        let src = root.path().join(format!("src{i}"));
        album(&src, release, None);
        let outcome = default_importer(&lib, release)
            .await
            .import(&src, Some(release["id"].as_str().unwrap()))
            .await
            .unwrap();
        let Outcome::Imported { dir, .. } = outcome else {
            panic!("expected an import, got {outcome:?}");
        };
        filed.push(dir.strip_prefix(&lib).unwrap().to_path_buf());
    }
    let work = Path::new(DORÁTI);
    let title = "Symphony no. 9 _From the New World_";
    assert_eq!(
        filed,
        [
            work.join(title),
            work.join(format!("{title} (1959)")),
            work.join(format!("{title} (2)")),
            work.join(title),
        ]
    );

    // Re-importing the second in place keeps it where it is.
    let second = lib.join(&filed[1]);
    let outcome = default_importer(&lib, &releases[1])
        .await
        .reimport(&second, Some("second"))
        .await
        .unwrap();
    let Outcome::Imported { dir, .. } = outcome else {
        panic!("expected an import, got {outcome:?}");
    };
    assert_eq!(dir, second);
}
