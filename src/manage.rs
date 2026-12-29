//! Changing what is already in the library: re-filing albums where the
//! current rules say they belong, and finding albums held twice.
//!
//! Every operation plans each destination before any file moves and refuses
//! an album whose plan collides with anything, the same guarantees import
//! gives. Albums are the unit: half an album moved is worse than none.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::config::Config;
use crate::library::{Album, Item, Library, LibraryError};
use crate::matching;
use crate::meta::{self, Tags, Track};
use crate::paths;

/// One file's move.
#[derive(Debug, Clone, PartialEq)]
pub struct Move {
    pub from: PathBuf,
    pub to: PathBuf,
}

/// What re-filing an album would do.
#[derive(Debug)]
pub enum Plan {
    /// Already where the rules put it.
    InPlace,
    /// Every audio file's move, then the album's other files (cover, cue,
    /// log) when the whole album changes directory.
    Moves(Vec<Move>),
    /// Left alone, and why.
    Refused(String),
}

/// The tags an indexed file was written with, as far as the path template
/// can see them. Import wrote these fields; rendering them again gives the
/// path import chose, so an album filed under the current rules plans no
/// moves.
fn tags_of(t: &Track) -> Tags {
    Tags {
        title: t.title.clone().unwrap_or_default(),
        artist: t.artist.clone().unwrap_or_default(),
        album: t.album.clone().unwrap_or_default(),
        album_artist: t
            .album_artist
            .clone()
            .or_else(|| t.artist.clone())
            .unwrap_or_default(),
        track: t.track.unwrap_or_default(),
        track_total: t.track_total.unwrap_or_default(),
        disc: t.disc.unwrap_or(1),
        disc_total: t.disc_total.unwrap_or(1),
        date: t.date.clone(),
        original_date: t.original_date.clone(),
        compilation: t.compilation,
        mb_album_id: t.mb_album_id.clone(),
        ..Default::default()
    }
}

fn destination(cfg: &Config, t: &Track, listings: &mut paths::Listings) -> Result<PathBuf, String> {
    let rel = paths::render(cfg, &tags_of(t), t, None).map_err(|e| e.to_string())?;
    let ext = t
        .path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    paths::under_with(&cfg.directory, &format!("{rel}.{ext}"), listings).map_err(|e| e.to_string())
}

/// Where the current rules put `album`.
pub fn plan_move(cfg: &Config, album: &Album) -> Plan {
    let mut moves = Vec::new();
    let mut claimed: HashMap<String, &Path> = HashMap::new();
    let mut listings = paths::Listings::default();
    for item in &album.items {
        let from = &item.track.path;
        let to = match destination(cfg, &item.track, &mut listings) {
            Ok(to) => to,
            Err(e) => return Plan::Refused(format!("{}: {e}", from.display())),
        };
        let key = paths::collision_key(&to);
        if let Some(other) = claimed.insert(key.clone(), from) {
            return Plan::Refused(format!(
                "{} and {} would both be filed as {}",
                other.display(),
                from.display(),
                to.display()
            ));
        }
        // A change of case alone is the same file on a case-insensitive
        // disk; it is left as it is rather than renamed through a temporary.
        if key == paths::collision_key(from) {
            continue;
        }
        if to.exists() {
            return Plan::Refused(format!("{} already exists", to.display()));
        }
        moves.push(Move {
            from: from.clone(),
            to,
        });
    }
    if moves.is_empty() {
        return Plan::InPlace;
    }

    // The album's other files follow it only when all of it moves to one
    // new directory; otherwise nothing says which part a cover belongs to.
    // Where that directory holds the album's other discs, a file whose name
    // is taken there is kept under its disc's name.
    let mut joins: Option<Option<u32>> = None;
    let dirs: std::collections::HashSet<PathBuf> = moves
        .iter()
        .filter_map(|m| m.to.parent().map(Path::to_path_buf))
        .collect();
    if moves.len() == album.items.len()
        && dirs.len() == 1
        && let Some(new_dir) = dirs.into_iter().next()
        && new_dir != album.dir
        && let Ok(entries) = std::fs::read_dir(&album.dir)
    {
        for entry in entries.flatten() {
            let path = entry.path();
            if !entry.file_type().is_ok_and(|t| t.is_file())
                || meta::is_audio(&path)
                || paths::is_scratch(&path)
            {
                continue;
            }
            let mut to = new_dir.join(entry.file_name());
            if to.exists()
                && let Some(disc) = *joins.get_or_insert_with(|| joining_disc(album, &new_dir))
            {
                to = beside(&to, disc);
            }
            if to.exists() {
                return Plan::Refused(format!("{} already exists", to.display()));
            }
            moves.push(Move { from: path, to });
        }
    }
    Plan::Moves(moves)
}

/// The first disc of `album`, when moving it into `dir` joins discs of one
/// album: `dir` holds audio, all of it tagged with the same album and album
/// artist, and no disc is in both. A file that cannot be read means no.
fn joining_disc(album: &Album, dir: &Path) -> Option<u32> {
    let name = |t: &Track| (t.album.clone(), tags_of(t).album_artist);
    let disc = |t: &Track| t.disc.unwrap_or(1);
    let ours: std::collections::BTreeSet<u32> =
        album.items.iter().map(|i| disc(&i.track)).collect();
    let mut names = album.items.iter().map(|i| name(&i.track));
    let want = names.next()?;
    if want.0.is_none() || names.any(|n| n != want) {
        return None;
    }
    let mut joined = false;
    for entry in std::fs::read_dir(dir).ok()? {
        let path = entry.ok()?.path();
        if !meta::is_audio(&path) || paths::is_scratch(&path) {
            continue;
        }
        let there = meta::read(&path).ok()?;
        if name(&there) != want || ours.contains(&disc(&there)) {
            return None;
        }
        joined = true;
    }
    joined.then(|| ours.first().copied()).flatten()
}

/// `cover.jpg` as `cover (disc 2).jpg`.
fn beside(path: &Path, disc: u32) -> PathBuf {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let ext = path
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    path.with_file_name(format!("{stem} (disc {disc}){ext}"))
}

