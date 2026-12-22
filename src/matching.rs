//! How far a folder of files is from a MusicBrainz release.
//!
//! The shape is beets': a weighted average of per-field distances in 0..1,
//! where 0 is identical. Album title and artist weigh most; each track adds
//! its title and length; tracks the release has and the folder lacks, or the
//! reverse, are penalties of their own. What differs is how tracks are
//! paired: by disc and track number when the files carry them, since that is
//! what the numbers are for, and by cheapest title-and-length pairing only
//! when they do not.

use std::collections::HashMap;

use unicode_normalization::UnicodeNormalization;

use crate::meta::Track;
use crate::musicbrainz::{Release, credit_name};

const W_ALBUM: f64 = 3.0;
const W_ARTIST: f64 = 3.0;
const W_TITLE: f64 = 3.0;
const W_LENGTH: f64 = 2.0;
const W_MISSING: f64 = 0.9;
const W_EXTRA: f64 = 0.6;
/// A file whose fingerprint AcoustID knows, against a release track with a
/// recording id: none when it is that recording, the whole weight when not.
const W_FINGERPRINT: f64 = 3.0;
/// Length differences below this are rounding and encoder padding.
const LENGTH_GRACE_SECS: f64 = 10.0;
const LENGTH_MAX_SECS: f64 = 30.0;

/// Lower-case, accents stripped, punctuation dropped, `&` read as "and",
/// a leading "the" ignored — the differences no one means.
pub fn normalise(s: &str) -> String {
    let folded: String = s
        .nfkd()
        .filter(|c| !unicode_normalization::char::is_combining_mark(*c))
        .collect::<String>()
        .to_lowercase()
        .replace('&', " and ");
    let words: Vec<&str> = folded
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let words = match words.first() {
        Some(&"the") if words.len() > 1 => &words[1..],
        _ => &words[..],
    };
    words.join(" ")
}

/// A title without the edition markers taggers and shops append —
/// "Monster (25th Anniversary Edition)" is "Monster" on MusicBrainz, which
/// keeps the edition in a separate disambiguation.
pub fn base_title(s: &str) -> String {
    const EDITION: &[&str] = &[
        "edition",
        "remaster",
        "deluxe",
        "anniversary",
        "expanded",
        "bonus",
        "reissue",
        "version",
        "special",
        "collector",
        "explicit",
        "clean",
        "mono",
        "stereo",
        "hi-res",
        "24-bit",
        "24bit",
        "flac",
        "web",
        "vinyl",
        "cd",
        "lp",
        "ep",
    ];
    let mut out = s.trim().to_string();
    loop {
        let trimmed = out.trim_end();
        let Some(close) = trimmed.chars().last().filter(|c| *c == ')' || *c == ']') else {
            break;
        };
        let open = if close == ')' { '(' } else { '[' };
        let Some(start) = trimmed.rfind(open) else {
            break;
        };
        let inner = trimmed[start + 1..trimmed.len() - 1].to_lowercase();
        let is_edition = EDITION.iter().any(|k| {
            inner
                .split(|c: char| !c.is_alphanumeric() && c != '-')
                .any(|w| w == *k || w.starts_with(k))
        }) || inner.chars().all(|c| c.is_ascii_digit());
        if start == 0 || !is_edition {
            break;
        }
        out = trimmed[..start]
            .trim_end()
            .trim_end_matches(['-', ':', '–'])
            .trim_end()
            .to_string();
    }
    out
}

/// A title split from the catalogue number some labels and shops put before
/// it: "WARP100: Geogaddi" and "[WARP100] Geogaddi" are `("WARP100",
/// "Geogaddi")`.
pub fn catalogued(title: &str) -> Option<(&str, &str)> {
    static NUMBER: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        let number = r"([A-Z]{2,}[A-Z0-9-]*\d{2,}[A-Z]{0,3})";
        regex::Regex::new(&format!(
            r"^(?:\[{number}\]\s*|{number}(?::\s*|\s+[-–]\s+))(\S.*)$"
        ))
        .expect("static regex")
    });
    let c = NUMBER.captures(title.trim())?;
    let number = c.get(1).or_else(|| c.get(2))?;
    Some((number.as_str(), c.get(3)?.as_str()))
}

/// An artist without the guests credited after them: "Burial (ft. Four
/// Tet)" is "Burial".
pub fn without_guests(artist: &str) -> &str {
    static GUESTS: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?i)\s+[(\[]?(?:feat|ft|featuring)\.?\s+\S.*$").expect("static regex")
    });
    GUESTS.find(artist).map_or(artist, |m| &artist[..m.start()])
}

