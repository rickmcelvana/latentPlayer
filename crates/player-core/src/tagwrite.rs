//! Writing tags (Phase 4 M8): the other half of `tags.rs`.
//!
//! Reading stays symphonia's (`tags::read_tags`), which every other part of the
//! app already trusts; writing is lofty's, because symphonia only reads. The
//! two meet in this module's tests, which write with one and read back with the
//! other -- the only check that a field written here is the field the library,
//! the player and other applications will see.
//!
//! Cross-target and in memory: [`apply`] takes a file's bytes and returns new
//! ones, so the web shell runs exactly this over a `File` in wasm. The desktop's
//! [`write_file`] is the same call plus a safe replacement of the file on disk.

use std::io::Cursor;

use lofty::config::WriteOptions;
use lofty::file::{FileType, TaggedFileExt};
use lofty::picture::{MimeType, Picture, PictureType};
use lofty::probe::Probe;
use lofty::tag::{ItemKey, Tag, TagExt, TagType};
use serde::{Deserialize, Serialize};

/// What to change in a file's tags. Every field is three-way: absent (`None`)
/// leaves it as it is, an empty string removes it, anything else sets it --
/// so an album-wide edit can change one field without touching the rest. An
/// absent field is left out of the JSON rather than sent as `null`, so the
/// frontend sees the same three cases.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TagChanges {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub artist: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub album: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub album_artist: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub genre: Option<String>,
    /// `1995` or `1995-03-13`: written as the recording date, which is where
    /// every format's "year" lives now.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub year: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub track_number: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub track_total: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disc_number: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disc_total: Option<String>,
    /// MusicBrainz identifiers (M8b), under the names Picard writes, so other
    /// tools -- and ListenBrainz -- recognise them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mb_recording_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mb_track_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mb_release_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mb_release_group_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mb_artist_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mb_album_artist_id: Option<String>,
}

impl TagChanges {
    /// True when nothing would change.
    pub fn is_empty(&self) -> bool {
        self == &Self::default()
    }

    fn fields(&self) -> [(ItemKey, &Option<String>); 16] {
        [
            (ItemKey::TrackTitle, &self.title),
            (ItemKey::TrackArtist, &self.artist),
            (ItemKey::AlbumTitle, &self.album),
            (ItemKey::AlbumArtist, &self.album_artist),
            (ItemKey::Genre, &self.genre),
            (ItemKey::RecordingDate, &self.year),
            (ItemKey::TrackNumber, &self.track_number),
            (ItemKey::TrackTotal, &self.track_total),
            (ItemKey::DiscNumber, &self.disc_number),
            (ItemKey::DiscTotal, &self.disc_total),
            (ItemKey::MusicBrainzRecordingId, &self.mb_recording_id),
            (ItemKey::MusicBrainzTrackId, &self.mb_track_id),
            (ItemKey::MusicBrainzReleaseId, &self.mb_release_id),
            (
                ItemKey::MusicBrainzReleaseGroupId,
                &self.mb_release_group_id,
            ),
            (ItemKey::MusicBrainzArtistId, &self.mb_artist_id),
            (
                ItemKey::MusicBrainzReleaseArtistId,
                &self.mb_album_artist_id,
            ),
        ]
    }
}

