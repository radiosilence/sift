//! Reading and writing tags.
//!
//! Tags are written through lofty's generic keys, which it maps to each
//! format's native frame — Vorbis comments for FLAC and Ogg, ID3v2 for MP3,
//! atoms for MP4 — so the same [`Tags`] lands correctly everywhere.

use std::path::{Path, PathBuf};
use std::time::Duration;

use lofty::config::{ParseOptions, WriteOptions};
use lofty::file::{AudioFile, TaggedFileExt};
use lofty::ogg::tag::VorbisComments;
use lofty::picture::{MimeType, Picture, PictureType};
use lofty::tag::{Accessor, ItemKey, ItemValue, Tag, TagExt, TagItem, TagType};

#[derive(Debug, thiserror::Error)]
pub enum MetaError {
    #[error("{path}: {source}")]
    Lofty {
        path: PathBuf,
        source: Box<dyn std::error::Error + Send + Sync>,
    },
    #[error("{0}: no tag could be created for this file type")]
    NoTag(PathBuf),
}

const AUDIO: &[&str] = &[
    "flac", "mp3", "m4a", "mp4", "aac", "alac", "ogg", "oga", "opus", "wav", "aiff", "aif", "ape",
    "wv",
];

pub fn is_audio(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| AUDIO.contains(&e.to_ascii_lowercase().as_str()))
}

/// What a file says about itself.
#[derive(Debug, Clone, Default)]
pub struct Track {
    pub path: PathBuf,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub album_artist: Option<String>,
    pub track: Option<u32>,
    pub track_total: Option<u32>,
    pub disc: Option<u32>,
    pub disc_total: Option<u32>,
    pub date: Option<String>,
    pub original_date: Option<String>,
    /// Filed with the compilation template.
    pub compilation: bool,
    pub genre: Option<String>,
    /// Each artist the credit names, as Picard's `ARTISTS` holds them.
    pub artists: Vec<String>,
    pub album_artists: Vec<String>,
    pub mb_recording_id: Option<String>,
    pub mb_track_id: Option<String>,
    pub mb_album_id: Option<String>,
    pub mb_artist_ids: Vec<String>,
    pub mb_album_artist_ids: Vec<String>,
    pub label: Option<String>,
    pub catalog_number: Option<String>,
    pub country: Option<String>,
    pub media: Option<String>,
    pub mb_release_group_id: Option<String>,
    /// The release group's types, as Picard's `RELEASETYPE` holds them:
    /// lower case, the primary type first.
    pub release_types: Vec<String>,
    /// The Discogs release the album was matched to, as a number.
    pub discogs_album_id: Option<String>,
    pub composers: Vec<String>,
    pub conductors: Vec<String>,
    pub duration: Duration,
    /// `FLAC`, `MP3`, `AAC`… as beets' `$format` spells it.
    pub format: String,
    pub bitrate: Option<u32>,
    pub sample_rate: Option<u32>,
    pub bit_depth: Option<u8>,
}

fn lofty<E: std::error::Error + Send + Sync + 'static>(
    path: &Path,
) -> impl FnOnce(E) -> MetaError + '_ {
    move |source| MetaError::Lofty {
        path: path.to_path_buf(),
        source: Box::new(source),
    }
}

/// lofty refuses any tag that would allocate past a global cap, 16 MB by
/// default — small enough that one record with 4000×4000 art in its Vorbis
/// comments fails to parse at all. The cap exists to stop a hostile file
/// exhausting memory, which 256 MB still does. It keeps the cap for each
/// thread, and files are read on many, so this is said before every read.
fn raise_allocation_limit() {
    lofty::config::apply_global_options(
        lofty::config::GlobalOptions::new().allocation_limit(256 * 1024 * 1024),
    );
}

/// Read one file's tags. A corrupt tag can panic inside the parser; that is
/// contained here and reported as this file's error, rather than taking down
/// whatever was reading a whole folder.
pub fn read(path: &Path) -> Result<Track, MetaError> {
    raise_allocation_limit();
    contained(path, || read_inner(path))
}

fn read_inner(path: &Path) -> Result<Track, MetaError> {
    let file = lofty::probe::Probe::open(path)
        .map_err(lofty(path))?
        .options(ParseOptions::new().read_cover_art(false))
        .read()
        .map_err(lofty(path))?;
    let props = file.properties();
    let mut t = Track {
        path: path.to_path_buf(),
        duration: props.duration(),
        // An MP4 carries AAC or ALAC; lofty reports a bit depth only for
        // the lossless one, so that is what tells them apart here.
        format: match (file.file_type(), props.bit_depth()) {
            (lofty::file::FileType::Mp4, Some(_)) => "ALAC",
            (ft, _) => format_name(ft),
        }
        .to_string(),
        bitrate: props.audio_bitrate(),
        sample_rate: props.sample_rate(),
        bit_depth: props.bit_depth(),
        ..Default::default()
    };
    let mut file = file;
    let tag_type = file
        .primary_tag()
        .or_else(|| file.first_tag())
        .map(|t| t.tag_type());
    if let Some(tag) = tag_type.and_then(|t| file.remove(t)) {
        read_tag(&mut t, &tag);
        t.discogs_album_id = discogs_album_id(tag);
    }
    Ok(t)
}

fn read_tag(t: &mut Track, tag: &Tag) {
    let s = |k: ItemKey| {
        tag.get_string(k)
            .map(str::to_string)
            .filter(|v| !v.trim().is_empty())
    };
    t.title = tag.title().map(|c| c.to_string());
    t.artist = tag.artist().map(|c| c.to_string());
    t.album = tag.album().map(|c| c.to_string());
    t.album_artist = s(ItemKey::AlbumArtist);
    // Taggers write 0 for a number they lack, disc 0 for single-disc
    // releases; it means none.
    let some = |n: Option<u32>| n.filter(|n| *n > 0);
    t.track = some(tag.track());
    t.track_total = some(tag.track_total());
    t.disc = some(tag.disk());
    t.disc_total = some(tag.disk_total());
    t.date = s(ItemKey::RecordingDate).or_else(|| s(ItemKey::Year));
    t.original_date = s(ItemKey::OriginalReleaseDate);
    t.compilation = s(ItemKey::FlagCompilation).is_some_and(|v| v == "1");
    t.genre = tag.genre().map(|c| c.to_string());
    let all = |k: ItemKey| {
        tag.get_strings(k)
            .flat_map(|v| v.split('\0'))
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_string)
            .collect::<Vec<_>>()
    };
    t.artists = all(ItemKey::TrackArtists);
    // Vorbis comments may repeat ARTIST itself instead of carrying ARTISTS.
    if t.artists.is_empty() {
        let repeated = all(ItemKey::TrackArtist);
        if repeated.len() > 1 {
            t.artists = repeated;
        }
    }
    t.album_artists = all(ItemKey::AlbumArtists);
    t.composers = all(ItemKey::Composer);
    t.conductors = all(ItemKey::Conductor);
    t.mb_recording_id = s(ItemKey::MusicBrainzRecordingId);
    t.mb_track_id = s(ItemKey::MusicBrainzTrackId);
    t.mb_album_id = s(ItemKey::MusicBrainzReleaseId);
    t.mb_artist_ids = all(ItemKey::MusicBrainzArtistId);
    t.mb_album_artist_ids = all(ItemKey::MusicBrainzReleaseArtistId);
    t.label = s(ItemKey::Label);
    t.catalog_number = s(ItemKey::CatalogNumber);
    t.country = s(ItemKey::ReleaseCountry);
    t.media = s(ItemKey::OriginalMediaType);
    t.mb_release_group_id = s(ItemKey::MusicBrainzReleaseGroupId);
    // One value per type, or several in one value ("album; live").
    t.release_types = all(ItemKey::MusicBrainzReleaseType)
        .iter()
        .flat_map(|v| v.split([';', '/']))
        .map(|v| v.trim().to_lowercase())
        .filter(|v| !v.is_empty())
        .collect();
}