pub fn string_distance(a: &str, b: &str) -> f64 {
    // Beets' `string_dist`, ported with its test suite: parts that differ
    // between editions of the same thing (a leading "the", a bracketed
    // version, a featured artist, "Pt. 2") cost a fraction of what the
    // same number of different letters would.
    static PATTERNS: std::sync::LazyLock<Vec<(regex::Regex, f64)>> =
        std::sync::LazyLock::new(|| {
            [
                (r"^the ", 0.1),
                (r"[\[\(]?(ep|single)[\]\)]?", 0.0),
                (r"[\[\(]?(featuring|feat|ft)[\. :].+", 0.1),
                (r"\(.*?\)", 0.3),
                (r"\[.*?\]", 0.3),
                (r"(, )?(pt\.|part) .+", 0.2),
            ]
            .into_iter()
            .map(|(p, w)| (regex::Regex::new(p).expect("static regex"), w))
            .collect()
        });
    let prepare = |s: &str| {
        let mut s = s.to_lowercase();
        for word in ["the", "a", "an"] {
            if let Some(rest) = s.strip_suffix(&format!(", {word}")) {
                s = format!("{word} {rest}");
            }
        }
        s.replace('&', "and")
    };
    let (mut a, mut b) = (prepare(a), prepare(b));
    let mut base = basic_distance(&a, &b);
    let mut penalty = 0.0;
    for (pattern, weight) in PATTERNS.iter() {
        // Most titles match none of the patterns, and a replacement that
        // finds nothing borrows rather than copies.
        let (ca, cb) = (pattern.replace_all(&a, ""), pattern.replace_all(&b, ""));
        if matches!(
            (&ca, &cb),
            (std::borrow::Cow::Borrowed(_), std::borrow::Cow::Borrowed(_))
        ) {
            continue;
        }
        let (ca, cb) = (ca.into_owned(), cb.into_owned());
        let case = basic_distance(&ca, &cb);
        let delta = (base - case).max(0.0);
        if delta == 0.0 {
            continue;
        }
        (a, b, base) = (ca, cb, case);
        penalty += weight * delta;
    }
    base + penalty
}

/// Edit distance over letters and digits only, transliterated to ASCII,
/// as a fraction of the longer string.
fn basic_distance(a: &str, b: &str) -> f64 {
    let clean = |s: &str| -> String {
        deunicode::deunicode(s)
            .to_lowercase()
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .collect()
    };
    let (a, b) = (clean(a), clean(b));
    if a.is_empty() && b.is_empty() {
        return 0.0;
    }
    strsim::levenshtein(&a, &b) as f64 / a.chars().count().max(b.chars().count()) as f64
}

/// Beets' flat allowance, widened in proportion for long tracks. A trimmed
/// silence or a vinyl edit moves a twenty-minute side by twenty seconds,
/// which the flat allowance reads as a different recording; anything under
/// about eight minutes is judged exactly as beets judges it.
fn length_distance(local_secs: f64, remote_ms: Option<u64>) -> f64 {
    let Some(ms) = remote_ms else { return 0.0 };
    let remote = ms as f64 / 1000.0;
    let grace = LENGTH_GRACE_SECS.max(remote * 0.02);
    let max = LENGTH_MAX_SECS.max(remote * 0.06);
    let diff = (local_secs - remote).abs();
    ((diff - grace) / (max - grace)).clamp(0.0, 1.0)
}

#[derive(Debug, Clone)]
pub struct Match {
    pub release: Release,
    pub distance: f64,
    /// (index into the local tracks, index into `release.tracks()`)
    pub pairs: Vec<(usize, usize)>,
    /// Release tracks with no file.
    pub missing: usize,
    /// Files with no release track.
    pub extra: usize,
    /// What the distance is made of, each in 0..1: album title, artist,
    /// and the mean over paired tracks of title and length.
    pub parts: Parts,
}

#[derive(Debug, Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
pub struct Parts {
    pub album: f64,
    pub artist: f64,
    pub titles: f64,
    pub lengths: f64,
}

impl std::fmt::Display for Parts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "album {:.2}, artist {:.2}, titles {:.2}, lengths {:.2}",
            self.album, self.artist, self.titles, self.lengths
        )
    }
}

impl Match {
    pub fn is_complete(&self) -> bool {
        self.missing == 0 && self.extra == 0
    }
}

/// The value most tracks agree on.
pub fn consensus<'a>(values: impl Iterator<Item = Option<&'a str>>) -> Option<String> {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for v in values.flatten() {
        if !v.trim().is_empty() {
            *counts.entry(v).or_default() += 1;
        }
    }
    counts
        .into_iter()
        .max_by_key(|(v, n)| (*n, std::cmp::Reverse(v.len())))
        .map(|(v, _)| v.to_string())
}