/// The disc numbers and totals `tracks`, one album's files, lack: a disc
/// for a file with none, and a total that is absent or lower than the
/// highest number held. A total already high enough is kept, since the album
/// may be missing its last tracks. Files that need nothing are left out.
pub fn totals<'a>(
    tracks: impl IntoIterator<Item = &'a Track>,
) -> Vec<(PathBuf, Vec<meta::Change>)> {
    let mut discs: std::collections::BTreeMap<u32, Vec<&Track>> = Default::default();
    for t in tracks {
        discs.entry(t.disc.unwrap_or(1)).or_default().push(t);
    }
    let last_disc = discs.keys().next_back().copied().unwrap_or(1);
    // The highest track number or total on each disc.
    let mut ends: Vec<u32> = discs
        .values()
        .map(|d| {
            d.iter()
                .map(|t| t.track.max(t.track_total).unwrap_or(0))
                .max()
                .unwrap_or(0)
        })
        .collect();
    // Discs whose numbers each carry on from the one before are one
    // sequence, with one total.
    let spans: Vec<(u32, u32)> = discs
        .values()
        .filter_map(|d| {
            let numbers = || d.iter().filter_map(|t| t.track);
            Some((numbers().min()?, numbers().max()?))
        })
        .collect();
    if spans.len() > 1 && spans.windows(2).all(|w| w[1].0 > w[0].1) {
        let end = ends.iter().copied().max().unwrap_or(0);
        ends.fill(end);
    }
    let mut out = Vec::new();
    for ((disc, tracks), end) in discs.into_iter().zip(ends) {
        for t in tracks {
            let mut changes: Vec<meta::Change> = Vec::new();
            let mut set = |field: &str, n: u32| changes.push((field.into(), Some(n.to_string())));
            if t.disc.is_none() {
                set("disc", disc);
            }
            if t.disc_total.unwrap_or(0) < last_disc {
                set("disctotal", last_disc);
            }
            if t.track.is_some() && t.track_total.unwrap_or(0) < end {
                set("tracktotal", end);
            }
            if !changes.is_empty() {
                out.push((t.path.clone(), changes));
            }
        }
    }
    out
}

/// Write what [`totals`] finds lacking in `tracks`, and index it.
async fn fill_totals(lib: &mut Library, tracks: &[&Track]) -> Result<(), LibraryError> {
    let changes = totals(tracks.iter().copied());
    let files: Vec<PathBuf> = changes.iter().map(|(p, _)| p.clone()).collect();
    let written = tokio::task::spawn_blocking(move || {
        changes.iter().try_for_each(|(path, c)| {
            meta::set(path, c).map_err(|e| LibraryError::Io(path.clone(), std::io::Error::other(e)))
        })
    })
    .await
    .expect("tagging panicked");
    // Indexed even when a write failed, for the files written before it.
    let indexed = lib.refresh(&files);
    written?;
    indexed?;
    Ok(())
}

/// Carry out a plan from [`plan_move`], keeping the index in step, then
/// remove the directories it emptied (the album's, then its artist's). A
/// directory is only ever removed empty. A move that fails, an index that
/// cannot be updated, or a dropped future puts every file back, so the
/// album stays whole where it was and the index still agrees. Joining files
/// already in the new directory, both get the [`totals`] of the album they
/// make, before anything moves.
pub async fn execute(lib: &mut Library, album: &Album, moves: &[Move]) -> Result<(), LibraryError> {
    let into: std::collections::HashSet<&Path> = moves
        .iter()
        .filter_map(|m| m.to.parent())
        .filter(|d| *d != album.dir)
        .collect();
    for there in lib.albums_in(into)? {
        let whole: Vec<&Track> = there
            .items
            .iter()
            .chain(&album.items)
            .map(|i| &i.track)
            .collect();
        fill_totals(lib, &whole).await?;
    }
    let owned = moves.to_vec();
    let journal = tokio::task::spawn_blocking(move || {
        let mut journal = paths::Journal::default();
        for m in &owned {
            journal
                .transfer(&m.from, &m.to, true)
                .map_err(|e| LibraryError::Io(m.from.clone(), e))?;
        }
        Ok::<_, LibraryError>(journal)
    })
    .await
    .expect("move panicked")?;
    // The index follows before the moves are kept: if it cannot, the
    // journal puts the files back and both still agree.
    lib.rename_all(moves.iter().map(|m| (m.from.as_path(), m.to.as_path())))?;
    journal.commit();
    remove_emptied(&album.dir);
    Ok(())
}

/// Remove `dir`, and then its parent, each only if empty.
fn remove_emptied(dir: &Path) {
    if std::fs::remove_dir(dir).is_ok()
        && let Some(parent) = dir.parent()
    {
        let _ = std::fs::remove_dir(parent);
    }
}

/// Move an album into `bin`, at its path relative to the library root, and
/// drop it from the index. Nothing is deleted: putting it back is a move.
/// A move that fails puts back the ones made before it.
pub async fn bin(
    lib: &mut Library,
    library_root: &Path,
    bin: &Path,
    album: &Album,
) -> Result<PathBuf, LibraryError> {
    let rel = album
        .dir
        .strip_prefix(library_root)
        .map_err(|_| {
            LibraryError::Io(
                album.dir.clone(),
                std::io::Error::other("not under the library root"),
            )
        })?
        .to_path_buf();
    let dest = bin.join(rel);
    if dest.exists() {
        return Err(LibraryError::Io(
            dest,
            std::io::Error::from(std::io::ErrorKind::AlreadyExists),
        ));
    }
    let (dir, to) = (album.dir.clone(), dest.clone());
    let journal = tokio::task::spawn_blocking(move || {
        let entries = std::fs::read_dir(&dir).map_err(|e| LibraryError::Io(dir.clone(), e))?;
        let mut journal = paths::Journal::default();
        for entry in entries.flatten() {
            let from = entry.path();
            if !entry.file_type().is_ok_and(|t| t.is_file()) || paths::is_scratch(&from) {
                continue;
            }
            journal
                .transfer(&from, &to.join(entry.file_name()), true)
                .map_err(|e| LibraryError::Io(from.clone(), e))?;
        }
        Ok::<_, LibraryError>(journal)
    })
    .await
    .expect("move panicked")?;
    lib.forget_all(journal.moves().map(|(from, _)| from))?;
    journal.commit();
    remove_emptied(&album.dir);
    Ok(dest)
}

/// Split beets' `modify` arguments into query terms and changes:
/// `field=value` sets, `field!` clears, anything else is part of the query.
pub fn split_modify_args(args: &[String]) -> Result<(Vec<String>, Vec<meta::Change>), String> {
    let (mut query, mut changes) = (Vec::new(), Vec::new());
    for a in args {
        if let Some((f, v)) = a.split_once('=')
            && !f.is_empty()
            && f.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            if !meta::EDITABLE.contains(&f) {
                return Err(format!(
                    "{f} cannot be modified; editable: {}",
                    meta::EDITABLE.join(", ")
                ));
            }
            if matches!(f, "track" | "tracktotal" | "disc" | "disctotal")
                && v.parse::<u32>().is_err()
            {
                return Err(format!("{f} takes a number, not {v:?}"));
            }
            changes.push((f.to_string(), Some(v.to_string())));
        } else if let Some(f) = a.strip_suffix('!')
            && meta::EDITABLE.contains(&f)
        {
            changes.push((f.to_string(), None));
        } else {
            query.push(a.clone());
        }
    }
    Ok((query, changes))
}