/// The Discogs release id's tag, named after beets' `discogs_albumid`.
/// lofty has no generic key for it, so it is read and written in each
/// format's own tag: a Vorbis comment, an ID3v2 `TXXX` frame, an MP4
/// freeform atom, an APE item. Its name is matched in any case, as taggers
/// match `TXXX` descriptions.
const DISCOGS_ALBUM_ID: &str = "DISCOGS_ALBUMID";

fn itunes(name: &str) -> lofty::mp4::AtomIdent<'_> {
    lofty::mp4::AtomIdent::Freeform {
        mean: "com.apple.iTunes".into(),
        name: name.into(),
    }
}

/// The Discogs release id in `tag`, which lofty keeps among the items it
/// has no generic key for, reachable through the format's own type.
fn discogs_album_id(tag: Tag) -> Option<String> {
    if !tag.has_format_specific_items() {
        return None;
    }
    let id = match tag.tag_type() {
        TagType::VorbisComments => VorbisComments::from(tag)
            .get(DISCOGS_ALBUM_ID)
            .map(str::to_string),
        TagType::Id3v2 => lofty::id3::v2::Id3v2Tag::from(tag)
            .into_iter()
            .find_map(|f| match f {
                lofty::id3::v2::Frame::UserText(f)
                    if f.description.eq_ignore_ascii_case(DISCOGS_ALBUM_ID) =>
                {
                    Some(f.content.into_owned())
                }
                _ => None,
            }),
        TagType::Mp4Ilst => lofty::mp4::Ilst::from(tag)
            .get(&itunes(DISCOGS_ALBUM_ID))
            .and_then(|a| a.data().next().cloned())
            .and_then(|d| match d {
                lofty::mp4::AtomData::UTF8(v) | lofty::mp4::AtomData::UTF16(v) => Some(v),
                _ => None,
            }),
        TagType::Ape => lofty::ape::ApeTag::from(tag)
            .get(DISCOGS_ALBUM_ID)
            .and_then(|i| match i.value() {
                ItemValue::Text(v) => Some(v.clone()),
                _ => None,
            }),
        _ => None,
    };
    id.filter(|v| !v.trim().is_empty())
}

fn format_name(ft: lofty::file::FileType) -> &'static str {
    use lofty::file::FileType as F;
    match ft {
        F::Flac => "FLAC",
        F::Mpeg => "MP3",
        F::Mp4 => "AAC",
        F::Vorbis => "OGG",
        F::Opus => "Opus",
        F::Wav => "WAV",
        F::Aiff => "AIFF",
        F::Ape => "APE",
        F::WavPack => "WavPack",
        _ => "Unknown",
    }
}

/// Everything sift writes. `None` removes the field, so a retag never leaves
/// a stale value from the source behind.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Tags {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub album_artist: String,
    pub track: u32,
    pub track_total: u32,
    pub disc: u32,
    pub disc_total: u32,
    pub date: Option<String>,
    pub original_date: Option<String>,
    pub label: Option<String>,
    pub catalog_number: Option<String>,
    pub country: Option<String>,
    pub media: Option<String>,
    pub compilation: bool,
    pub mb_recording_id: Option<String>,
    pub mb_track_id: Option<String>,
    pub mb_album_id: Option<String>,
    /// Each artist the track's credit names, and the album's, in credit
    /// order: what lets a player list a collaboration under every artist on
    /// it without parsing `artist`. Empty removes the field.
    pub artists: Vec<String>,
    pub album_artists: Vec<String>,
    pub mb_artist_ids: Vec<String>,
    pub mb_album_artist_ids: Vec<String>,
    pub mb_release_group_id: Option<String>,
    /// The release group's types, one value each. Empty removes the field.
    pub release_types: Vec<String>,
    pub discogs_album_id: Option<String>,
    /// Each composer of the track's work, and its conductors, one value
    /// each: written for classical releases ([`crate::classical`]). Empty
    /// leaves the field as the file has it, so a release sift does not
    /// credit this way keeps what another tagger wrote.
    pub composers: Vec<String>,
    pub conductors: Vec<String>,
}

/// Which tags an [`edit`] saves.
#[derive(Clone, Copy)]
enum Scope<'a> {
    /// The primary tag only; any other tag the file carries is left as it is.
    Primary,
    /// The primary tag, with the Discogs release id, which lofty has no
    /// generic key for, set or (`None`) removed as well.
    Written { discogs_album_id: Option<&'a str> },
    /// Every tag the file carries.
    All,
}

/// Change `path`'s tags through `f` without ever leaving the file half
/// written.
///
/// lofty writes in place, and a tag that grows shifts all the audio after
/// it; interrupted, that leaves the audio damaged. So the file is copied
/// beside itself (a clone on APFS, and on Linux filesystems with reflinks),
/// the copy is edited and synced, and it is renamed over the original: a
/// crash leaves one whole file or the other. The copy keeps the original's
/// mode, and its owner where the process may set it. Its modification time
/// is the edit's own unless `keep_mtime`, since the index notices a change
/// by size and modification time.
///
/// A symlink, or a file with more than one hard link, is edited in place
/// instead: the file is shared (a seeding copy, say), and a rename would
/// split it into two files with different tags. Such a file keeps the risk
/// of an interrupted write.
///
/// Just before the rename, the file is checked to be the one copied: one
/// replaced by another edit, or moved away with its album, fails the edit
/// rather than being overwritten or reappearing at the old path. A change
/// in the moment between that check and the rename is not caught.
///
/// Where the folder cannot be written but the file can, there is nowhere
/// to make the copy, and the file is edited in place, as a linked one is.
fn edit(
    path: &Path,
    scope: Scope<'_>,
    keep_mtime: bool,
    f: impl FnOnce(&mut lofty::file::TaggedFile) -> Result<(), MetaError>,
) -> Result<(), MetaError> {
    raise_allocation_limit();
    let link = std::fs::symlink_metadata(path).map_err(lofty(path))?;
    let original = std::fs::metadata(path).map_err(lofty(path))?;
    let mtime = keep_mtime.then(|| original.modified().ok()).flatten();
    #[cfg(unix)]
    let linked = std::os::unix::fs::MetadataExt::nlink(&original) > 1;
    #[cfg(not(unix))]
    let linked = false;
    if linked || link.file_type().is_symlink() {
        // Seeding setups link every file, so this is said once, not per file.
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::warn!(
                "{} is linked from elsewhere; linked files have their tags written in place",
                path.display()
            );
        });
        return contained(path, || edit_at(path, path, scope, mtime, f));
    }
    let tmp = match Scratch::beside(path) {
        Ok(tmp) => tmp,
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| {
                tracing::warn!(
                    "cannot write in {}; files in read-only folders have their tags written in place",
                    path.parent().unwrap_or(path).display()
                );
            });
            return contained(path, || edit_at(path, path, scope, mtime, f));
        }
        Err(e) => return Err(lofty(path)(e)),
    };
    contained(path, || edit_at(&tmp.0, path, scope, mtime, f))?;
    tmp.replace(path, &original)
}

/// `f`, with a panic inside the tag parser or writer reported as this
/// file's error.
fn contained<T>(path: &Path, f: impl FnOnce() -> Result<T, MetaError>) -> Result<T, MetaError> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_or_else(|_| {
        Err(MetaError::Lofty {
            path: path.to_path_buf(),
            source: "the tag library panicked on this file".into(),
        })
    })
}

/// Read `target`, change it through `f` and save it there. Errors name
/// `path`, the file the person knows.
fn edit_at(
    target: &Path,
    path: &Path,
    scope: Scope<'_>,
    mtime: Option<std::time::SystemTime>,
    f: impl FnOnce(&mut lofty::file::TaggedFile) -> Result<(), MetaError>,
) -> Result<(), MetaError> {
    repair_id3v2_languages(target, path)?;
    let mut file = probe(target, path)?.read().map_err(lofty(path))?;
    f(&mut file)?;
    let types: Vec<TagType> = match scope {
        Scope::Primary | Scope::Written { .. } => vec![file.primary_tag_type()],
        Scope::All => file
            .tags()
            .iter()
            .map(|t| t.tag_type())
            .filter(|t| file.tag_support(*t).is_writable())
            .collect(),
    };
    for tag_type in types {
        let tag = file
            .remove(tag_type)
            .ok_or_else(|| MetaError::NoTag(path.to_path_buf()))?;
        let discogs = match scope {
            Scope::Written { discogs_album_id } => Some(discogs_album_id),
            _ => None,
        };
        save(tag, target, discogs).map_err(lofty(path))?;
    }
    if let Some(modified) = mtime {
        std::fs::File::options()
            .write(true)
            .open(target)
            .and_then(|f| f.set_modified(modified))
            .map_err(lofty(path))?;
    }
    Ok(())
}