pub fn score(local: &[Track], release: &Release) -> Match {
    score_with(local, release, &[])
}

/// [`score`], with `heard[i]` the MusicBrainz recordings AcoustID says
/// file `i` is (empty, or past the end, where it said nothing). A file
/// heard as a release track's recording costs nothing for its title, since
/// the audio says more than any tag; one heard as another recording costs
/// [`W_FINGERPRINT`]. A track without a recording id (a Discogs release's)
/// is neither. When every file is paired and heard as its track, an album
/// title or artist the files do not carry is no evidence against the
/// release, and is left out.
pub fn score_with(
    local: &[Track],
    release: &Release,
    heard: &[std::collections::HashSet<String>],
) -> Match {
    let remote: Vec<_> = release.tracks().collect();
    let album = consensus(local.iter().map(|t| t.album.as_deref())).unwrap_or_default();
    let artist = consensus(
        local
            .iter()
            .map(|t| t.album_artist.as_deref().or(t.artist.as_deref())),
    )
    .unwrap_or_default();

    // A catalogue number before the title is no part of it when it is this
    // release's own.
    let plain = |s: &str| -> String {
        s.chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect()
    };
    let title = catalogued(&album)
        .filter(|(number, _)| {
            release
                .label_info
                .iter()
                .filter_map(|l| l.catalog_number.as_deref())
                .any(|n| plain(n) == plain(number))
        })
        .map_or(album.as_str(), |(_, title)| title);
    let d_album = string_distance(&base_title(title), &base_title(&release.title));
    let d_artist = if release.is_compilation()
        && ["various artists", "various", "va"].contains(&normalise(&artist).as_str())
    {
        0.0
    } else {
        // Classical files carry sift's own credit, or the composer alone.
        let classical = crate::classical::credits(release).map_or(1.0, |c| {
            let composer = c.album_artists.first().map_or("", |a| a.name.as_str());
            string_distance(&artist, &c.album_artist).min(string_distance(&artist, composer))
        });
        string_distance(&artist, &release.artist()).min(classical)
    };

    // Whether file `l` was heard as track `r`'s recording; `None` when
    // either side has nothing to say.
    let heard_as = |l: usize, r: usize| -> Option<bool> {
        let id = &remote[r].1.recording.id;
        let heard = heard.get(l).filter(|h| !h.is_empty())?;
        (!id.is_empty()).then(|| heard.contains(id))
    };
    let cost = |l: usize, r: usize| -> (f64, f64) {
        let (_, track) = remote[r];
        let title = local[l].title.as_deref().unwrap_or_default();
        // A pregap's length on MusicBrainz is an estimate of silence and
        // hidden audio together, which rips split differently; it says
        // nothing about whether the file is that track.
        let length = if track.position == 0 {
            None
        } else {
            track.length.or(track.recording.length)
        };
        let title = if heard_as(l, r) == Some(true) {
            0.0
        } else {
            string_distance(title, &track.title)
        };
        (
            title,
            length_distance(local[l].duration.as_secs_f64(), length),
        )
    };
    let fingerprint = |l: usize, r: usize| match heard_as(l, r) {
        Some(true) => Some(0.0),
        Some(false) => Some(1.0),
        None => None,
    };

    // The numbers stand unless the audio contradicts one of their pairs:
    // a misnumbered file heard as another track is paired by cost instead.
    // So do the titles, when most of the numbered pairs' titles disagree
    // and pairing on titles and lengths places at least as many files for
    // under half the cost: a bonus disc ripped on its own and numbered from
    // 1 against the whole release. Titles that resemble nothing ("Track
    // 01") place few files that way, and lengths that agree with the
    // numbers keep their cost low, so either leaves the numbers standing.
    // A file heard as another recording is not kept out of a pair: a
    // remaster's recordings are often not the ones AcoustID links, and the
    // penalty is charged below.
    let pair_cost = |l: usize, r: usize| {
        let (t, len) = cost(l, r);
        W_TITLE * t + W_LENGTH * len
    };
    let by_cost = pair_by_cost(local.len(), remote.len(), pair_cost);
    let total = |pairs: &[(usize, usize)]| pairs.iter().map(|&(l, r)| pair_cost(l, r)).sum::<f64>();
    let titles_overrule = |pairs: &[(usize, usize)]| {
        let disagree = pairs.iter().filter(|&&(l, r)| cost(l, r).0 > 0.5).count();
        disagree * 2 > pairs.len()
            && by_cost.len() >= pairs.len()
            && total(&by_cost) < total(pairs) / 2.0
    };
    let pairs = pair_by_number(local, release)
        .filter(|pairs| {
            !pairs.iter().any(|&(l, r)| heard_as(l, r) == Some(false)) && !titles_overrule(pairs)
        })
        .unwrap_or_else(|| by_cost.clone());

    // Every file, not only every pair: an EP holding a few of an untagged
    // album's recordings is not vouched for by the audio.
    let all_heard = pairs.len() == local.len()
        && !pairs.is_empty()
        && pairs.iter().all(|&(l, r)| heard_as(l, r) == Some(true));
    let (mut num, mut den) = (0.0, 0.0);
    for (untagged, weight, d) in [
        (album.is_empty(), W_ALBUM, d_album),
        (artist.is_empty(), W_ARTIST, d_artist),
    ] {
        if !(untagged && all_heard) {
            num += weight * d;
            den += weight;
        }
    }
    let (mut titles, mut lengths) = (0.0, 0.0);
    for &(l, r) in &pairs {
        let (t, len) = cost(l, r);
        titles += t;
        lengths += len;
        num += W_TITLE * t + W_LENGTH * len;
        den += W_TITLE + W_LENGTH;
        if let Some(f) = fingerprint(l, r) {
            num += W_FINGERPRINT * f;
            den += W_FINGERPRINT;
        }
    }
    let paired = pairs.len().max(1) as f64;
    let missing = remote.len() - pairs.len();
    let extra = local.len() - pairs.len();
    num += W_MISSING * missing as f64 + W_EXTRA * extra as f64;
    den += W_MISSING * missing as f64 + W_EXTRA * extra as f64;

    Match {
        release: release.clone(),
        distance: if den > 0.0 { num / den } else { 1.0 },
        pairs,
        missing,
        extra,
        parts: Parts {
            album: d_album,
            artist: d_artist,
            titles: titles / paired,
            lengths: lengths / paired,
        },
    }
}