/// What `modify` did.
#[derive(Debug, Default)]
pub struct ModifyReport {
    pub files: Vec<PathBuf>,
    pub moved: Vec<(PathBuf, PathBuf)>,
    /// Albums whose tags changed but whose new place was refused, and why.
    pub left: Vec<(PathBuf, String)>,
}

/// Change fields on the files `query` matches (every file of each matching
/// album with `albums`), then re-file the albums whose path that changes.
/// A change to the album, disc or track number also fills in the [`totals`]
/// those albums lack. With `pretend`, only report which files would change.
pub async fn modify(
    cfg: &Config,
    lib: &mut Library,
    query: &crate::library::Query,
    albums: bool,
    changes: &[meta::Change],
    pretend: bool,
) -> Result<ModifyReport, LibraryError> {
    let files: Vec<PathBuf> = if albums {
        lib.albums(query)?
            .into_iter()
            .flat_map(|a| a.items.into_iter().map(|i| i.track.path))
            .collect()
    } else {
        lib.items(query)?
            .into_iter()
            .map(|i| i.track.path)
            .collect()
    };
    let mut report = ModifyReport {
        files: files.clone(),
        ..Default::default()
    };
    if pretend || changes.is_empty() {
        return Ok(report);
    }
    for (i, f) in files.iter().enumerate() {
        if let Err(e) = meta::set(f, changes) {
            // The index follows the files already changed before stopping;
            // if it cannot, the next scan catches up, and the write error is
            // the one to report.
            let _ = lib.refresh(&files[..i]);
            return Err(LibraryError::Io(f.clone(), std::io::Error::other(e)));
        }
    }
    lib.refresh(&files)?;
    let dirs: std::collections::HashSet<PathBuf> = files
        .iter()
        .filter_map(|f| f.parent().map(Path::to_path_buf))
        .collect();
    if changes
        .iter()
        .any(|(f, _)| matches!(f.as_str(), "album" | "disc" | "track"))
    {
        for album in lib.albums_in(dirs.iter().map(PathBuf::as_path))? {
            let tracks: Vec<&Track> = album.items.iter().map(|i| &i.track).collect();
            fill_totals(lib, &tracks).await?;
        }
    }
    for album in lib.albums_in(dirs.iter().map(PathBuf::as_path))? {
        match plan_move(cfg, &album) {
            Plan::InPlace => {}
            Plan::Refused(why) => report.left.push((album.dir.clone(), why)),
            Plan::Moves(moves) => {
                let to = moves
                    .first()
                    .and_then(|m| m.to.parent())
                    .map(Path::to_path_buf)
                    .unwrap_or_default();
                execute(lib, &album, &moves).await?;
                report.moved.push((album.dir.clone(), to));
            }
        }
    }
    Ok(report)
}

/// Tracks an album's own tags say it should have and it does not: numbers
/// absent below each disc's track total, and discs absent below the disc
/// total. Judged from the files alone, so an album with no totals has
/// nothing missing.
pub fn missing(album: &Album) -> Vec<String> {
    let mut discs: std::collections::BTreeMap<u32, (u32, std::collections::BTreeSet<u32>)> =
        Default::default();
    let mut disc_total = 0;
    for i in &album.items {
        let d = i.track.disc.unwrap_or(1);
        let entry = discs.entry(d).or_default();
        entry.0 = entry.0.max(i.track.track_total.unwrap_or(0));
        if let Some(n) = i.track.track {
            entry.1.insert(n);
        }
        disc_total = disc_total.max(i.track.disc_total.unwrap_or(0));
    }
    let mut out = Vec::new();
    for d in 1..=disc_total {
        if !discs.contains_key(&d) {
            out.push(format!("disc {d}"));
        }
    }
    // A later disc not starting at 1 means the album is numbered straight
    // through: judge it as one sequence.
    let continuous = discs
        .iter()
        .skip(1)
        .any(|(_, (_, have))| have.first().is_some_and(|&n| n > 1));
    if continuous {
        let total = discs.values().map(|(t, _)| *t).max().unwrap_or(0);
        let have: std::collections::BTreeSet<u32> = discs
            .values()
            .flat_map(|(_, h)| h.iter().copied())
            .collect();
        out.extend(
            (1..=total)
                .filter(|n| !have.contains(n))
                .map(|n| format!("track {n}")),
        );
        return out;
    }
    let many = discs.len() > 1 || disc_total > 1;
    for (d, (total, have)) in &discs {
        for n in 1..=*total {
            if !have.contains(&n) {
                out.push(if many {
                    format!("{d}-{n}")
                } else {
                    format!("track {n}")
                });
            }
        }
    }
    out
}

/// Albums held more than once, and which copy to keep.
#[derive(Debug)]
pub struct Duplicate<'a> {
    pub keep: &'a Album,
    pub others: Vec<(&'a Album, &'static str)>,
}

/// Why one copy of an album is better than another, first difference wins:
/// lossless over lossy, then more of its tracks present, then higher
/// resolution. Equal copies keep the one filed under the current rules.
fn rank(cfg: &Config, a: &Album) -> (bool, usize, u32, u8, bool) {
    let lossless = a.items.iter().all(|i| {
        matches!(
            i.track.format.as_str(),
            "FLAC" | "ALAC" | "WAV" | "AIFF" | "APE" | "WavPack"
        )
    });
    let rate = a
        .items
        .iter()
        .filter_map(|i| i.track.sample_rate)
        .min()
        .unwrap_or(0);
    let depth = a
        .items
        .iter()
        .filter_map(|i| i.track.bit_depth)
        .min()
        .unwrap_or(0);
    let placed = matches!(plan_move(cfg, a), Plan::InPlace);
    (lossless, a.items.len(), rate, depth, placed)
}

fn why(keep: (bool, usize, u32, u8, bool), other: (bool, usize, u32, u8, bool)) -> &'static str {
    if keep.0 != other.0 {
        "lossy copy of a lossless album"
    } else if keep.1 != other.1 {
        "fewer tracks than the other copy"
    } else if keep.2 != other.2 || keep.3 != other.3 {
        "lower resolution than the other copy"
    } else if keep.4 != other.4 {
        "the same album filed under old naming rules"
    } else {
        "identical copy"
    }
}

/// How far apart two track titles may be and still name one recording:
/// "Dark Thing" and "Dark Ting", "VIP" and "V.I.P".
const TITLE_DISTANCE: f64 = 0.3;

/// How far apart two copies of one track may be in length.
const LENGTH_SLACK: std::time::Duration = std::time::Duration::from_secs(3);

/// What a tag says, or `None` where it is absent or blank.
fn stated(tag: &Option<String>) -> Option<&str> {
    tag.as_deref().map(str::trim).filter(|t| !t.is_empty())
}