/// Save `tag` to `target`, with the Discogs release id set or removed when
/// `discogs` is given. A Vorbis comment block always goes through lofty's
/// own type, which keeps the comments lofty has no generic key for
/// (`DISCOGS_ALBUMID`, `ACOUSTID_ID`, anyone's custom fields); saved as a
/// generic tag, it would write only the keys it knows. The other formats'
/// generic save keeps those items itself.
fn save(
    tag: Tag,
    target: &Path,
    discogs: Option<Option<&str>>,
) -> Result<(), lofty::error::FileEncodingError> {
    use lofty::ape::{ApeItem, ApeTag};
    use lofty::id3::v2::Id3v2Tag;
    use lofty::mp4::{Atom, AtomData, Ilst};
    let opts = WriteOptions::default();
    match (tag.tag_type(), discogs) {
        (TagType::VorbisComments, None) => VorbisComments::from(tag).save_to_path(target, opts),
        (TagType::VorbisComments, Some(id)) => {
            let mut vc = VorbisComments::from(tag);
            match id {
                Some(id) => vc.insert(DISCOGS_ALBUM_ID.into(), id.into()),
                // `remove` reorders what is left, which would reverse a
                // repeated `ARTIST`.
                None => {
                    let kept: Vec<_> = vc
                        .take_items()
                        .filter(|(k, _)| !k.eq_ignore_ascii_case(DISCOGS_ALBUM_ID))
                        .collect();
                    for (k, v) in kept {
                        vc.push(k, v);
                    }
                }
            }
            vc.save_to_path(target, opts)
        }
        (TagType::Id3v2, Some(id)) => {
            let mut t = Id3v2Tag::from(tag);
            t.retain(|f| {
                !matches!(f, lofty::id3::v2::Frame::UserText(f)
                    if f.description.eq_ignore_ascii_case(DISCOGS_ALBUM_ID))
            });
            if let Some(id) = id {
                t.insert_user_text(DISCOGS_ALBUM_ID.into(), id.into());
            }
            t.save_to_path(target, opts)
        }
        (TagType::Mp4Ilst, Some(id)) => {
            let mut t = Ilst::from(tag);
            // `insert` adds to an atom already there rather than replace it.
            t.remove(&itunes(DISCOGS_ALBUM_ID)).for_each(drop);
            if let Some(id) = id {
                t.insert(Atom::new(
                    itunes(DISCOGS_ALBUM_ID),
                    AtomData::UTF8(id.into()),
                ));
            }
            t.save_to_path(target, opts)
        }
        (TagType::Ape, Some(id)) => {
            let mut t = ApeTag::from(tag);
            t.remove(DISCOGS_ALBUM_ID);
            if let Some(id) = id
                && let Ok(item) = ApeItem::new(DISCOGS_ALBUM_ID.into(), ItemValue::Text(id.into()))
            {
                t.insert(item);
            }
            t.save_to_path(target, opts)
        }
        _ => tag.save_to_path(target, opts),
    }
}

/// `target` opened as lofty would open `path`: a scratch copy's name says
/// nothing of its type, and lofty takes the type from the extension.
fn probe(
    target: &Path,
    path: &Path,
) -> Result<lofty::probe::Probe<std::io::BufReader<std::fs::File>>, MetaError> {
    let probe = lofty::probe::Probe::open(target).map_err(lofty(path))?;
    Ok(match lofty::file::FileType::from_path(path) {
        Some(ft) => probe.set_file_type(ft),
        None => probe,
    })
}

/// A copy of a file beside it, removed when dropped unless it has replaced
/// the original.
struct Scratch(PathBuf);

impl Scratch {
    fn beside(path: &Path) -> std::io::Result<Self> {
        let tmp = crate::paths::scratch_beside(path);
        // Not claimed with `create_new` first: copying onto an existing
        // file stops macOS cloning it.
        let scratch = Self(tmp);
        std::fs::copy(path, &scratch.0)?;
        Ok(scratch)
    }

    /// Sync the copy and rename it over `path`.
    fn replace(mut self, path: &Path, original: &std::fs::Metadata) -> Result<(), MetaError> {
        // Opened to write: Windows flushes a file only through a handle
        // that may write to it.
        let file = std::fs::OpenOptions::new()
            .write(true)
            .open(&self.0)
            .map_err(lofty(path))?;
        // Copies belong to whoever made them; best effort, as only root may
        // give a file away, though the group alone may still be set.
        #[cfg(unix)]
        {
            use std::os::unix::fs::{MetadataExt, fchown};
            if fchown(&file, Some(original.uid()), Some(original.gid())).is_err() {
                let _ = fchown(&file, None, Some(original.gid()));
            }
        }
        file.sync_all().map_err(lofty(path))?;
        // The file must still be the one that was copied: one replaced by
        // another edit, or moved away with its album, is not overwritten.
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let same = std::fs::metadata(path)
                .is_ok_and(|now| (now.dev(), now.ino()) == (original.dev(), original.ino()));
            if !same {
                return Err(MetaError::Lofty {
                    path: path.to_path_buf(),
                    source: "the file was replaced or moved while its tags were being written"
                        .into(),
                });
            }
        }
        #[cfg(not(unix))]
        let _ = original;
        std::fs::rename(&self.0, path).map_err(lofty(path))?;
        self.0 = PathBuf::new();
        if let Some(dir) = path.parent()
            && let Ok(dir) = std::fs::File::open(dir)
        {
            let _ = dir.sync_all();
        }
        Ok(())
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if self.0.as_os_str().is_empty() {
            return;
        }
        let _ = std::fs::remove_file(&self.0);
    }
}

/// The file's primary tag, created if it has none.
fn primary<'a>(
    file: &'a mut lofty::file::TaggedFile,
    path: &Path,
) -> Result<&'a mut Tag, MetaError> {
    let tag_type = file.primary_tag_type();
    if file.tag(tag_type).is_none() {
        file.insert_tag(Tag::new(tag_type));
    }
    file.tag_mut(tag_type)
        .ok_or_else(|| MetaError::NoTag(path.to_path_buf()))
}

/// Write `tags` (and a front cover, if given) into `path`, replacing
/// whatever was there. With `preserve_mtime`, the file's modification time
/// is restored afterwards, as beets' `importadded` plugin: retagging on
/// import should not make an old file look newly changed.
pub fn write(
    path: &Path,
    tags: &Tags,
    cover: Option<&[u8]>,
    preserve_mtime: bool,
) -> Result<(), MetaError> {
    let scope = Scope::Written {
        discogs_album_id: tags.discogs_album_id.as_deref(),
    };
    edit(path, scope, preserve_mtime, |file| {
        write_tags(primary(file, path)?, tags, cover);
        Ok(())
    })
}

/// [`write`] into `target`, a copy on its way to `path`, read as `path`'s
/// type. The copy is written in place: it is not yet anyone's file, so an
/// interrupted write leaves only a copy to discard.
pub(crate) fn write_at(
    target: &Path,
    path: &Path,
    tags: &Tags,
    cover: Option<&[u8]>,
) -> Result<(), MetaError> {
    raise_allocation_limit();
    let scope = Scope::Written {
        discogs_album_id: tags.discogs_album_id.as_deref(),
    };
    contained(path, || {
        edit_at(target, path, scope, None, |file| {
            write_tags(primary(file, path)?, tags, cover);
            Ok(())
        })
    })
}