/// Pair on (disc, track) when every file has a track number and no two
/// collide. A single-disc rip with no disc tag is disc 1.
fn pair_by_number(local: &[Track], release: &Release) -> Option<Vec<(usize, usize)>> {
    let mut by_number = HashMap::new();
    for (i, t) in local.iter().enumerate() {
        let key = (t.disc.unwrap_or(1), t.track?);
        if by_number.insert(key, i).is_some() {
            return None;
        }
    }
    let per_disc: Vec<(usize, usize)> = release
        .tracks()
        .enumerate()
        .filter_map(|(r, (m, t))| by_number.get(&(m.position, t.position)).map(|&l| (l, r)))
        .collect();
    // Track numbers are often counted straight through the album while
    // one side or the other splits it differently: files numbered 1–8 with
    // no disc (or with B-side tracks 5–8 on "disc 2") against a release on
    // one medium, or on two that each restart at 1. When no two files share
    // a number, try the numbers as positions in the whole release.
    let mut overall = HashMap::new();
    let unique = local
        .iter()
        .enumerate()
        .all(|(i, t)| t.track.is_some_and(|n| overall.insert(n, i).is_none()));
    let continuous: Vec<(usize, usize)> = if unique {
        (0..release.tracks().count())
            .filter_map(|r| overall.get(&release.overall_number(r)).map(|&l| (l, r)))
            .collect()
    } else {
        Vec::new()
    };
    let pairs = if continuous.len() > per_disc.len() {
        continuous
    } else {
        per_disc
    };
    // Numbers that match nothing are a sign they mean something else.
    // Fall back to pairing on titles and lengths rather than trust them.
    (pairs.len() * 2 >= local.len()).then_some(pairs)
}

/// Cheapest pairs first, each file and track used once. Not optimal in
/// theory; indistinguishable in practice, where one pairing is far cheaper
/// than the rest.
fn pair_by_cost(
    locals: usize,
    remotes: usize,
    cost: impl Fn(usize, usize) -> f64,
) -> Vec<(usize, usize)> {
    let mut all: Vec<(f64, usize, usize)> = (0..locals)
        .flat_map(|l| (0..remotes).map(move |r| (l, r)))
        .map(|(l, r)| (cost(l, r), l, r))
        .collect();
    all.sort_by(|a, b| a.0.total_cmp(&b.0));
    let (mut used_l, mut used_r) = (vec![false; locals], vec![false; remotes]);
    let mut pairs = Vec::new();
    for (c, l, r) in all {
        if used_l[l] || used_r[r] || c > (W_TITLE + W_LENGTH) * 0.6 {
            continue;
        }
        used_l[l] = true;
        used_r[r] = true;
        pairs.push((l, r));
    }
    pairs.sort_unstable();
    pairs
}