/// A front cover to embed (M8b): the image's bytes and their type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewCover {
    pub data: Vec<u8>,
    /// `image/jpeg` or `image/png`; anything else is sniffed from the bytes.
    pub media_type: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum TagWriteError {
    #[error("this file's format cannot be tagged: {0}")]
    Unsupported(String),
    #[error("the file could not be read for tagging: {0}")]
    Read(String),
    #[error("the tags could not be written: {0}")]
    Write(String),
    #[error("{0}")]
    Io(#[from] std::io::Error),
}

/// `bytes` with `changes` (and `cover`, if any) applied to its main tag.
///
/// The main tag is the one the format is read by -- ID3v2 for MP3, AAC, WAV
/// and AIFF; Vorbis comments for FLAC and Ogg; `ilst` for MP4 -- created if the
/// file has none. Other tags in the file (an MP3's ID3v1, say) are left alone:
/// the main one wins when the file is read, here and elsewhere.
pub fn apply(
    bytes: &[u8],
    changes: &TagChanges,
    cover: Option<&NewCover>,
) -> Result<Vec<u8>, TagWriteError> {
    let mut cursor = Cursor::new(bytes.to_vec());
    let mut tagged = Probe::new(&mut cursor)
        .guess_file_type()?
        .read()
        .map_err(|e| TagWriteError::Read(e.to_string()))?;
    let tag_type = tagged.primary_tag_type();
    if !tagged.file_type().tag_support(tag_type).is_writable() {
        return Err(TagWriteError::Unsupported(format!(
            "{:?}",
            tagged.file_type()
        )));
    }
    // A WAV's main tag is ID3v2 in an `id3 ` chunk, which many applications
    // read -- but symphonia, and so this app's library, reads the RIFF `INFO`
    // list, as Windows does. Both are written, so the change shows everywhere.
    let mut tag_types = vec![tag_type];
    if tagged.file_type() == FileType::Wav {
        tag_types.push(TagType::RiffInfo);
    }
    for kind in &tag_types {
        if tagged.tag_mut(*kind).is_none() {
            tagged.insert_tag(Tag::new(*kind));
        }
        let tag = tagged.tag_mut(*kind).expect("inserted just above");
        for (key, value) in changes.fields() {
            let Some(value) = value else { continue };
            let value = value.trim();
            tag.remove_key(key);
            if !value.is_empty() {
                // A key the format has no place for (a MusicBrainz id in RIFF
                // INFO) is skipped by lofty rather than failing the write.
                tag.insert_text(key, value.to_string());
            }
        }
    }
    let tag = tagged.tag_mut(tag_type).expect("inserted just above");
    if let Some(cover) = cover {
        let mime = match cover.media_type.as_deref() {
            Some("image/png") => Some(MimeType::Png),
            Some("image/jpeg") | Some("image/jpg") => Some(MimeType::Jpeg),
            _ => sniff(&cover.data),
        };
        tag.remove_picture_type(PictureType::CoverFront);
        let mut picture = Picture::unchecked(cover.data.clone()).pic_type(PictureType::CoverFront);
        if let Some(mime) = mime {
            picture = picture.mime_type(mime);
        }
        tag.push_picture(picture.build());
    }

    // Written back over the same buffer: lofty rewrites the tag region and
    // shifts the audio after it, then truncates to the new length. From the
    // start -- reading left the cursor at the end, and a tag's writer expects
    // the file's beginning (`TaggedFile::save_to` rewinds for the same reason).
    for kind in &tag_types {
        cursor.set_position(0);
        tagged
            .tag(*kind)
            .expect("inserted above")
            .save_to(&mut cursor, WriteOptions::default())
            .map_err(|e| TagWriteError::Write(e.to_string()))?;
    }
    let written = cursor.into_inner();
    Ok(if tagged.file_type() == FileType::Wav {
        metadata_before_audio(written)
    } else {
        written
    })
}

/// A RIFF file with its metadata chunks (`LIST`, `id3 `) moved ahead of the
/// `data` chunk, every chunk's bytes unchanged.
///
/// lofty appends a tag it adds after the audio, which is valid RIFF -- but a
/// reader that stops once it reaches the audio, as symphonia's does, never sees
/// it, and the change would look as though it had not been saved. Anything
/// that is not a well-formed RIFF file is returned as it came.
fn metadata_before_audio(bytes: Vec<u8>) -> Vec<u8> {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" {
        return bytes;
    }
    let mut chunks: Vec<(&[u8; 4], &[u8])> = Vec::new();
    let mut at = 12;
    while at + 8 <= bytes.len() {
        let id: &[u8; 4] = bytes[at..at + 4].try_into().expect("four bytes");
        let len =
            u32::from_le_bytes(bytes[at + 4..at + 8].try_into().expect("four bytes")) as usize;
        // A chunk is padded to an even length.
        let end = at + 8 + len + (len & 1);
        if end > bytes.len() {
            return bytes;
        }
        chunks.push((id, &bytes[at..end]));
        at = end;
    }
    if at != bytes.len() {
        return bytes;
    }
    let is_meta = |id: &[u8; 4]| id == b"LIST" || id.eq_ignore_ascii_case(b"id3 ");
    let Some(data) = chunks.iter().position(|(id, _)| *id == b"data") else {
        return bytes;
    };
    if !chunks[data..].iter().any(|(id, _)| is_meta(id)) {
        return bytes;
    }
    let mut out = bytes[..12].to_vec();
    let (before, after): (Vec<_>, Vec<_>) = chunks[data..].iter().partition(|(id, _)| is_meta(id));
    for (_, chunk) in chunks[..data]
        .iter()
        .chain(before.iter())
        .chain(after.iter())
    {
        out.extend_from_slice(chunk);
    }
    out
}