fn write_tags(tag: &mut Tag, tags: &Tags, cover: Option<&[u8]>) {
    tag.set_title(tags.title.clone());
    tag.set_artist(tags.artist.clone());
    tag.set_album(tags.album.clone());
    tag.insert_text(ItemKey::AlbumArtist, tags.album_artist.clone());
    tag.set_track(tags.track);
    tag.set_track_total(tags.track_total);
    tag.set_disk(tags.disc);
    tag.set_disk_total(tags.disc_total);
    let optional = [
        (ItemKey::RecordingDate, &tags.date),
        (ItemKey::OriginalReleaseDate, &tags.original_date),
        (ItemKey::Label, &tags.label),
        (ItemKey::CatalogNumber, &tags.catalog_number),
        (ItemKey::ReleaseCountry, &tags.country),
        (ItemKey::OriginalMediaType, &tags.media),
        (ItemKey::MusicBrainzRecordingId, &tags.mb_recording_id),
        (ItemKey::MusicBrainzTrackId, &tags.mb_track_id),
        (ItemKey::MusicBrainzReleaseId, &tags.mb_album_id),
        (
            ItemKey::MusicBrainzReleaseGroupId,
            &tags.mb_release_group_id,
        ),
    ];
    tag.remove_key(ItemKey::Year);
    for (key, value) in optional {
        tag.remove_key(key);
        if let Some(v) = value {
            tag.insert_text(key, v.clone());
        }
    }
    set_credits(
        tag,
        &Credits {
            artists: &tags.artists,
            album_artists: &tags.album_artists,
            artist_ids: &tags.mb_artist_ids,
            album_artist_ids: &tags.mb_album_artist_ids,
        },
        false,
    );
    set_release_types(tag, &tags.release_types);
    for (key, values) in [
        (ItemKey::Composer, &tags.composers),
        (ItemKey::Conductor, &tags.conductors),
    ] {
        if !values.is_empty() {
            tag.remove_key(key);
            for v in values {
                tag.push(TagItem::new(key, ItemValue::Text(v.clone())));
            }
        }
    }
    tag.remove_key(ItemKey::FlagCompilation);
    if tags.compilation {
        tag.insert_text(ItemKey::FlagCompilation, "1".into());
    }
    if let Some(data) = cover {
        // MP4 has no picture types: lofty reads every `covr` as `Other`, so
        // only removing them all stops a rewrite adding another copy.
        if tag.tag_type() == TagType::Mp4Ilst {
            while !tag.pictures().is_empty() {
                tag.remove_picture(0);
            }
        } else {
            tag.remove_picture_type(PictureType::CoverFront);
        }
        tag.push_picture(front_cover(data));
    }
}

/// The multi-valued artist fields, each written one value per item: repeated
/// Vorbis comments, a null-separated ID3v2.4 `TXXX`, repeated MP4 atoms.
pub struct Credits<'a> {
    pub artists: &'a [String],
    pub album_artists: &'a [String],
    pub artist_ids: &'a [String],
    pub album_artist_ids: &'a [String],
}

/// With `keep_unset`, a list of names given no values is left as it is
/// rather than removed, and so are its ids. Ids are rewritten whenever their
/// names are, so names written without ids leave none behind that named the
/// old credit.
fn set_credits(tag: &mut Tag, credits: &Credits, keep_unset: bool) {
    for (key, values, names) in [
        (ItemKey::TrackArtists, credits.artists, credits.artists),
        (
            ItemKey::AlbumArtists,
            credits.album_artists,
            credits.album_artists,
        ),
        (
            ItemKey::MusicBrainzArtistId,
            credits.artist_ids,
            credits.artists,
        ),
        (
            ItemKey::MusicBrainzReleaseArtistId,
            credits.album_artist_ids,
            credits.album_artists,
        ),
    ] {
        if keep_unset && names.is_empty() {
            continue;
        }
        tag.remove_key(key);
        for v in values {
            tag.push(TagItem::new(key, ItemValue::Text(v.clone())));
        }
    }
}

/// One `RELEASETYPE` value per type, as Picard writes them.
fn set_release_types(tag: &mut Tag, types: &[String]) {
    tag.remove_key(ItemKey::MusicBrainzReleaseType);
    for t in types {
        tag.push(TagItem::new(
            ItemKey::MusicBrainzReleaseType,
            ItemValue::Text(t.clone()),
        ));
    }
}

/// Write only the multi-valued artist fields given values, leaving every
/// other tag as it is: for crediting each artist on files already filed.
pub fn write_credits(path: &Path, credits: &Credits) -> Result<(), MetaError> {
    apply(
        path,
        &Edit {
            credits: Some(credits),
            ..Edit::default()
        },
    )
}

/// Changes to a file's primary tag, made by [`apply`] in one write. Each is
/// left out when unset, and every other tag stays as it is.
#[derive(Default)]
pub struct Edit<'a> {
    /// Only the lists given values are written, as [`write_credits`].
    pub credits: Option<&'a Credits<'a>>,
    /// Track gain, then album gain.
    pub replaygain: Option<(crate::replaygain::Gain, crate::replaygain::Gain)>,
    /// As [`set`].
    pub changes: &'a [Change],
    pub lyrics: Option<&'a str>,
    pub release_types: Option<&'a [String]>,
}

/// Make every change in `e` to `path` in one write.
pub fn apply(path: &Path, e: &Edit) -> Result<(), MetaError> {
    edit(path, Scope::Primary, false, |file| {
        let tag = primary(file, path)?;
        if let Some((track, album)) = e.replaygain {
            for (key, value) in [
                (ItemKey::ReplayGainTrackGain, format!("{:.2} dB", track.db)),
                (ItemKey::ReplayGainTrackPeak, format!("{:.6}", track.peak)),
                (ItemKey::ReplayGainAlbumGain, format!("{:.2} dB", album.db)),
                (ItemKey::ReplayGainAlbumPeak, format!("{:.6}", album.peak)),
            ] {
                tag.remove_key(key);
                tag.insert_text(key, value);
            }
        }
        set_tag(tag, e.changes);
        // After the changes: an artist change settles a repeated `ARTIST`
        // into `ARTISTS`, which would otherwise undo the credits.
        if let Some(credits) = e.credits {
            set_credits(tag, credits, true);
        }
        if let Some(lyrics) = e.lyrics {
            tag.remove_key(ItemKey::Lyrics);
            tag.insert_text(ItemKey::Lyrics, lyrics.to_string());
        }
        if let Some(types) = e.release_types {
            set_release_types(tag, types);
        }
        Ok(())
    })
}

/// A field to set, by its beets name, or to clear with `None`.
pub type Change = (String, Option<String>);

/// A field `modify` can change, by its beets name.
pub const EDITABLE: &[&str] = &[
    "title",
    "artist",
    "album",
    "albumartist",
    "track",
    "tracktotal",
    "disc",
    "disctotal",
    "date",
    "year",
    "original_date",
    "genre",
    "label",
    "catalognum",
    "comp",
    "artists",
    "albumartists",
    "albumtypes",
];

/// Release types as typed, "; " between them, folded as they are written.
fn release_type_list(value: Option<&str>) -> Vec<String> {
    split_list(value)
        .into_iter()
        .map(|t| t.to_lowercase())
        .collect()
}

/// A list field as typed: names separated by "; ".
fn split_list(value: Option<&str>) -> Vec<String> {
    value
        .unwrap_or_default()
        .split(';')
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string)
        .collect()
}

impl Track {
    /// A field [`set`] can change, by its beets name, as the file has it.
    pub fn field(&self, name: &str) -> Option<String> {
        let num = |n: Option<u32>| n.map(|n| n.to_string());
        match name {
            "title" => self.title.clone(),
            "artist" => self.artist.clone(),
            "album" => self.album.clone(),
            "albumartist" => self.album_artist.clone(),
            "track" => num(self.track),
            "tracktotal" => num(self.track_total),
            "disc" => num(self.disc),
            "disctotal" => num(self.disc_total),
            "date" | "year" => self.date.clone(),
            "original_date" => self.original_date.clone(),
            "genre" => self.genre.clone(),
            "label" => self.label.clone(),
            "catalognum" => self.catalog_number.clone(),
            "comp" => self.compilation.then(|| "1".to_string()),
            "artists" => (!self.artists.is_empty()).then(|| self.artists.join("; ")),
            "albumartists" => {
                (!self.album_artists.is_empty()).then(|| self.album_artists.join("; "))
            }
            "albumtypes" => (!self.release_types.is_empty()).then(|| self.release_types.join("; ")),
            _ => None,
        }
    }