/// The credited artist for one track, falling back to the release's.
pub fn track_artist(release: &Release, index: usize) -> String {
    let (_, t) = release.tracks().nth(index).expect("index from pairs");
    if t.artist_credit.is_empty() {
        release.artist()
    } else {
        credit_name(&t.artist_credit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn release() -> Release {
        serde_json::from_value(serde_json::json!({
            "id": "r", "title": "Geogaddi",
            "artist-credit": [{"name": "Boards of Canada", "joinphrase": "", "artist": {"id": "a", "name": "Boards of Canada"}}],
            "media": [{"position": 1, "tracks": [
                {"id": "t1", "position": 1, "title": "Ready Lets Go", "length": 59000, "recording": {"id": "r1"}},
                {"id": "t2", "position": 2, "title": "Music Is Math", "length": 321000, "recording": {"id": "r2"}},
                {"id": "t3", "position": 3, "title": "Beware the Friendly Stranger", "length": 37000, "recording": {"id": "r3"}}
            ]}]
        }))
        .unwrap()
    }

    fn track(title: &str, n: Option<u32>, secs: u64) -> Track {
        Track {
            title: Some(title.into()),
            album: Some("Geogaddi".into()),
            artist: Some("Boards Of Canada".into()),
            track: n,
            duration: Duration::from_secs(secs),
            ..Default::default()
        }
    }

    fn heard(ids: &[&[&str]]) -> Vec<std::collections::HashSet<String>> {
        ids.iter()
            .map(|r| r.iter().map(|s| s.to_string()).collect())
            .collect()
    }

    /// Files named "01.flac" and so on, with nothing in their tags.
    fn untagged() -> Vec<Track> {
        [37, 59, 321]
            .iter()
            .map(|&secs| Track {
                duration: Duration::from_secs(secs),
                ..Default::default()
            })
            .collect()
    }

    #[test]
    fn untagged_files_heard_as_the_release_match_it_strongly() {
        let local = untagged();
        let without = score(&local, &release());
        assert!(without.distance > 0.5, "{}", without.distance);
        let with = score_with(&local, &release(), &heard(&[&["r3"], &["r1"], &["r2"]]));
        assert!(with.distance < 0.04, "{} {}", with.distance, with.parts);
        let mut pairs = with.pairs.clone();
        pairs.sort();
        assert_eq!(
            pairs,
            [(0, 2), (1, 0), (2, 1)],
            "paired by the audio, not the order"
        );
    }

    #[test]
    fn a_file_heard_as_another_recording_counts_against_the_release() {
        let local = vec![
            track("Ready Lets Go", Some(1), 59),
            track("Music Is Math", Some(2), 321),
            track("Beware the Friendly Stranger", Some(3), 37),
        ];
        let plain = score(&local, &release()).distance;
        let wrong = score_with(&local, &release(), &heard(&[&["x"], &[], &[]])).distance;
        assert!(wrong > plain, "{wrong} vs {plain}");
        let right = score_with(&local, &release(), &heard(&[&["r1"], &["r2"], &["r3"]]));
        assert!(right.distance <= plain);
        // The files carry an album and an artist, so those still count.
        assert!(right.parts.album == score(&local, &release()).parts.album);
    }

    #[test]
    fn misnumbered_files_are_paired_by_what_they_sound_like() {
        // Numbered 1, 2, 3 in the wrong order.
        let local = vec![
            track("", Some(1), 37),
            track("", Some(2), 59),
            track("", Some(3), 321),
        ];
        let m = score_with(&local, &release(), &heard(&[&["r3"], &["r1"], &["r2"]]));
        let mut pairs = m.pairs.clone();
        pairs.sort();
        assert_eq!(pairs, [(0, 2), (1, 0), (2, 1)]);
        assert!(m.distance < 0.04, "{}", m.distance);
    }

    #[test]
    fn one_heard_file_leaves_the_numbers_pairing_the_rest() {
        let local = vec![
            track("Ready Lets Go", Some(1), 59),
            track("Music Is Math", Some(2), 321),
            track("Beware the Friendly Stranger", Some(3), 37),
        ];
        let plain = score(&local, &release());
        let m = score_with(&local, &release(), &heard(&[&["r1"]]));
        assert_eq!(m.pairs, plain.pairs);
    }

    #[test]
    fn a_file_heard_as_a_sibling_recording_still_pairs() {
        let local = vec![
            track("Ready Lets Go", None, 59),
            track("Music Is Math", None, 321),
            track("Beware the Friendly Stranger", None, 37),
        ];
        let m = score_with(&local, &release(), &heard(&[&["remaster"], &[], &[]]));
        assert_eq!(m.pairs.len(), 3, "{:?}", m.pairs);
        assert_eq!(m.missing, 0);
    }

    #[test]
    fn an_ep_of_some_of_the_files_is_not_vouched_for() {
        let mut local = untagged();
        local.push(Track {
            duration: Duration::from_secs(200),
            ..Default::default()
        });
        let m = score_with(
            &local,
            &release(),
            &heard(&[&["r3"], &["r1"], &["r2"], &[]]),
        );
        assert_eq!(m.extra, 1);
        assert!(m.distance > 0.04, "{}", m.distance);
    }

    #[test]
    fn a_release_without_recording_ids_is_not_judged_by_the_audio() {
        let mut discogs = release();
        for t in &mut discogs.media[0].tracks {
            t.recording.id.clear();
        }
        let local = untagged();
        assert_eq!(
            score(&local, &discogs).distance,
            score_with(&local, &discogs, &heard(&[&["r3"], &["r1"], &["r2"]])).distance
        );
    }

    #[test]
    fn length_allowance_grows_with_long_tracks() {
        // A twenty-minute side 21 s short: the same recording.
        assert_eq!(length_distance(1202.7, Some(1_224_000)), 0.0);
        // A three-minute song 21 s off: judged as beets judges it.
        assert!((length_distance(201.0, Some(180_000)) - 0.55).abs() < 1e-9);
        assert_eq!(length_distance(185.0, Some(180_000)), 0.0);
    }

    #[test]
    fn edition_markers_come_off_titles() {
        assert_eq!(base_title("Monster (25th Anniversary Edition)"), "Monster");
        assert_eq!(base_title("Kill For Love (Deluxe)"), "Kill For Love");
        assert_eq!(base_title("OK Computer [Remastered] (2017)"), "OK Computer");
        assert_eq!(
            base_title("(What's the Story) Morning Glory?"),
            "(What's the Story) Morning Glory?"
        );
        assert_eq!(base_title("Live at Leeds (Live)"), "Live at Leeds (Live)");
        assert_eq!(
            base_title("Music Has the Right to Children"),
            "Music Has the Right to Children"
        );
    }

    #[test]
    fn catalogue_numbers_come_off_titles() {
        assert_eq!(
            catalogued("HYPWAX002: The WRRRITALIN EP"),
            Some(("HYPWAX002", "The WRRRITALIN EP"))
        );
        assert_eq!(
            catalogued("[WARP100] Geogaddi"),
            Some(("WARP100", "Geogaddi"))
        );
        assert_eq!(
            catalogued("XLLP-155 - Boy in da Corner"),
            Some(("XLLP-155", "Boy in da Corner"))
        );
        for title in [
            "Geogaddi",
            "MMXIV: The Album",
            "OK Computer",
            "BBC 1967-1970",
            "WARP100",
        ] {
            assert_eq!(catalogued(title), None, "{title}");
        }
    }

    #[test]
    fn guests_come_off_artists() {
        assert_eq!(
            without_guests("We Rob Rave & RRRitalin (ft. Samurai Breaks)"),
            "We Rob Rave & RRRitalin"
        );
        assert_eq!(without_guests("Burial feat. Four Tet"), "Burial");
        assert_eq!(without_guests("Little Feat"), "Little Feat");
        assert_eq!(without_guests("Daft Punk"), "Daft Punk");
    }

    /// Beets' `StringDistanceTest`, case for case.
    #[test]
    fn string_distance_matches_beets() {
        let d = string_distance;
        assert_eq!(d("Some String", "Some String"), 0.0);
        assert_ne!(d("Some String", "Totally Different"), 0.0);
        assert_eq!(d("Some String", "Some.String!"), 0.0);
        assert_eq!(d("Some String", "sOME sTring"), 0.0);
        assert!(d("The Band Name", "Band Name") < d("XXX Band Name", "Band Name"));
        assert!(d("One (Two)", "One") < d("One .Two.", "One"));
        assert!(d("One [Two]", "One") < d("One .Two.", "One"));
        assert_eq!(d("My Song (EP)", "My Song"), 0.0);
        assert!(d("My Song feat. Someone", "My Song") < d("My Song blah Someone", "My Song"));
        assert_eq!(d("The Song Title", "Song Title, The"), 0.0);
        assert_eq!(d("A Song Title", "Song Title, A"), 0.0);
        assert_eq!(d("An Album Title", "Album Title, An"), 0.0);
        assert_eq!(d("", ""), 0.0);
        for (a, b) in [("The ", ""), ("(EP)", "(EP)"), (", An", "")] {
            assert!(d(a, b).is_finite());
        }
        assert_eq!(d("Untitled", "[Untitled]"), 0.0);
        assert_eq!(d("And", "&"), 0.0);
        assert_eq!(d("\u{e9}\u{e1}\u{f1}", "ean"), 0.0);
    }

    #[test]
    fn normalises_the_differences_no_one_means() {
        assert_eq!(normalise("The Beatles"), "beatles");
        assert_eq!(normalise("Björk & Friends!"), "bjork and friends");
        assert!(string_distance("Ready Let's Go", "Ready Lets Go") < 0.1);
    }

    #[test]
    fn a_complete_tagged_album_is_very_close() {
        let local = vec![
            track("Ready Lets Go", Some(1), 59),
            track("Music Is Math", Some(2), 321),
            track("Beware the Friendly Stranger", Some(3), 37),
        ];
        let m = score(&local, &release());
        assert!(m.distance < 0.01, "{}", m.distance);
        assert!(m.is_complete());
    }

    #[test]
    fn untagged_files_pair_by_title_and_length() {
        let local = vec![
            track("music is math", None, 320),
            track("ready let's go", None, 60),
            track("beware the friendly stranger", None, 38),
        ];
        let m = score(&local, &release());
        assert_eq!(m.pairs, [(0, 1), (1, 0), (2, 2)]);
        assert!(m.distance < 0.05, "{}", m.distance);
    }

    #[test]
    fn a_second_disc_numbered_on_from_the_first_pairs_with_one_medium() {
        let mut local = vec![
            track("Ready Lets Go", Some(1), 59),
            track("Music Is Math", Some(2), 321),
            track("Beware the Friendly Stranger", Some(3), 37),
        ];
        local[2].disc = Some(2);
        let m = score(&local, &release());
        assert_eq!(m.pairs, [(0, 0), (1, 1), (2, 2)]);
        assert!(m.is_complete());
    }

    #[test]
    fn files_counted_straight_through_pair_with_sides_that_restart() {
        let two_sides: Release = serde_json::from_value(serde_json::json!({
            "id": "r", "title": "Geogaddi",
            "artist-credit": [{"name": "Boards of Canada", "joinphrase": "", "artist": {"id": "a", "name": "Boards of Canada"}}],
            "media": [
                {"position": 1, "tracks": [
                    {"id": "t1", "position": 1, "title": "Ready Lets Go", "length": 59000, "recording": {"id": "r1"}},
                    {"id": "t2", "position": 2, "title": "Music Is Math", "length": 321000, "recording": {"id": "r2"}}
                ]},
                {"position": 2, "tracks": [
                    {"id": "t3", "position": 1, "title": "Beware the Friendly Stranger", "length": 37000, "recording": {"id": "r3"}},
                    {"id": "t4", "position": 2, "title": "Gyroscope", "length": 215000, "recording": {"id": "r4"}}
                ]}
            ]
        }))
        .unwrap();
        let local = vec![
            track("Ready Lets Go", Some(1), 59),
            track("Music Is Math", Some(2), 321),
            track("Beware the Friendly Stranger", Some(3), 37),
            track("Gyroscope", Some(4), 215),
        ];
        let m = score(&local, &two_sides);
        assert_eq!(m.pairs, [(0, 0), (1, 1), (2, 2), (3, 3)]);
        assert!(m.is_complete());
    }

    #[test]
    fn a_bonus_disc_numbered_from_one_pairs_by_title() {
        let with_bonus: Release = serde_json::from_value(serde_json::json!({
            "id": "r", "title": "Geogaddi",
            "artist-credit": [{"name": "Boards of Canada", "joinphrase": "", "artist": {"id": "a", "name": "Boards of Canada"}}],
            "media": [
                {"position": 1, "tracks": [
                    {"id": "t1", "position": 1, "title": "Ready Lets Go", "length": 59000, "recording": {"id": "r1"}},
                    {"id": "t2", "position": 2, "title": "Music Is Math", "length": 321000, "recording": {"id": "r2"}}
                ]},
                {"position": 2, "tracks": [
                    {"id": "t3", "position": 1, "title": "Beware the Friendly Stranger", "length": 37000, "recording": {"id": "r3"}},
                    {"id": "t4", "position": 2, "title": "Gyroscope", "length": 215000, "recording": {"id": "r4"}},
                    {"id": "t5", "position": 3, "title": "Dandelion", "length": 75000, "recording": {"id": "r5"}}
                ]}
            ]
        }))
        .unwrap();
        // Disc 2 alone, tagged as disc 1, tracks 1–3.
        let local = vec![
            track("Beware the Friendly Stranger", Some(1), 37),
            track("Gyroscope", Some(2), 215),
            track("Dandelion", Some(3), 75),
        ];
        let m = score(&local, &with_bonus);
        assert_eq!(m.pairs, [(0, 2), (1, 3), (2, 4)]);
        assert_eq!((m.missing, m.extra), (2, 0));
    }

    #[test]
    fn numbers_stand_over_titles_that_resemble_no_track() {
        let local = vec![
            track("Track 01", Some(1), 59),
            track("Track 02", Some(2), 321),
            track("Track 03", Some(3), 37),
        ];
        let m = score(&local, &release());
        assert_eq!(m.pairs, [(0, 0), (1, 1), (2, 2)]);
        assert_eq!((m.missing, m.extra), (0, 0));
    }

    #[test]
    fn untitled_files_keep_their_numbers() {
        let mut local = vec![
            track("Music Is Math", Some(1), 59),
            track("Ready Lets Go", Some(2), 321),
            track("", Some(3), 40),
        ];
        local[2].title = None;
        let m = score(&local, &release());
        assert_eq!(m.pairs, [(0, 0), (1, 1), (2, 2)]);
    }

    #[test]
    fn a_hidden_track_before_track_one_pairs_with_the_pregap() {
        let with_pregap: Release = serde_json::from_value(serde_json::json!({
            "id": "r", "title": "Geogaddi",
            "artist-credit": [{"name": "Boards of Canada", "joinphrase": "", "artist": {"id": "a", "name": "Boards of Canada"}}],
            "media": [{"position": 1,
                "pregap": {"id": "t0", "position": 0, "title": "[silence] / [unknown]", "length": 134000, "recording": {"id": "r0"}},
                "tracks": [
                    {"id": "t1", "position": 1, "title": "Ready Lets Go", "length": 59000, "recording": {"id": "r1"}},
                    {"id": "t2", "position": 2, "title": "Music Is Math", "length": 321000, "recording": {"id": "r2"}}
                ]}]
        }))
        .unwrap();
        assert_eq!(with_pregap.track_count(), 3);
        assert_eq!(
            (0..3)
                .map(|i| with_pregap.overall_number(i))
                .collect::<Vec<_>>(),
            [0, 1, 2]
        );
        let local = vec![
            track("[silence] + [unknown]", Some(0), 103),
            track("Ready Lets Go", Some(1), 59),
            track("Music Is Math", Some(2), 321),
        ];
        let m = score(&local, &with_pregap);
        assert_eq!(m.pairs, [(0, 0), (1, 1), (2, 2)]);
        assert!(m.is_complete());
    }

    #[test]
    fn an_untagged_hidden_track_pairs_with_the_pregap() {
        // Belgica as MusicBrainz has it, and a rip whose track 00 carries
        // the pregap's title but no track number, and a length that differs
        // from MusicBrainz's estimate by half a minute.
        let belgica: Release =
            serde_json::from_str(include_str!("../tests/fixtures/belgica.json")).unwrap();
        let mut local = vec![Track {
            title: Some("[silence] / [unknown]".into()),
            album: Some("Belgica: Original Soundtrack".into()),
            artist: Some("Soulwax".into()),
            disc: Some(1),
            duration: Duration::from_secs(103),
            ..Default::default()
        }];
        for (n, (_, t)) in belgica.tracks().skip(1).enumerate() {
            local.push(Track {
                title: Some(t.title.clone()),
                album: Some("Belgica: Original Soundtrack".into()),
                artist: Some("Soulwax".into()),
                track: Some(n as u32 + 1),
                disc: Some(1),
                duration: Duration::from_millis(t.length.unwrap()),
                ..Default::default()
            });
        }
        let m = score(&local, &belgica);
        assert!(m.pairs.contains(&(0, 0)), "{:?}", m.pairs);
        assert!(m.is_complete(), "missing {} extra {}", m.missing, m.extra);
    }

    #[test]
    fn missing_tracks_and_the_wrong_album_cost() {
        let local = vec![track("Ready Lets Go", Some(1), 59)];
        let m = score(&local, &release());
        assert_eq!(m.missing, 2);
        let mut wrong = vec![track("Roygbiv", Some(1), 150)];
        wrong[0].album = Some("Music Has the Right to Children".into());
        assert!(score(&wrong, &release()).distance > 0.4);
    }
}