fn sniff(data: &[u8]) -> Option<MimeType> {
    match data {
        [0xFF, 0xD8, ..] => Some(MimeType::Jpeg),
        [0x89, b'P', b'N', b'G', ..] => Some(MimeType::Png),
        _ => None,
    }
}

/// Applies `changes` to the file at `path`, replacing it only once the new
/// bytes exist in full beside it: written to a temporary file in the same
/// folder, then renamed over the original, so a crash or a full disk mid-write
/// leaves the original intact rather than half a file.
#[cfg(not(target_arch = "wasm32"))]
pub fn write_file(
    path: &std::path::Path,
    changes: &TagChanges,
    cover: Option<&NewCover>,
) -> Result<(), TagWriteError> {
    use std::io::Write;

    let bytes = std::fs::read(path)?;
    let tagged = apply(&bytes, changes, cover)?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let temp = path.with_file_name(format!(".{name}.latent-tagging"));
    let result = (|| {
        let mut file = std::fs::File::create(&temp)?;
        file.write_all(&tagged)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    Ok(result?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::InMemorySource;
    use crate::tags::read_tags;

    /// A tiny 16-bit PCM WAV, as `tags.rs` builds one.
    fn wav(frames: usize) -> Vec<u8> {
        let (channels, rate, bits) = (2u16, 44_100u32, 16u16);
        let block_align = channels * bits / 8;
        let data_len = frames * block_align as usize;
        let mut out = Vec::new();
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&((36 + data_len) as u32).to_le_bytes());
        out.extend_from_slice(b"WAVEfmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&channels.to_le_bytes());
        out.extend_from_slice(&rate.to_le_bytes());
        out.extend_from_slice(&(rate * block_align as u32).to_le_bytes());
        out.extend_from_slice(&block_align.to_le_bytes());
        out.extend_from_slice(&bits.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&(data_len as u32).to_le_bytes());
        out.resize(out.len() + data_len, 0);
        out
    }

    /// Silent MPEG-1 Layer III frames: a 128kbps/44.1kHz header and zeroed side
    /// information and data, which decodes to silence. Enough for lofty to
    /// find the stream and symphonia to probe it.
    fn mp3(frames: usize) -> Vec<u8> {
        let mut out = Vec::new();
        for _ in 0..frames {
            out.extend_from_slice(&[0xFF, 0xFB, 0x90, 0x64]);
            out.resize(out.len() + 413, 0);
        }
        out
    }

    /// A FLAC stream of one silent frame: STREAMINFO, then a frame of two
    /// CONSTANT subframes, with the header's CRC-8 and the frame's CRC-16 --
    /// symphonia will not probe a FLAC that has no audio at all.
    fn flac() -> Vec<u8> {
        fn crc8(data: &[u8]) -> u8 {
            data.iter().fold(0u8, |mut crc, &byte| {
                crc ^= byte;
                for _ in 0..8 {
                    crc = if crc & 0x80 != 0 {
                        (crc << 1) ^ 0x07
                    } else {
                        crc << 1
                    };
                }
                crc
            })
        }
        fn crc16(data: &[u8]) -> u16 {
            data.iter().fold(0u16, |mut crc, &byte| {
                crc ^= u16::from(byte) << 8;
                for _ in 0..8 {
                    crc = if crc & 0x8000 != 0 {
                        (crc << 1) ^ 0x8005
                    } else {
                        crc << 1
                    };
                }
                crc
            })
        }
        let mut out = b"fLaC".to_vec();
        out.push(0x80); // last metadata block, STREAMINFO
        out.extend_from_slice(&[0, 0, 34]);
        out.extend_from_slice(&4096u16.to_be_bytes()); // min block size
        out.extend_from_slice(&4096u16.to_be_bytes()); // max block size
        out.extend_from_slice(&[0, 0, 0, 0, 0, 0]); // frame sizes unknown
                                                    // 44100Hz (20 bits), 2 channels - 1 (3), 16 bits - 1 (5), 4096 samples (36).
        let packed: u64 = (44_100u64 << 44) | (1 << 41) | (15 << 36) | 4096;
        out.extend_from_slice(&packed.to_be_bytes());
        out.extend_from_slice(&[0u8; 16]); // MD5 unknown

        // Fixed blocking; 4096 samples (code 12) at 44.1kHz (code 9); left/right
        // (1), 16-bit (4); frame number 0.
        let mut frame = vec![0xFF, 0xF8, 0xC9, 0x18, 0x00];
        frame.push(crc8(&frame));
        for _ in 0..2 {
            frame.extend_from_slice(&[0x00, 0x00, 0x00]); // CONSTANT subframe, value 0
        }
        let crc = crc16(&frame);
        frame.extend_from_slice(&crc.to_be_bytes());
        out.extend_from_slice(&frame);
        out
    }

    fn everything() -> TagChanges {
        TagChanges {
            title: Some("Hyperballad".into()),
            artist: Some("Björk".into()),
            album: Some("Post".into()),
            album_artist: Some("Björk".into()),
            genre: Some("Electronic".into()),
            year: Some("1995".into()),
            track_number: Some("3".into()),
            track_total: Some("11".into()),
            disc_number: Some("1".into()),
            disc_total: Some("1".into()),
            ..TagChanges::default()
        }
    }

    fn read_back(bytes: Vec<u8>, ext: &str) -> crate::tags::TrackTags {
        read_tags(&InMemorySource::new(bytes, Some(ext.into()))).expect("still a readable file")
    }

    fn assert_everything(tags: &crate::tags::TrackTags, format: &str) {
        assert_eq!(tags.title.as_deref(), Some("Hyperballad"), "{format} title");
        assert_eq!(tags.artist.as_deref(), Some("Björk"), "{format} artist");
        assert_eq!(tags.album.as_deref(), Some("Post"), "{format} album");
        assert_eq!(
            tags.album_artist.as_deref(),
            Some("Björk"),
            "{format} album artist"
        );
        assert_eq!(tags.genre.as_deref(), Some("Electronic"), "{format} genre");
        assert_eq!(tags.year, Some(1995), "{format} year");
        assert_eq!(tags.track_number, Some(3), "{format} track");
        assert_eq!(tags.disc_number, Some(1), "{format} disc");
    }

    #[test]
    fn an_mp3_written_by_lofty_reads_back_through_symphonia() {
        let written = apply(&mp3(20), &everything(), None).unwrap();
        assert_everything(&read_back(written, "mp3"), "MP3");
    }

    #[test]
    fn a_flac_written_by_lofty_reads_back_through_symphonia() {
        let written = apply(&flac(), &everything(), None).unwrap();
        assert_everything(&read_back(written, "flac"), "FLAC");
    }

    #[test]
    fn a_wav_written_by_lofty_reads_back_through_symphonia() {
        let written = apply(&wav(4_410), &everything(), None).unwrap();
        let tags = read_back(written.clone(), "wav");
        assert_everything(&tags, "WAV");
        let jpeg = vec![0xFF, 0xD8, 0xFF, 0xE0, 7, 7];
        let cover = NewCover {
            data: jpeg.clone(),
            media_type: Some("image/jpeg".into()),
        };
        let with_cover = apply(&written, &TagChanges::default(), Some(&cover)).unwrap();
        assert_eq!(
            read_back(with_cover, "wav").cover.map(|c| c.data),
            Some(jpeg),
            "WAV cover"
        );
        // And the audio is still all there.
        assert_eq!(
            tags.duration_seconds.map(|d| (d * 44_100.0).round()),
            Some(4_410.0)
        );
    }

    #[test]
    fn untouched_fields_stay_and_an_empty_value_removes() {
        let first = apply(&mp3(20), &everything(), None).unwrap();
        let changes = TagChanges {
            title: Some("Isobel".into()),
            genre: Some(String::new()),
            ..TagChanges::default()
        };
        let tags = read_back(apply(&first, &changes, None).unwrap(), "mp3");
        assert_eq!(tags.title.as_deref(), Some("Isobel"));
        assert_eq!(tags.genre, None, "removed");
        assert_eq!(tags.album.as_deref(), Some("Post"), "left alone");
        assert_eq!(tags.track_number, Some(3), "left alone");
    }

    #[test]
    fn a_cover_is_embedded_as_the_front_cover() {
        let jpeg = vec![0xFF, 0xD8, 0xFF, 0xE0, 1, 2, 3, 4];
        let cover = NewCover {
            data: jpeg.clone(),
            media_type: None,
        };
        let written = apply(&flac(), &TagChanges::default(), Some(&cover)).unwrap();
        let tags = read_back(written.clone(), "flac");
        assert_eq!(tags.cover.as_ref().map(|c| c.data.clone()), Some(jpeg));
        // A second cover replaces the first rather than piling up.
        let png = vec![0x89, b'P', b'N', b'G', 9, 9];
        let again = apply(
            &written,
            &TagChanges::default(),
            Some(&NewCover {
                data: png.clone(),
                media_type: Some("image/png".into()),
            }),
        )
        .unwrap();
        assert_eq!(read_back(again, "flac").cover.map(|c| c.data), Some(png));
    }

    #[test]
    fn a_file_on_disk_is_replaced_whole_and_nothing_is_left_beside_it() {
        let dir = std::env::temp_dir().join(format!("latent-tagwrite-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("song.mp3");
        std::fs::write(&path, mp3(20)).unwrap();
        write_file(&path, &everything(), None).unwrap();
        let tags = read_back(std::fs::read(&path).unwrap(), "mp3");
        assert_everything(&tags, "MP3 on disk");
        let left: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().collect();
        assert_eq!(left.len(), 1, "no temporary file left behind");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_wav_keeps_every_byte_of_its_audio() {
        let original = wav(4_410);
        let written = apply(&original, &everything(), None).unwrap();
        let audio = |bytes: &[u8]| {
            let at = bytes.windows(4).position(|w| w == b"data").unwrap();
            bytes[at..at + 8 + 4_410 * 4].to_vec()
        };
        assert_eq!(audio(&written), audio(&original));
        assert_eq!(&written[0..4], b"RIFF");
        let riff_len = u32::from_le_bytes(written[4..8].try_into().unwrap()) as usize;
        assert_eq!(
            riff_len + 8,
            written.len(),
            "the RIFF length still covers the file"
        );
    }

    #[test]
    fn something_that_is_not_audio_is_refused_and_unchanged() {
        let junk = b"not an audio file at all".to_vec();
        assert!(apply(&junk, &everything(), None).is_err());
    }
}