    /// The track as it would read after [`write`] with `tags`.
    pub fn written(&self, tags: &Tags) -> Track {
        let text = |s: &str| (!s.is_empty()).then(|| s.to_string());
        let num = |n: u32| (n > 0).then_some(n);
        // An empty value is written, but reads as none.
        let opt = |o: &Option<String>| o.clone().filter(|v| !v.trim().is_empty());
        Track {
            title: text(&tags.title),
            artist: text(&tags.artist),
            album: text(&tags.album),
            album_artist: text(&tags.album_artist),
            track: num(tags.track),
            track_total: num(tags.track_total),
            disc: num(tags.disc),
            disc_total: num(tags.disc_total),
            date: opt(&tags.date),
            original_date: opt(&tags.original_date),
            label: opt(&tags.label),
            catalog_number: opt(&tags.catalog_number),
            country: opt(&tags.country),
            media: opt(&tags.media),
            compilation: tags.compilation,
            mb_recording_id: opt(&tags.mb_recording_id),
            mb_track_id: opt(&tags.mb_track_id),
            mb_album_id: opt(&tags.mb_album_id),
            artists: tags.artists.clone(),
            album_artists: tags.album_artists.clone(),
            mb_artist_ids: tags.mb_artist_ids.clone(),
            mb_album_artist_ids: tags.mb_album_artist_ids.clone(),
            mb_release_group_id: opt(&tags.mb_release_group_id),
            release_types: tags.release_types.clone(),
            discogs_album_id: opt(&tags.discogs_album_id),
            composers: if tags.composers.is_empty() {
                self.composers.clone()
            } else {
                tags.composers.clone()
            },
            conductors: if tags.conductors.is_empty() {
                self.conductors.clone()
            } else {
                tags.conductors.clone()
            },
            ..self.clone()
        }
    }

    /// The track as it would read after [`set`] with `changes`: for working
    /// out what an edit changes ([`diff`]) and where it files an album
    /// before making it. Setting `artist` keeps the artist list; setting or
    /// clearing `artists` drops its MusicBrainz ids.
    pub fn apply(&mut self, changes: &[Change]) {
        for (field, value) in changes {
            let number = || value.as_deref().and_then(|v| v.parse::<u32>().ok());
            match field.as_str() {
                "title" => self.title = value.clone(),
                "artist" => self.artist = value.clone(),
                "album" => self.album = value.clone(),
                "albumartist" => self.album_artist = value.clone(),
                "track" => self.track = number(),
                "tracktotal" => self.track_total = number(),
                "disc" => self.disc = number(),
                "disctotal" => self.disc_total = number(),
                "date" | "year" => self.date = value.clone(),
                "original_date" => self.original_date = value.clone(),
                "genre" => self.genre = value.clone(),
                "label" => self.label = value.clone(),
                "catalognum" => self.catalog_number = value.clone(),
                "comp" => {
                    self.compilation = value.as_deref().is_some_and(|v| v == "1" || v == "true")
                }
                "artists" => {
                    self.artists = split_list(value.as_deref());
                    self.mb_artist_ids.clear();
                }
                "albumartists" => {
                    self.album_artists = split_list(value.as_deref());
                    self.mb_album_artist_ids.clear();
                }
                "albumtypes" => self.release_types = release_type_list(value.as_deref()),
                _ => {}
            }
        }
    }
}

/// One field a write would change in a file, by the name a person reads.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct TagChange {
    pub field: &'static str,
    pub old: Option<String>,
    pub new: Option<String>,
}

/// Whether [`write`] with `tags` and `cover` would leave `path` reading as
/// it does now, judged from a fresh read of its primary tag: a file whose
/// tags live in another tag type (an MP3 with only APEv2) is not, since the
/// write would create the primary one. With a cover, the file must carry
/// exactly that front cover (in MP4, which has no picture types, exactly
/// that picture). A file that cannot be read is not.
pub fn unchanged(path: &Path, tags: &Tags, cover: Option<&[u8]>) -> bool {
    unchanged_at(path, path, tags, cover)
}

/// [`unchanged`] for `target`, read as `path`'s type: a copy on its way to
/// `path`, whose own name says nothing of its type.
pub(crate) fn unchanged_at(target: &Path, path: &Path, tags: &Tags, cover: Option<&[u8]>) -> bool {
    raise_allocation_limit();
    let read = contained(path, || {
        probe(target, path)?
            .options(ParseOptions::new().read_cover_art(cover.is_some()))
            .read()
            .map_err(lofty(path))
    });
    let Ok(file) = read else {
        return false;
    };
    let Some(tag) = file.tag(file.primary_tag_type()) else {
        return false;
    };
    let mut now = Track::default();
    read_tag(&mut now, tag);
    if !changes(&now, tags).is_empty() {
        return false;
    }
    let Some(cover) = cover else {
        return true;
    };
    // MP4 has no picture types; there, every picture is the cover.
    let mp4 = tag.tag_type() == TagType::Mp4Ilst;
    let mut fronts = tag
        .pictures()
        .iter()
        .filter(|p| mp4 || p.pic_type() == PictureType::CoverFront);
    fronts.next().is_some_and(|p| p.data() == cover) && fronts.next().is_none()
}

/// Every field [`write`] with `new` would change in a file that reads as
/// `old`.
pub fn changes(old: &Track, new: &Tags) -> Vec<TagChange> {
    diff(old, &old.written(new))
}

/// Every tag field that differs between a file read as `old` and as `new`:
/// for a hand edit, `new` is `old` after [`Track::apply`]. Lists are
/// compared whole and shown joined by "; ".
pub fn diff(old: &Track, new: &Track) -> Vec<TagChange> {
    let num = |n: Option<u32>| n.map(|n| n.to_string());
    let list = |v: &[String]| (!v.is_empty()).then(|| v.join("; "));
    let flag = |b: bool| b.then(|| "1".to_string());
    let pairs: Vec<(&'static str, Option<String>, Option<String>)> = vec![
        ("title", old.title.clone(), new.title.clone()),
        ("artist", old.artist.clone(), new.artist.clone()),
        ("album", old.album.clone(), new.album.clone()),
        (
            "albumartist",
            old.album_artist.clone(),
            new.album_artist.clone(),
        ),
        ("track", num(old.track), num(new.track)),
        ("tracktotal", num(old.track_total), num(new.track_total)),
        ("disc", num(old.disc), num(new.disc)),
        ("disctotal", num(old.disc_total), num(new.disc_total)),
        ("date", old.date.clone(), new.date.clone()),
        (
            "original_date",
            old.original_date.clone(),
            new.original_date.clone(),
        ),
        ("genre", old.genre.clone(), new.genre.clone()),
        ("label", old.label.clone(), new.label.clone()),
        (
            "catalognum",
            old.catalog_number.clone(),
            new.catalog_number.clone(),
        ),
        ("country", old.country.clone(), new.country.clone()),
        ("media", old.media.clone(), new.media.clone()),
        ("comp", flag(old.compilation), flag(new.compilation)),
        ("artists", list(&old.artists), list(&new.artists)),
        (
            "albumartists",
            list(&old.album_artists),
            list(&new.album_artists),
        ),
        (
            "mb_trackid",
            old.mb_recording_id.clone(),
            new.mb_recording_id.clone(),
        ),
        (
            "mb_releasetrackid",
            old.mb_track_id.clone(),
            new.mb_track_id.clone(),
        ),
        (
            "mb_albumid",
            old.mb_album_id.clone(),
            new.mb_album_id.clone(),
        ),
        (
            "mb_artistids",
            list(&old.mb_artist_ids),
            list(&new.mb_artist_ids),
        ),
        (
            "mb_albumartistids",
            list(&old.mb_album_artist_ids),
            list(&new.mb_album_artist_ids),
        ),
        (
            "mb_releasegroupid",
            old.mb_release_group_id.clone(),
            new.mb_release_group_id.clone(),
        ),
        (
            "albumtypes",
            list(&old.release_types),
            list(&new.release_types),
        ),
        (
            "discogs_albumid",
            old.discogs_album_id.clone(),
            new.discogs_album_id.clone(),
        ),
        ("composer", list(&old.composers), list(&new.composers)),
        ("conductor", list(&old.conductors), list(&new.conductors)),
    ];
    pairs
        .into_iter()
        .filter(|(_, o, n)| o != n)
        .map(|(field, old, new)| TagChange { field, old, new })
        .collect()
}