/// Words that name a version of a song or an album, each with its other
/// spellings.
const VERSIONS: &[&[&str]] = &[
    &["instrumental", "instrumentals", "instr", "inst"],
    &["acapella", "acapellas", "acappella", "acappellas"],
    &["karaoke"],
    &["remix", "remixes", "remixed", "rmx"],
    &["mix", "mixes"],
    &["edit", "edits"],
    &["rework"],
    &["bootleg"],
    &["vip"],
    &["dub", "dubs"],
    &["live"],
    &["acoustic"],
    &["unplugged"],
    &["session", "sessions"],
    &["demo", "demos"],
    &["alternate", "alternative"],
    &["extended"],
    &["orchestral"],
    &["reprise"],
    &["mono"],
    &["stereo"],
    &["clean"],
    &["explicit"],
];

/// A title in words, "V.I.P.", "Don't" and "A Cappella" each being one.
fn words(title: &str) -> Vec<String> {
    let whole = title.replace(['.', '\'', '\u{2019}'], "");
    let plain = format!(" {}", matching::normalise(&whole))
        .replace(" a capella", " acapella")
        .replace(" a cappella", " acappella");
    plain.split_whitespace().map(String::from).collect()
}

fn version(word: &str) -> Option<usize> {
    VERSIONS.iter().position(|named| named.contains(&word))
}

/// The versions a title names, in the order of [`VERSIONS`].
fn versions(title: &str) -> Vec<usize> {
    let mut named: Vec<usize> = words(title).iter().filter_map(|w| version(w)).collect();
    named.sort_unstable();
    named
}

/// Whether two titles name one version of a song: they have the same words
/// from [`VERSIONS`], and what either says in brackets or after a dash, which
/// tells one remix, concert or take from another, is somewhere in the other.
/// A guest credited there is no version.
fn same_version(a: &str, b: &str) -> bool {
    let alike = |a: &str, b: &str| {
        let numbered = [a, b].iter().any(|w| w.contains(char::is_numeric));
        a == b || !numbered && strsim::normalized_levenshtein(a, b) >= 1.0 - TITLE_DISTANCE
    };
    let is_guest = |part: &[String]| {
        let first = part.first().map(String::as_str);
        matches!(first, Some("feat" | "ft" | "featuring"))
    };
    let within = |title: &str, other: &str| {
        let other = words(other);
        title
            .replace(['\u{2013}', '\u{2014}'], "-")
            .split(['(', ')', '[', ']'])
            .flat_map(|part| part.split(" - "))
            .skip(1)
            .map(words)
            .filter(|part| !is_guest(part))
            .flatten()
            .filter(|word| version(word).is_none())
            .all(|word| other.iter().any(|o| alike(&word, o)))
    };
    versions(a) == versions(b) && within(a, b) && within(b, a)
}

/// Whether two titles name one recording: close in spelling, and the same
/// version. A missing title names none.
fn close_titles(a: &Option<String>, b: &Option<String>) -> bool {
    let (Some(a), Some(b)) = (stated(a), stated(b)) else {
        return false;
    };
    a.eq_ignore_ascii_case(b)
        || matching::string_distance(a, b) <= TITLE_DISTANCE && same_version(a, b)
}

/// Whether two files hold one recording: the same MusicBrainz recording id
/// where both have one, a close title otherwise, and the same length either
/// way. A length that could not be read matches nothing.
fn same_recording(a: &Item, b: &Item) -> bool {
    let (a, b) = (&a.track, &b.track);
    let same_name = match (&a.mb_recording_id, &b.mb_recording_id) {
        (Some(a), Some(b)) => a == b,
        _ => close_titles(&a.title, &b.title),
    };
    same_name
        && !a.duration.is_zero()
        && !b.duration.is_zero()
        && a.duration.abs_diff(b.duration) <= LENGTH_SLACK
}

fn in_order(a: &Album) -> Vec<&Item> {
    let mut items: Vec<&Item> = a.items.iter().collect();
    items.sort_by_key(|i| (i.track.disc.unwrap_or(1), i.track.track.unwrap_or(0)));
    items
}

/// Whether `keep` has every recording `other` has, so that nothing is lost
/// with `other`. Each is matched to one of its own: two tracks called
/// "Untitled" need two in `keep`. Albums with no disc in common are two parts
/// of a release, however alike their tracks look.
fn holds(keep: &Album, other: &Album) -> bool {
    let discs =
        |a: &Album| -> HashSet<u32> { a.items.iter().map(|i| i.track.disc.unwrap_or(1)).collect() };
    if discs(keep).is_disjoint(&discs(other)) {
        return false;
    }
    let mut unmatched = in_order(keep);
    in_order(other).into_iter().all(|item| {
        let found = unmatched.iter().position(|k| same_recording(k, item));
        found.map(|i| unmatched.remove(i)).is_some()
    })
}

/// The same music tagged differently: the same album title and number of
/// tracks, each the [`same_recording`], in order. What pairs two copies whose
/// album artist is spelled differently, or whose track titles are, which the
/// exact key cannot.
fn same_music(a: &Album, b: &Album) -> bool {
    let (a, b) = (in_order(a), in_order(b));
    a.len() == b.len() && a.iter().zip(&b).all(|(x, y)| same_recording(x, y))
}