/// Set or clear only the named fields in `path`, leaving every other tag as
/// it is. [`write`] replaces everything sift knows about, which is right for
/// an import and wrong for correcting one field of a filed album.
pub fn set(path: &Path, changes: &[Change]) -> Result<(), MetaError> {
    apply(
        path,
        &Edit {
            changes,
            ..Edit::default()
        },
    )
}

fn set_tag(tag: &mut Tag, changes: &[Change]) {
    for (field, value) in changes {
        let number = || value.as_deref().and_then(|v| v.parse::<u32>().ok());
        if matches!(field.as_str(), "artist" | "artists") {
            settle_repeated_artist(tag);
        }
        match field.as_str() {
            "track" => match number() {
                Some(n) => tag.set_track(n),
                None => tag.remove_track(),
            },
            "tracktotal" => match number() {
                Some(n) => tag.set_track_total(n),
                None => tag.remove_track_total(),
            },
            "disc" => match number() {
                Some(n) => tag.set_disk(n),
                None => tag.remove_disk(),
            },
            "disctotal" => match number() {
                Some(n) => tag.set_disk_total(n),
                None => tag.remove_disk_total(),
            },
            "comp" => {
                tag.remove_key(ItemKey::FlagCompilation);
                if value.as_deref().is_some_and(|v| v == "1" || v == "true") {
                    tag.insert_text(ItemKey::FlagCompilation, "1".into());
                }
            }
            // A list of artists, "; " between them. Their MusicBrainz ids
            // go with them: ids for the old names would no longer line up.
            "artists" | "albumartists" => {
                let (names, ids) = if field == "artists" {
                    (ItemKey::TrackArtists, ItemKey::MusicBrainzArtistId)
                } else {
                    (ItemKey::AlbumArtists, ItemKey::MusicBrainzReleaseArtistId)
                };
                tag.remove_key(names);
                tag.remove_key(ids);
                for v in split_list(value.as_deref()) {
                    tag.push(TagItem::new(names, ItemValue::Text(v)));
                }
            }
            "albumtypes" => set_release_types(tag, &release_type_list(value.as_deref())),
            name => {
                let key = match name {
                    "title" => ItemKey::TrackTitle,
                    "artist" => ItemKey::TrackArtist,
                    "album" => ItemKey::AlbumTitle,
                    "albumartist" => ItemKey::AlbumArtist,
                    "date" | "year" => ItemKey::RecordingDate,
                    "original_date" => ItemKey::OriginalReleaseDate,
                    "genre" => ItemKey::Genre,
                    "label" => ItemKey::Label,
                    "catalognum" => ItemKey::CatalogNumber,
                    _ => continue,
                };
                tag.remove_key(key);
                // `read` falls back to the year, so a date set or cleared
                // leaves none behind.
                if matches!(name, "year" | "date") {
                    tag.remove_key(ItemKey::Year);
                }
                if let Some(v) = value {
                    tag.insert_text(key, v.clone());
                }
            }
        }
    }
}

/// [`read`] takes a repeated `ARTIST` as the artist list when there is no
/// `ARTISTS`. Before either is changed, the list moves to `ARTISTS` and
/// `ARTIST` keeps its first value, which reads the same: setting one then
/// leaves the other as it read, and clearing the list clears it.
fn settle_repeated_artist(tag: &mut Tag) {
    let repeated: Vec<String> = tag
        .get_strings(ItemKey::TrackArtist)
        .flat_map(|v| v.split('\0'))
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string)
        .collect();
    if repeated.len() < 2 {
        return;
    }
    let listed = tag
        .get_strings(ItemKey::TrackArtists)
        .any(|v| v.split('\0').any(|v| !v.trim().is_empty()));
    if !listed {
        tag.remove_key(ItemKey::TrackArtists);
        for v in &repeated {
            tag.push(TagItem::new(
                ItemKey::TrackArtists,
                ItemValue::Text(v.clone()),
            ));
        }
    }
    tag.remove_key(ItemKey::TrackArtist);
    tag.insert_text(ItemKey::TrackArtist, repeated[0].clone());
}

/// Write ReplayGain track and album gain, leaving every other tag alone.
pub fn set_replaygain(
    path: &Path,
    track: crate::replaygain::Gain,
    album: crate::replaygain::Gain,
) -> Result<(), MetaError> {
    apply(
        path,
        &Edit {
            replaygain: Some((track, album)),
            ..Edit::default()
        },
    )
}

/// Write lyrics, leaving every other tag alone.
pub fn set_lyrics(path: &Path, lyrics: &str) -> Result<(), MetaError> {
    apply(
        path,
        &Edit {
            lyrics: Some(lyrics),
            ..Edit::default()
        },
    )
}

/// `path`'s tags without its pictures, for a question about the tags alone:
/// cover art is most of a tag's bytes. A parser panic reads as no tags.
fn tags_only(path: &Path) -> Option<lofty::file::TaggedFile> {
    raise_allocation_limit();
    std::panic::catch_unwind(|| {
        lofty::probe::Probe::open(path)
            .ok()?
            .options(ParseOptions::new().read_cover_art(false))
            .read()
            .ok()
    })
    .ok()
    .flatten()
}

/// Whether `path` already carries lyrics.
pub fn has_lyrics(path: &Path) -> bool {
    tags_only(path).is_some_and(|f| {
        f.primary_tag().or_else(|| f.first_tag()).is_some_and(|t| {
            t.get_string(ItemKey::Lyrics)
                .is_some_and(|l| !l.trim().is_empty())
        })
    })
}

/// Whether `path` already carries an album gain.
pub fn has_album_gain(path: &Path) -> bool {
    tags_only(path).is_some_and(|f| {
        f.primary_tag()
            .or_else(|| f.first_tag())
            .is_some_and(|t| t.get_string(ItemKey::ReplayGainAlbumGain).is_some())
    })
}

pub fn embedded_cover(path: &Path) -> Option<Vec<u8>> {
    raise_allocation_limit();
    let file = std::panic::catch_unwind(|| lofty::read_from_path(path).ok())
        .ok()
        .flatten()?;
    let tag = file.primary_tag().or_else(|| file.first_tag())?;
    let pic = tag
        .pictures()
        .iter()
        .find(|p| p.pic_type() == PictureType::CoverFront)
        .or_else(|| tag.pictures().first())?;
    Some(pic.data().to_vec())
}

fn front_cover(data: &[u8]) -> Picture {
    let mime = if data.starts_with(&[0x89, b'P', b'N', b'G']) {
        MimeType::Png
    } else {
        MimeType::Jpeg
    };
    Picture::unchecked(data.to_vec())
        .pic_type(PictureType::CoverFront)
        .mime_type(mime)
        .build()
}

/// A picture embedded in a file's tags.
#[derive(Debug, Clone, PartialEq)]
pub struct Embedded {
    /// What the picture is for, as lofty names it: `CoverFront`, `Other`, …
    pub kind: String,
    pub mime: Option<String>,
    pub bytes: usize,
    /// Read from the image itself; absent when it cannot be decoded.
    pub width: Option<u32>,
    pub height: Option<u32>,
}

/// Every picture embedded in `path`, from every tag it carries.
pub fn pictures(path: &Path) -> Result<Vec<Embedded>, MetaError> {
    raise_allocation_limit();
    let file = contained(path, || lofty::read_from_path(path).map_err(lofty(path)))?;
    Ok(file
        .tags()
        .iter()
        .flat_map(|t| t.pictures())
        .map(|p| {
            let size = image::ImageReader::new(std::io::Cursor::new(p.data()))
                .with_guessed_format()
                .ok()
                .and_then(|r| r.into_dimensions().ok());
            Embedded {
                kind: format!("{:?}", p.pic_type()),
                mime: p.mime_type().map(|m| m.as_str().to_string()),
                bytes: p.data().len(),
                width: size.map(|(w, _)| w),
                height: size.map(|(_, h)| h),
            }
        })
        .collect())
}

/// Give every ID3v2 lyrics and comment frame in `target` whose language is
/// not three ASCII letters the unknown language, `XXX`. Some taggers write
/// a language of zero bytes; lofty reads such frames but refuses to write
/// them back, and keeps them out of reach of the generic tag, so every
/// change to the file would otherwise fail. Only MPEG files are checked,
/// and the file is written only when a frame needs repair. Errors name
/// `path`.
fn repair_id3v2_languages(target: &Path, path: &Path) -> Result<(), MetaError> {
    use lofty::id3::v2::Frame;
    use lofty::mpeg::MpegFile;
    use lofty::tag::items::UNKNOWN_LANGUAGE;
    let is_mpeg = probe(target, path)?
        .guess_file_type()
        .map_err(lofty(path))?
        .file_type()
        == Some(lofty::file::FileType::Mpeg);
    if !is_mpeg {
        return Ok(());
    }
    let mut file = std::fs::File::open(target).map_err(lofty(path))?;
    let mut mpeg = MpegFile::read_from(&mut file, ParseOptions::new()).map_err(lofty(path))?;
    let Some(tag) = mpeg.id3v2_mut() else {
        return Ok(());
    };
    let mut repaired = false;
    tag.retain_mut(|frame| {
        let language = match frame {
            Frame::Comment(f) => &mut f.language,
            Frame::UnsynchronizedText(f) => &mut f.language,
            _ => return true,
        };
        if !language.iter().all(u8::is_ascii_alphabetic) {
            *language = UNKNOWN_LANGUAGE;
            repaired = true;
        }
        true
    });
    if repaired {
        tag.save_to_path(target, WriteOptions::default())
            .map_err(lofty(path))?;
    }
    Ok(())
}

/// Remove every picture embedded in `path`, from every tag, leaving the rest
/// of the tags alone.
pub fn remove_pictures(path: &Path) -> Result<(), MetaError> {
    replace_pictures(path, None)
}

/// Make `cover` the only picture embedded in `path`, as its front cover.
pub fn set_cover(path: &Path, cover: &[u8]) -> Result<(), MetaError> {
    replace_pictures(path, Some(cover))
}