/// Albums that are the same release. With MusicBrainz ids, the same release
/// id; without, the same album artist, album and track titles, compared
/// case-insensitively, so two editions with different track lists are not
/// called duplicates. An album with no release id, whose tags name neither it
/// nor any of its tracks, is grouped with nothing. Beyond those exact matches,
/// albums whose titles are the same and name the same [`versions`], and that
/// are [`same_music`], are one album under two spellings. A copy is spare only
/// where the one kept [`holds`] all of it.
pub fn duplicates<'a>(cfg: &Config, albums: &'a [Album]) -> Vec<Duplicate<'a>> {
    let key = |a: &Album| -> Option<String> {
        let first = &a.items.first()?.track;
        if let Some(id) = &first.mb_album_id {
            return Some(format!("mb:{id}"));
        }
        let mut names = a.items.iter().map(|i| &i.track.title).chain([&first.album]);
        if names.all(|name| stated(name).is_none()) {
            return None;
        }
        let norm = |s: &Option<String>| stated(s).unwrap_or("").to_lowercase();
        let titles: Vec<String> = a.items.iter().map(|i| norm(&i.track.title)).collect();
        Some(format!(
            "tags:{}\u{1f}{}\u{1f}{}",
            norm(&first.album_artist.clone().or(first.artist.clone())),
            norm(&first.album),
            titles.join("\u{1f}")
        ))
    };
    // Groups are joined by index: first by the exact key, then pairwise
    // within albums sharing a title, the versions it names and a track count.
    // The base title alone leaves out "(Instrumental Version)".
    let mut parent: Vec<usize> = (0..albums.len()).collect();
    fn root(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    fn join(parent: &mut [usize], a: usize, b: usize) {
        let (a, b) = (root(parent, a), root(parent, b));
        parent[a] = b;
    }
    let mut exact: HashMap<String, usize> = HashMap::new();
    let mut titled: HashMap<(String, Vec<usize>, usize), Vec<usize>> = HashMap::new();
    for (i, a) in albums.iter().enumerate() {
        let Some(k) = key(a) else { continue };
        if let Some(&j) = exact.get(&k) {
            join(&mut parent, i, j);
        } else {
            exact.insert(k, i);
        }
        let title = a.items[0].track.album.as_deref().unwrap_or("");
        titled
            .entry((
                matching::normalise(&matching::base_title(title)),
                versions(title),
                a.items.len(),
            ))
            .or_default()
            .push(i);
    }
    for ((title, ..), members) in &titled {
        if title.is_empty() {
            continue;
        }
        for (n, &i) in members.iter().enumerate() {
            for &j in &members[n + 1..] {
                if root(&mut parent, i) != root(&mut parent, j)
                    && same_music(&albums[i], &albums[j])
                {
                    join(&mut parent, i, j);
                }
            }
        }
    }
    let mut groups: HashMap<usize, Vec<&Album>> = HashMap::new();
    for (i, a) in albums.iter().enumerate() {
        groups.entry(root(&mut parent, i)).or_default().push(a);
    }
    let mut out: Vec<Duplicate> = groups
        .into_values()
        .filter(|g| g.len() > 1)
        .filter_map(|g| {
            // Ranked once each: a rank plans the album's move, which reads
            // the disk.
            let mut g: Vec<_> = g.into_iter().map(|a| (rank(cfg, a), a)).collect();
            g.sort_by_key(|(r, _)| std::cmp::Reverse(*r));
            let (k, keep) = g[0];
            // One release in several directories (a folder per disc) is an
            // album in pieces, which `move` puts back together; binning a
            // piece would lose music.
            let others: Vec<_> = g[1..]
                .iter()
                .filter(|(_, a)| holds(keep, a))
                .map(|&(r, a)| {
                    let reason = match why(k, r) {
                        "identical copy" if key(a) != key(keep) => {
                            "the same album, tagged differently"
                        }
                        reason => reason,
                    };
                    (a, reason)
                })
                .collect();
            (!others.is_empty()).then_some(Duplicate { keep, others })
        })
        .collect();
    out.sort_by(|a, b| a.keep.dir.cmp(&b.keep.dir));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::Query;

    fn config(root: &Path) -> Config {
        let yaml = root.join("config.yaml");
        std::fs::write(
            &yaml,
            format!(
                r#"directory: {}
original_date: true
per_disc_numbering: true
paths:
  default: $albumartist/%if{{$year,($year) }}$album [$format]/$disc$track. $artist - $title
replace:
  '[\\/]': "-"
  '\.$': "-"
  '[<>:"\?\*\|]': "-"
"#,
                root.join("lib").display()
            ),
        )
        .unwrap();
        Config::load(&yaml).unwrap()
    }

    fn file(path: &Path, artist: &str, album: &str, title: &str, n: u32) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        crate::library::tests::wav(path, 44_100);
        meta::write(
            path,
            &Tags {
                title: title.into(),
                artist: artist.into(),
                album: album.into(),
                album_artist: artist.into(),
                track: n,
                track_total: 2,
                disc: 1,
                disc_total: 1,
                date: Some("2011-09-26".into()),
                original_date: Some("1994-09-27".into()),
                ..Default::default()
            },
            None,
            false,
        )
        .unwrap();
    }

    fn album_of(lib: &Library, dir: &Path) -> Album {
        lib.albums(&Query::default())
            .unwrap()
            .into_iter()
            .find(|a| a.dir == dir)
            .unwrap()
    }

    #[tokio::test]
    async fn an_album_under_old_naming_rules_moves_with_its_cover_and_leaves_nothing_behind() {
        let root = tempfile::tempdir().unwrap();
        let cfg = config(root.path());
        let lib_root = root.path().join("lib");
        let old = lib_root.join("R.E.M_").join("Monster");
        file(
            &old.join("a.wav"),
            "R.E.M.",
            "Monster",
            "What's the Frequency, Kenneth?",
            1,
        );
        file(
            &old.join("b.wav"),
            "R.E.M.",
            "Monster",
            "Crush With Eyeliner",
            2,
        );
        std::fs::write(old.join("cover.jpg"), b"jpg").unwrap();

        let mut lib = Library::in_memory().unwrap();
        lib.update(&lib_root).unwrap();
        let album = album_of(&lib, &old);
        let Plan::Moves(moves) = plan_move(&cfg, &album) else {
            panic!("expected moves");
        };
        let new = lib_root.join("R.E.M-").join("(1994) Monster [WAV]");
        assert_eq!(
            moves.iter().map(|m| m.to.clone()).collect::<Vec<_>>(),
            [
                new.join("0101. R.E.M. - What's the Frequency, Kenneth-.wav"),
                new.join("0102. R.E.M. - Crush With Eyeliner.wav"),
                new.join("cover.jpg"),
            ]
        );
        execute(&mut lib, &album, &moves).await.unwrap();
        assert!(new.join("cover.jpg").exists());
        assert!(!lib_root.join("R.E.M_").exists(), "emptied directories go");
        let moved = album_of(&lib, &new);
        assert!(matches!(plan_move(&cfg, &moved), Plan::InPlace));
        let r = lib.update(&lib_root).unwrap();
        assert_eq!(
            (r.added, r.removed, r.changed),
            (0, 0, 0),
            "the index followed the moves"
        );
    }

    #[tokio::test]
    async fn a_move_that_fails_part_way_puts_the_album_back() {
        let root = tempfile::tempdir().unwrap();
        let cfg = config(root.path());
        let lib_root = root.path().join("lib");
        let old = lib_root.join("R.E.M_").join("Monster");
        file(&old.join("a.wav"), "R.E.M.", "Monster", "Kenneth", 1);
        file(&old.join("b.wav"), "R.E.M.", "Monster", "Crush", 2);
        let mut lib = Library::in_memory().unwrap();
        lib.update(&lib_root).unwrap();
        let album = album_of(&lib, &old);
        let Plan::Moves(moves) = plan_move(&cfg, &album) else {
            panic!("expected moves");
        };
        // Taken after planning, as by an import running alongside.
        std::fs::create_dir_all(moves[1].to.parent().unwrap()).unwrap();
        std::fs::write(&moves[1].to, b"someone else").unwrap();
        assert!(execute(&mut lib, &album, &moves).await.is_err());
        assert!(old.join("a.wav").exists() && old.join("b.wav").exists());
        assert!(!moves[0].to.exists());
        assert_eq!(std::fs::read(&moves[1].to).unwrap(), b"someone else");
        let r = lib.update(&lib_root).unwrap();
        assert_eq!((r.removed, r.changed), (0, 0), "the index never moved");
    }

    /// Two folders of "Swan Lake", each with a cover, the second holding
    /// `disc`; renamed to one album.
    async fn join(disc: u32) -> (tempfile::TempDir, Library, ModifyReport) {
        let root = tempfile::tempdir().unwrap();
        let cfg = config(root.path());
        let lib_root = root.path().join("lib");
        for (n, title, d) in [(1, "Scene", 1), (2, "Waltz", disc)] {
            let dir = lib_root.join(format!("Lenard/(1994) Swan Lake {n} [WAV]"));
            let path = dir.join(format!("0{d}01. Lenard - {title}.wav"));
            file(&path, "Lenard", &format!("Swan Lake {n}"), title, 1);
            let disc = (d > 1).then(|| d.to_string());
            meta::set(
                &path,
                &[
                    ("disc".into(), disc),
                    ("disctotal".into(), None),
                    ("tracktotal".into(), None),
                ],
            )
            .unwrap();
            std::fs::write(dir.join("cover.jpg"), format!("cover {n}")).unwrap();
        }
        let mut lib = Library::in_memory().unwrap();
        lib.update(&lib_root).unwrap();
        let query = Query::parse(&["album:swan"]).unwrap();
        let changes = [("album".to_string(), Some("Swan Lake".to_string()))];
        let report = modify(&cfg, &mut lib, &query, true, &changes, false)
            .await
            .unwrap();
        (root, lib, report)
    }

    #[tokio::test]
    async fn discs_filed_apart_join_in_one_folder_and_keep_both_covers() {
        let (root, lib, report) = join(2).await;
        assert!(report.left.is_empty(), "{:?}", report.left);
        let artist = root.path().join("lib/Lenard");
        let dir = artist.join("(1994) Swan Lake [WAV]");
        let numbers: Vec<_> = album_of(&lib, &dir)
            .items
            .iter()
            .map(|i| {
                let t = meta::read(&i.track.path).unwrap();
                (t.disc, t.disc_total, t.track, t.track_total)
            })
            .collect();
        assert_eq!(
            numbers,
            [
                (Some(1), Some(2), Some(1), Some(1)),
                (Some(2), Some(2), Some(1), Some(1))
            ]
        );
        assert_eq!(std::fs::read(dir.join("cover.jpg")).unwrap(), b"cover 1");
        assert_eq!(
            std::fs::read(dir.join("cover (disc 2).jpg")).unwrap(),
            b"cover 2"
        );
        assert_eq!(std::fs::read_dir(artist).unwrap().count(), 1);
    }

    #[tokio::test]
    async fn folders_holding_the_same_disc_do_not_join() {
        let (root, _, report) = join(1).await;
        assert_eq!(report.left.len(), 1);
        assert!(report.left[0].1.contains("cover.jpg already exists"));
        let left = root.path().join("lib/Lenard/(1994) Swan Lake 2 [WAV]");
        assert!(left.join("cover.jpg").exists());
    }

    #[tokio::test]
    async fn an_album_whose_destination_is_taken_is_left_alone() {
        let root = tempfile::tempdir().unwrap();
        let cfg = config(root.path());
        let lib_root = root.path().join("lib");
        let old = lib_root.join("R.E.M_").join("Monster");
        let new = lib_root.join("R.E.M-").join("(1994) Monster [WAV]");
        for dir in [&old, &new] {
            file(
                &dir.join("0101. R.E.M. - Crush.wav"),
                "R.E.M.",
                "Monster",
                "Crush",
                1,
            );
        }
        let mut lib = Library::in_memory().unwrap();
        lib.update(&lib_root).unwrap();
        let album = album_of(&lib, &old);
        assert!(
            matches!(plan_move(&cfg, &album), Plan::Refused(r) if r.contains("already exists"))
        );

        let albums = lib.albums(&Query::default()).unwrap();
        let dupes = duplicates(&cfg, &albums);
        assert_eq!(dupes.len(), 1);
        assert_eq!(
            dupes[0].keep.dir, new,
            "the copy under the current rules is kept"
        );
        assert_eq!(dupes[0].others[0].0.dir, old);
        assert_eq!(
            dupes[0].others[0].1,
            "the same album filed under old naming rules"
        );
    }

    #[test]
    fn a_release_split_across_folders_is_not_a_duplicate_of_itself() {
        let root = tempfile::tempdir().unwrap();
        let cfg = config(root.path());
        let lib_root = root.path().join("lib");
        let tag = |path: &Path, title: &str, n: u32, disc: u32| {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            crate::library::tests::wav(path, 44_100);
            meta::write(
                path,
                &Tags {
                    title: title.into(),
                    artist: "A".into(),
                    album: "B".into(),
                    album_artist: "A".into(),
                    track: n,
                    disc,
                    mb_album_id: Some("release".into()),
                    ..Default::default()
                },
                None,
                false,
            )
            .unwrap();
        };
        tag(&lib_root.join("B/CD1/1.wav"), "One", 1, 1);
        tag(&lib_root.join("B/CD1/2.wav"), "Two", 2, 1);
        tag(&lib_root.join("B/CD2/1.wav"), "Three", 1, 2);
        let mut lib = Library::in_memory().unwrap();
        lib.update(&lib_root).unwrap();
        let albums = lib.albums(&Query::default()).unwrap();
        assert!(duplicates(&cfg, &albums).is_empty());
    }

    #[test]
    fn missing_reads_gaps_from_the_totals() {
        let item = |disc, track, dt, tt| Item {
            track: Track {
                disc: Some(disc),
                track: Some(track),
                disc_total: Some(dt),
                track_total: Some(tt),
                ..Default::default()
            },
            size: 0,
            mtime: 0,
            added: 0,
        };
        let album = Album {
            dir: PathBuf::from("/m/a"),
            items: vec![item(1, 1, 3, 3), item(1, 3, 3, 3), item(3, 1, 3, 1)],
        };
        assert_eq!(missing(&album), ["disc 2", "1-2"]);
        let whole = Album {
            dir: PathBuf::from("/m/b"),
            items: vec![item(1, 1, 1, 2), item(1, 2, 1, 2)],
        };
        assert!(missing(&whole).is_empty());
        let straight_through = Album {
            dir: PathBuf::from("/m/c"),
            items: vec![item(1, 1, 2, 3), item(1, 2, 2, 3), item(2, 3, 2, 3)],
        };
        assert!(missing(&straight_through).is_empty());
    }

    #[test]
    fn totals_are_filled_or_raised_and_never_lowered() {
        let track = |disc: Option<u32>, n, disc_total, track_total| Track {
            path: format!("{}-{n}", disc.unwrap_or(0)).into(),
            disc,
            track: Some(n),
            disc_total,
            track_total,
            ..Default::default()
        };
        let filled = |tracks: &[Track]| -> Vec<String> {
            let mut out = Vec::new();
            for (path, changes) in totals(tracks) {
                for (field, value) in changes {
                    out.push(format!("{} {field}={}", path.display(), value.unwrap()));
                }
            }
            out
        };
        // Each disc numbered from 1.
        assert_eq!(
            filled(&[
                track(None, 1, None, None),
                track(None, 2, Some(1), Some(2)),
                track(Some(2), 1, Some(2), None),
                track(Some(2), 3, Some(2), Some(1)),
            ]),
            [
                "0-1 disc=1",
                "0-1 disctotal=2",
                "0-1 tracktotal=2",
                "0-2 disc=1",
                "0-2 disctotal=2",
                "2-1 tracktotal=3",
                "2-3 tracktotal=3",
            ]
        );
        // Numbered straight through.
        assert_eq!(
            filled(&[
                track(Some(1), 1, Some(2), Some(2)),
                track(Some(1), 2, Some(2), Some(2)),
                track(Some(2), 3, Some(2), None),
            ]),
            ["1-1 tracktotal=3", "1-2 tracktotal=3", "2-3 tracktotal=3"]
        );
        // Missing its last tracks and discs, which the totals say.
        assert!(filled(&[track(Some(1), 1, Some(3), Some(9))]).is_empty());
    }

    #[test]
    fn modify_arguments_split_into_query_and_changes() {
        let args: Vec<String> = ["artist:burial", "album=Untrue", "genre!", "year:2007"]
            .map(String::from)
            .into();
        let (query, changes) = split_modify_args(&args).unwrap();
        assert_eq!(query, ["artist:burial", "year:2007"]);
        assert_eq!(
            changes,
            [
                ("album".to_string(), Some("Untrue".to_string())),
                ("genre".to_string(), None)
            ]
        );
        assert!(split_modify_args(&["path=/etc".to_string()]).is_err());
        assert!(split_modify_args(&["track=two".to_string()]).is_err());
    }

    #[tokio::test]
    async fn modify_changes_only_the_named_field_and_refiles_the_album() {
        let root = tempfile::tempdir().unwrap();
        let cfg = config(root.path());
        let lib_root = root.path().join("lib");
        let old = lib_root.join("Burial").join("(1994) Untru [WAV]");
        for (n, title) in [(1, "Archangel"), (2, "Near Dark")] {
            let path = old.join(format!("010{n}. Burial - {title}.wav"));
            file(&path, "Burial", "Untru", title, n);
            meta::set(&path, &[("genre".into(), Some("Garage".into()))]).unwrap();
        }
        let mut lib = Library::in_memory().unwrap();
        lib.update(&lib_root).unwrap();
        let query = crate::library::Query::parse(&["album:untru"]).unwrap();
        let changes = [("album".to_string(), Some("Untrue".to_string()))];
        let r = modify(&cfg, &mut lib, &query, true, &changes, false)
            .await
            .unwrap();
        assert_eq!(r.files.len(), 2);
        let new = lib_root.join("Burial").join("(1994) Untrue [WAV]");
        assert_eq!(r.moved, [(old.clone(), new.clone())]);
        let moved = new.join("0101. Burial - Archangel.wav");
        let after = meta::read(&moved).unwrap();
        assert_eq!(after.album.as_deref(), Some("Untrue"));
        assert_eq!(
            after.genre.as_deref(),
            Some("Garage"),
            "untouched fields survive"
        );
    }

    #[tokio::test]
    async fn different_track_lists_are_different_editions_not_duplicates() {
        let root = tempfile::tempdir().unwrap();
        let cfg = config(root.path());
        let lib_root = root.path().join("lib");
        file(&lib_root.join("x/1.wav"), "A", "B", "One", 1);
        file(&lib_root.join("y/1.wav"), "A", "B", "One", 1);
        file(&lib_root.join("y/2.wav"), "A", "B", "Bonus", 2);
        let mut lib = Library::in_memory().unwrap();
        lib.update(&lib_root).unwrap();
        let albums = lib.albums(&Query::default()).unwrap();
        assert!(duplicates(&cfg, &albums).is_empty());
    }

    fn dupes_of(files: &[(&str, &str, &str, &str, u32)]) -> usize {
        let root = tempfile::tempdir().unwrap();
        let cfg = config(root.path());
        let lib_root = root.path().join("lib");
        for (path, artist, album, title, n) in files {
            file(&lib_root.join(path), artist, album, title, *n);
        }
        let mut lib = Library::in_memory().unwrap();
        lib.update(&lib_root).unwrap();
        let albums = lib.albums(&Query::default()).unwrap();
        duplicates(&cfg, &albums).len()
    }

    /// `dir` as one disc of an album by "A": silent files, each a title and a
    /// length in seconds. A file whose title is empty has no title tag.
    fn disc(dir: &Path, disc: u32, release: Option<&str>, tracks: &[(&str, u32)]) {
        std::fs::create_dir_all(dir).unwrap();
        for (n, (title, seconds)) in (1..).zip(tracks) {
            let path = dir.join(format!("{n}.wav"));
            crate::library::tests::wav(&path, 44_100 * seconds);
            let tags = Tags {
                title: title.to_string(),
                artist: "A".into(),
                album: "B".into(),
                album_artist: "A".into(),
                track: n,
                disc,
                mb_album_id: release.map(String::from),
                ..Default::default()
            };
            meta::write(&path, &tags, None, false).unwrap();
            if title.is_empty() {
                meta::set(&path, &[("title".into(), None)]).unwrap();
            }
        }
    }

    /// The folders found to be spare in the library that `fill` makes.
    fn spares(fill: impl Fn(&Path)) -> Vec<String> {
        let root = tempfile::tempdir().unwrap();
        let cfg = config(root.path());
        let lib_root = root.path().join("lib");
        fill(&lib_root);
        let mut lib = Library::in_memory().unwrap();
        lib.update(&lib_root).unwrap();
        let albums = lib.albums(&Query::default()).unwrap();
        assert!(albums.len() > 1, "the fixture is indexed");
        let dupes = duplicates(&cfg, &albums);
        let others = dupes.iter().flat_map(|d| &d.others);
        others
            .map(|(a, _)| a.dir.file_name().unwrap().to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn albums_without_tags_are_not_copies_of_each_other() {
        for seconds in [2, 8] {
            let spare = spares(|lib| {
                for (album, seconds) in [("One Thing", 2), ("Another Thing", seconds)] {
                    std::fs::create_dir_all(lib.join(album)).unwrap();
                    let path = lib.join(album).join("a.wav");
                    crate::library::tests::wav(&path, 44_100 * seconds);
                }
            });
            assert!(spare.is_empty(), "2 s and {seconds} s: {spare:?}");
        }
    }

    #[test]
    fn a_disc_is_not_a_copy_of_another_disc() {
        let untitled = [("", 2), ("", 2)];
        let numbered = [("Track 1", 2), ("Track 2", 2)];
        let longer = [("Track 1", 8), ("Track 2", 8)];
        for release in [None, Some("release")] {
            for (what, numbers, first, second) in [
                ("no titles", (1, 2), untitled, untitled),
                ("no titles or disc numbers", (0, 0), untitled, untitled),
                ("titles and lengths alike", (1, 2), numbered, numbered),
                ("titles alike, no disc numbers", (0, 0), numbered, longer),
            ] {
                let spare = spares(|lib| {
                    disc(&lib.join("CD1"), numbers.0, release, &first);
                    disc(&lib.join("CD2"), numbers.1, release, &second);
                });
                assert!(spare.is_empty(), "{what}, {release:?}: {spare:?}");
            }
        }
    }

    #[test]
    fn another_version_of_an_album_is_not_a_copy() {
        let vocal = [("Arrakis", 4), ("Dawn", 4)];
        let instrumental = [("Arrakis (Instrumental)", 4), ("Dawn (Instrumental)", 4)];
        for (album, tracks) in [
            ("Untrue", instrumental),
            ("Untrue (Instrumental Version)", vocal),
        ] {
            let spare = spares(|lib| {
                for (dir, album, tracks) in [("x", "Untrue", vocal), ("y", album, tracks)] {
                    disc(&lib.join(dir), 1, None, &tracks);
                    let named = [("album".into(), Some(album.into()))];
                    for n in 1..=tracks.len() {
                        meta::set(&lib.join(dir).join(format!("{n}.wav")), &named).unwrap();
                    }
                }
            });
            assert!(spare.is_empty(), "{album}, {tracks:?}: {spare:?}");
        }
    }

    #[test]
    fn a_title_of_another_version_is_not_close() {
        let close = |a: &str, b: &str| close_titles(&Some(a.into()), &Some(b.into()));
        let mut wrong = Vec::new();
        for (a, b) in [
            ("Song", "Song (Instrumental)"),
            ("Song", "Song (Dub)"),
            ("Song", "Song [Live]"),
            ("Song", "Song (Acapella)"),
            ("Song", "Song (Foo Remix)"),
            ("Song", "Song (Karaoke)"),
            ("Song", "Song (Sped Up)"),
            (
                "Something Quite Long to Say",
                "Something Quite Long to Say Live",
            ),
            (
                "Something Quite Long to Say",
                "Something Quite Long to Say - Dub",
            ),
            ("Song of Love", "Song of Love (Live)"),
            ("Live", "Live (Live)"),
            ("Song (Clean)", "Song (Explicit)"),
            ("Song (Foo Remix)", "Song (Bar Remix)"),
            ("Something Long - Foo Remix", "Something Long - Bar Remix"),
            ("Song (Live at Wembley)", "Song (Live in Paris)"),
            ("Song (Take 1)", "Song (Take 2)"),
            ("Mama Cappuccino", "Mama Cappuccino (A Cappella)"),
        ] {
            if close(a, b) || close(b, a) {
                wrong.push(format!("close: {a} / {b}"));
            }
        }
        for (a, b) in [
            ("Dark Thing", "Dark Ting"),
            ("Dark Thing VIP", "Dark Thing (V.I.P.)"),
            ("Til da Mornin", "Til Da Morning"),
            ("Nite Moves", "Night Moves"),
            ("Rock 'n' Roll", "Rock and Roll"),
            ("Don\u{2019}t Stop", "Dont Stop!"),
            ("Song (Instrumental)", "Song [instrumental]"),
            ("Song (Acapella)", "Song (A Cappella)"),
            ("Song (Foo Remix)", "Song - Foo Rmx"),
            ("Song (Foo Bar's Remix)", "Song (Foo Bars Remix)"),
            ("Live Forever", "Live Forevr"),
            ("Song", "Song (feat. Foo)"),
            ("Song ft. Foo (Dub)", "Song (Dub) [feat. Foo]"),
        ] {
            if !close(a, b) || !close(b, a) {
                wrong.push(format!("not close: {a} / {b}"));
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    #[test]
    fn copies_have_tracks_of_the_same_length() {
        for release in [None, Some("release")] {
            let with = |seconds| {
                spares(|lib| {
                    disc(&lib.join("x"), 1, release, &[("One", 4), ("Two", 4)]);
                    disc(&lib.join("y"), 1, release, &[("One", 4), ("Two", seconds)]);
                })
            };
            assert_eq!(with(4).len(), 1, "{release:?}");
            assert_eq!(with(6).len(), 1, "{release:?}: within the slack");
            assert!(with(9).is_empty(), "{release:?}");
        }
    }

    #[test]
    fn each_track_of_a_copy_is_matched_to_one_of_its_own() {
        let kept = [("Untitled", 4), ("Untitled", 12), ("Other", 4)];
        let with = |seconds| {
            spares(|lib| {
                disc(&lib.join("kept"), 1, Some("release"), &kept);
                let tracks = [("Untitled", 4), ("Untitled", seconds)];
                disc(&lib.join("other"), 1, Some("release"), &tracks);
            })
        };
        assert_eq!(with(12), ["other"]);
        assert!(with(5).is_empty(), "both are like one track of the kept");
    }

    #[tokio::test]
    async fn one_album_under_two_artist_spellings_is_a_duplicate() {
        let group = "Black Sun Empire, State Of Mind";
        assert_eq!(
            dupes_of(&[
                (
                    "x/1.wav",
                    "Black Sun Empire",
                    "Consume The Power",
                    "Arrakis",
                    1
                ),
                (
                    "x/2.wav",
                    "Black Sun Empire",
                    "Consume The Power",
                    "Dawn",
                    2
                ),
                ("y/1.wav", group, "Consume The Power", "Arrakis", 1),
                ("y/2.wav", group, "Consume The Power", "Dawn", 2),
            ]),
            1
        );
    }

    #[tokio::test]
    async fn track_titles_spelled_differently_are_a_duplicate() {
        assert_eq!(
            dupes_of(&[
                ("x/1.wav", "A", "We Do Scorpion Things", "Dark Thing", 1),
                ("x/2.wav", "A", "We Do Scorpion Things", "Til da Mornin", 2),
                ("y/1.wav", "A", "We Do Scorpion Things", "Dark Ting", 1),
                ("y/2.wav", "A", "We Do Scorpion Things", "Til Da Morning", 2),
            ]),
            1
        );
    }

    #[tokio::test]
    async fn same_title_and_length_with_other_tracks_is_not_a_duplicate() {
        assert_eq!(
            dupes_of(&[
                ("x/1.wav", "A", "B", "One", 1),
                ("x/2.wav", "A", "B", "Two", 2),
                ("y/1.wav", "C", "B", "Something Else", 1),
                ("y/2.wav", "C", "B", "Entirely", 2),
            ]),
            0
        );
    }
}