fn replace_pictures(path: &Path, cover: Option<&[u8]>) -> Result<(), MetaError> {
    edit(path, Scope::All, false, |file| {
        let types: Vec<_> = file.tags().iter().map(|t| t.tag_type()).collect();
        for t in types {
            if let Some(tag) = file.tag_mut(t) {
                while !tag.pictures().is_empty() {
                    tag.remove_picture(0);
                }
            }
        }
        if let Some(data) = cover {
            primary(file, path)?.push_picture(front_cover(data));
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_fields_that_differ_are_changes() {
        let old = Track {
            title: Some("Kenneth".into()),
            artist: Some("R.E.M.".into()),
            track: Some(1),
            artists: vec!["R.E.M.".into()],
            ..Default::default()
        };
        let new = Tags {
            title: "What's the Frequency, Kenneth?".into(),
            artist: "R.E.M.".into(),
            track: 1,
            artists: vec!["R.E.M.".into()],
            mb_album_id: Some("rel".into()),
            ..Default::default()
        };
        let fields: Vec<_> = changes(&old, &new).iter().map(|c| c.field).collect();
        assert_eq!(fields, ["title", "mb_albumid"]);
    }

    #[test]
    fn an_edit_applies_as_set_would_write_it() {
        let mut t = Track::default();
        t.apply(&[
            ("album".into(), Some("Monster".into())),
            ("track".into(), Some("3".into())),
            ("comp".into(), Some("1".into())),
            ("genre".into(), None),
        ]);
        assert_eq!(t.field("album").as_deref(), Some("Monster"));
        assert_eq!(t.field("track").as_deref(), Some("3"));
        assert_eq!(t.field("comp").as_deref(), Some("1"));
        assert_eq!(t.field("genre"), None);
    }

    /// An MP3 whose ID3v2.3 tag holds one lyrics frame with a language of
    /// zero bytes, followed by a few silent MPEG frames.
    fn mp3_with_zero_language_lyrics(dir: &Path) -> PathBuf {
        let body: &[u8] = b"\x00\x00\x00\x00\x00words";
        let mut frame = b"USLT".to_vec();
        frame.extend_from_slice(&(body.len() as u32).to_be_bytes());
        frame.extend_from_slice(&[0, 0]);
        frame.extend_from_slice(body);
        let mut bytes = b"ID3\x03\x00\x00".to_vec();
        bytes.extend_from_slice(&[0, 0, 0, frame.len() as u8]);
        bytes.extend_from_slice(&frame);
        for _ in 0..8 {
            bytes.extend_from_slice(&[0xFF, 0xFB, 0x90, 0x64]);
            bytes.extend_from_slice(&[0; 413]);
        }
        let path = dir.join("track.mp3");
        std::fs::write(&path, bytes).unwrap();
        path
    }

    #[test]
    fn a_file_whose_lyrics_have_a_language_of_zero_bytes_can_be_written() {
        let dir = tempfile::tempdir().unwrap();
        let path = mp3_with_zero_language_lyrics(dir.path());
        remove_pictures(&path).unwrap();
        let mut file = std::fs::File::open(&path).unwrap();
        let mpeg = lofty::mpeg::MpegFile::read_from(&mut file, ParseOptions::new()).unwrap();
        let lyrics: Vec<_> = mpeg.id3v2().unwrap().unsync_text().collect();
        assert_eq!(lyrics.len(), 1);
        assert_eq!(&lyrics[0].language, b"XXX");
        assert_eq!(lyrics[0].content, "words");
    }

    #[test]
    fn a_tag_past_the_cap_of_lofty_is_read_on_every_thread() {
        let chunk = |name: &[u8; 4], content: &[u8]| {
            let size = (content.len() as u32).to_le_bytes();
            [name.as_slice(), &size, content].concat()
        };
        let mut title = b"The title".to_vec();
        title.resize(18 * 1024 * 1024, 0);
        let info = [b"INFO".as_slice(), &chunk(b"INAM", &title)].concat();
        let mut format = Vec::new();
        for field in [1u16, 1, 8000, 0, 16000, 0, 2, 16] {
            format.extend_from_slice(&field.to_le_bytes());
        }
        let chunks = [
            b"WAVE".to_vec(),
            chunk(b"fmt ", &format),
            chunk(b"LIST", &info),
            chunk(b"data", &[0; 16000]),
        ];
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("long.wav");
        std::fs::write(&path, chunk(b"RIFF", &chunks.concat())).unwrap();
        for _ in 0..2 {
            let path = path.clone();
            let track = std::thread::spawn(move || read(&path)).join().unwrap();
            assert_eq!(track.unwrap().title.as_deref(), Some("The title"));
        }
    }

    /// A Vorbis comment crediting each artist by repeating `ARTIST`.
    fn repeated_artist() -> Tag {
        let mut tag = Tag::new(lofty::tag::TagType::VorbisComments);
        for name in ["A", "B"] {
            tag.push(TagItem::new(
                ItemKey::TrackArtist,
                ItemValue::Text(name.into()),
            ));
        }
        tag
    }

    /// What `set` writes, read back, against what `apply` predicts.
    fn set_and_apply(changes: &[Change]) -> (Track, Track) {
        let mut tag = repeated_artist();
        let mut predicted = Track::default();
        read_tag(&mut predicted, &tag);
        predicted.apply(changes);
        set_tag(&mut tag, changes);
        let mut written = Track::default();
        read_tag(&mut written, &tag);
        (written, predicted)
    }

    #[test]
    fn a_repeated_artist_reads_as_the_list_set_and_apply_agree_on() {
        let (written, predicted) = set_and_apply(&[("artists".into(), None)]);
        assert!(written.artists.is_empty());
        assert_eq!(written.artist.as_deref(), Some("A"));
        assert!(diff(&written, &predicted).is_empty());

        let (written, predicted) = set_and_apply(&[("artist".into(), Some("A & B".into()))]);
        assert_eq!(written.artists, ["A", "B"]);
        assert_eq!(written.artist.as_deref(), Some("A & B"));
        assert!(diff(&written, &predicted).is_empty());

        let (written, predicted) = set_and_apply(&[("artists".into(), Some("C; D".into()))]);
        assert_eq!(written.artists, ["C", "D"]);
        assert!(diff(&written, &predicted).is_empty());
    }

    #[test]
    fn a_hand_edit_diffs_against_the_file() {
        let old = Track {
            album: Some("Monstre".into()),
            genre: Some("Rock".into()),
            ..Default::default()
        };
        let mut new = old.clone();
        new.apply(&[
            ("album".into(), Some("Monster".into())),
            ("genre".into(), None),
        ]);
        let changed: Vec<_> = diff(&old, &new)
            .into_iter()
            .map(|c| (c.field, c.old, c.new))
            .collect();
        assert_eq!(
            changed,
            [
                ("album", Some("Monstre".into()), Some("Monster".into())),
                ("genre", Some("Rock".into()), None),
            ]
        );
    }

    #[test]
    fn a_zero_total_reads_as_none_and_is_no_change() {
        let mut tag = Tag::new(lofty::tag::TagType::VorbisComments);
        tag.set_track(1);
        tag.set_track_total(0);
        tag.set_disk_total(0);
        let mut t = Track::default();
        read_tag(&mut t, &tag);
        assert_eq!((t.track_total, t.disc_total), (None, None));
        let tags = Tags {
            track: 1,
            ..Default::default()
        };
        assert!(
            !changes(&t, &tags)
                .iter()
                .any(|c| c.field.ends_with("total"))
        );
    }

    #[test]
    fn clearing_artists_takes_their_ids_and_clearing_a_date_takes_the_year() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.wav");
        crate::library::tests::wav(&path, 44_100);
        write(
            &path,
            &Tags {
                title: "T".into(),
                artist: "A × B".into(),
                artists: vec!["A".into(), "B".into()],
                mb_artist_ids: vec!["a".into(), "b".into()],
                date: Some("2020-01-01".into()),
                ..Default::default()
            },
            None,
            false,
        )
        .unwrap();
        set(&path, &[("artists".into(), None), ("date".into(), None)]).unwrap();
        let t = read(&path).unwrap();
        assert!(t.artists.is_empty() && t.mb_artist_ids.is_empty());
        assert_eq!(t.date, None);
        set(&path, &[("artists".into(), Some("A; B ;".into()))]).unwrap();
        assert_eq!(read(&path).unwrap().artists, ["A", "B"]);
    }

    #[cfg(unix)]
    #[test]
    fn an_edit_replaces_the_file_whole_and_leaves_nothing_beside_it() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.wav");
        crate::library::tests::wav(&path, 44_100);
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640)).unwrap();
        let before = std::fs::metadata(&path).unwrap();
        set(&path, &[("title".into(), Some("T".into()))]).unwrap();
        let after = std::fs::metadata(&path).unwrap();
        assert_ne!(before.ino(), after.ino(), "written to a copy and renamed");
        assert_eq!(after.mode() & 0o777, 0o640);
        assert_eq!(read(&path).unwrap().title.as_deref(), Some("T"));
        let names: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["a.wav"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_hard_linked_file_is_edited_in_place_and_stays_linked() {
        use std::os::unix::fs::MetadataExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.wav");
        let seed = dir.path().join("seed.wav");
        crate::library::tests::wav(&path, 44_100);
        std::fs::hard_link(&path, &seed).unwrap();
        set(&path, &[("genre".into(), Some("Dub".into()))]).unwrap();
        assert_eq!(
            std::fs::metadata(&path).unwrap().ino(),
            std::fs::metadata(&seed).unwrap().ino()
        );
        assert_eq!(read(&seed).unwrap().genre.as_deref(), Some("Dub"));
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_is_written_through_not_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("seed.wav");
        let link = dir.path().join("a.wav");
        crate::library::tests::wav(&target, 44_100);
        std::os::unix::fs::symlink(&target, &link).unwrap();
        set(&link, &[("genre".into(), Some("Dub".into()))]).unwrap();
        assert!(
            std::fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(read(&target).unwrap().genre.as_deref(), Some("Dub"));
    }

    #[test]
    fn a_failed_edit_leaves_the_file_and_no_copy() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.flac");
        std::fs::write(&path, b"not audio").unwrap();
        assert!(set(&path, &[("title".into(), Some("T".into()))]).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"not audio");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn one_apply_writes_every_change() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.wav");
        crate::library::tests::wav(&path, 44_100);
        let gain = crate::replaygain::Gain {
            db: -3.0,
            peak: 0.9,
        };
        apply(
            &path,
            &Edit {
                release_types: None,
                credits: Some(&Credits {
                    artists: &["A".into(), "B".into()],
                    artist_ids: &[],
                    album_artists: &[],
                    album_artist_ids: &[],
                }),
                replaygain: Some((gain, gain)),
                changes: &[("genre".into(), Some("Dub".into()))],
                lyrics: None,
            },
        )
        .unwrap();
        let t = read(&path).unwrap();
        assert_eq!(t.artists, ["A", "B"]);
        assert_eq!(t.genre.as_deref(), Some("Dub"));
        assert!(has_album_gain(&path));
    }

    #[test]
    fn a_cover_set_replaces_every_picture_and_removing_leaves_none() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.wav");
        crate::library::tests::wav(&path, 44_100);
        write(
            &path,
            &Tags {
                title: "T".into(),
                ..Default::default()
            },
            Some(b"not an image"),
            false,
        )
        .unwrap();
        let before = pictures(&path).unwrap();
        assert_eq!(before.len(), 1);
        assert_eq!((before[0].width, before[0].bytes), (None, 12));

        let mut png = Vec::new();
        image::DynamicImage::new_rgb8(3, 2)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        set_cover(&path, &png).unwrap();
        let after = pictures(&path).unwrap();
        assert_eq!(after.len(), 1);
        assert_eq!(after[0].kind, "CoverFront");
        assert_eq!(after[0].mime.as_deref(), Some("image/png"));
        assert_eq!((after[0].width, after[0].height), (Some(3), Some(2)));
        assert_eq!(read(&path).unwrap().title.as_deref(), Some("T"));

        remove_pictures(&path).unwrap();
        assert!(pictures(&path).unwrap().is_empty());
        assert_eq!(read(&path).unwrap().title.as_deref(), Some("T"));
    }

    #[test]
    fn unchanged_wants_the_same_tags_and_exactly_that_front_cover() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.flac");
        std::fs::copy(
            concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/silence.flac"),
            &path,
        )
        .unwrap();
        let tags = Tags {
            title: "T".into(),
            artist: "A".into(),
            album: "B".into(),
            album_artist: "A".into(),
            track: 1,
            label: Some(String::new()),
            ..Default::default()
        };
        let cover: &[u8] = include_bytes!("../tests/fixtures/cover.png");
        assert!(!unchanged(&path, &tags, None), "an untagged file changes");
        write(&path, &tags, Some(cover), false).unwrap();
        assert!(
            unchanged(&path, &tags, Some(cover)),
            "an empty label reads as none"
        );
        assert!(unchanged(&path, &tags, None));
        assert!(!unchanged(&path, &tags, Some(b"other")));
        let retitled = Tags {
            title: "U".into(),
            ..tags.clone()
        };
        assert!(!unchanged(&path, &retitled, Some(cover)));
        replace_pictures(&path, None).unwrap();
        assert!(
            !unchanged(&path, &tags, Some(cover)),
            "a missing cover is a change"
        );
    }
}
