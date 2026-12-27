//! Pictures that belong to a server or a project.
//!
//! Provisional. A record has only the SHA-256 of a picture, so whoever passes
//! the file on cannot exchange it. Hubs store pictures that a valid record
//! names, and nothing else.

use std::fmt;

use sha2::{Digest, Sha256};

use crate::announcement::Announcement;
use crate::profile::JoinScreen;
use crate::project::Project;
use crate::record::Record;

/// SHA-256 of the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PictureHash(pub [u8; 32]);

/// What a picture is for, which decides how large it may be. A list shows many
/// at once, and a screen only one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Size {
    /// For a list of servers or projects.
    List,
    /// For the background of a [`crate::profile::JoinScreen`].
    Screen,
}

impl Size {
    /// In bytes.
    pub const fn max_bytes(self) -> usize {
        match self {
            Self::List => 96 * 1024,
            Self::Screen => 240 * 1024,
        }
    }

    /// In pixels. A small file could otherwise need a lot of memory.
    pub const fn max_side(self) -> u32 {
        match self {
            Self::List => 640,
            Self::Screen => 1920,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Png,
    Jpeg,
}

impl Format {
    pub fn media_type(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
        }
    }
}

/// A file that is small enough and begins like a picture. Whether the rest can
/// be shown is known only to a program that draws it, which has to treat it
/// like anything else from a stranger.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picture {
    bytes: Vec<u8>,
    hash: PictureHash,
    format: Format,
    sides: [u32; 2],
}

/// Why a file cannot be used as a picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BadPicture {
    TooLarge(Size),
    TooManyPixels(Size),
    UnknownFormat,
}

impl fmt::Display for BadPicture {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::TooLarge(size) => {
                write!(f, "it is larger than {} KiB", size.max_bytes() / 1024)
            }
            Self::TooManyPixels(size) => write!(
                f,
                "it must have between 1 and {} pixels on each side",
                size.max_side()
            ),
            Self::UnknownFormat => f.write_str("it is neither PNG nor JPEG"),
        }
    }
}

impl std::error::Error for BadPicture {}

impl Picture {
    pub fn new(bytes: Vec<u8>, size: Size) -> Result<Self, BadPicture> {
        if bytes.len() > size.max_bytes() {
            return Err(BadPicture::TooLarge(size));
        }
        let (format, sides) = png_sides(&bytes)
            .map(|sides| (Format::Png, sides))
            .or_else(|| jpeg_sides(&bytes).map(|sides| (Format::Jpeg, sides)))
            .ok_or(BadPicture::UnknownFormat)?;
        let picture = Self {
            hash: PictureHash(Sha256::digest(&bytes).into()),
            bytes,
            format,
            sides,
        };
        if !picture.fits(size) {
            return Err(BadPicture::TooManyPixels(size));
        }
        Ok(picture)
    }

    /// Whether it can be used for this as well.
    pub fn fits(&self, size: Size) -> bool {
        let is_allowed = |side| (1..=size.max_side()).contains(side);
        self.bytes.len() <= size.max_bytes() && self.sides.iter().all(is_allowed)
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }

    pub fn hash(&self) -> PictureHash {
        self.hash
    }

    pub fn format(&self) -> Format {
        self.format
    }
}

/// The picture that a record names, if it is of a type that can have one.
pub fn named_by(record: &Record) -> Option<PictureHash> {
    if let Some(screen) = JoinScreen::from_record(record) {
        return screen.picture;
    }
    let announced = Announcement::from_record(record).map(|announcement| announcement.about);
    let about = announced.or_else(|| Project::from_record(record).map(|project| project.about));
    about?.picture
}

/// The first chunk has to be the header with the size.
fn png_sides(bytes: &[u8]) -> Option<[u32; 2]> {
    let rest = bytes.strip_prefix(b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR")?;
    let side = |at: usize| Some(u32::from_be_bytes(rest.get(at..at + 4)?.try_into().ok()?));
    Some([side(0)?, side(4)?])
}

/// Skips segments until the one with the size.
fn jpeg_sides(bytes: &[u8]) -> Option<[u32; 2]> {
    let mut rest = bytes.strip_prefix(b"\xff\xd8")?;
    loop {
        // Any number of fill bytes may stand before a marker.
        let [0xff, marker, after @ ..] = rest else {
            return None;
        };
        if *marker == 0xff {
            rest = &rest[1..];
            continue;
        }
        let length = usize::from(u16::from_be_bytes(after.get(..2)?.try_into().ok()?));
        let segment = after.get(2..length)?;
        match marker {
            // Baseline, extended and progressive. Hardly anything reads others.
            0xc0..=0xc2 => {
                let [_precision, h1, h2, w1, w2, ..] = segment else {
                    return None;
                };
                let side = |high: &u8, low: &u8| u32::from(u16::from_be_bytes([*high, *low]));
                return Some([side(w1, w2), side(h1, h2)]);
            }
            // The picture itself would begin before its size is known.
            0xda => return None,
            _ => rest = &after[length..],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        bytes.extend(width.to_be_bytes());
        bytes.extend(height.to_be_bytes());
        bytes.extend([8, 2, 0, 0, 0]);
        bytes
    }

    fn jpeg(width: u16, height: u16) -> Vec<u8> {
        // Before the size there is another segment and a fill byte.
        let mut bytes = b"\xff\xd8\xff\xe0\0\x04ab\xff\xff\xc2\0\x0b\x08".to_vec();
        bytes.extend(height.to_be_bytes());
        bytes.extend(width.to_be_bytes());
        bytes.extend([1, 1, 0x11, 0]);
        bytes
    }

    #[test]
    fn pictures_of_both_formats_are_recognized() {
        for (bytes, format) in [(png(640, 360), Format::Png), (jpeg(640, 1), Format::Jpeg)] {
            let picture = Picture::new(bytes.clone(), Size::List).unwrap();
            assert_eq!(picture.format(), format);
            assert_eq!(picture.hash().0, <[u8; 32]>::from(Sha256::digest(&bytes)));
        }
    }

    #[test]
    fn a_picture_that_would_need_much_memory_is_refused() {
        for bytes in [png(641, 1), png(1, u32::MAX), png(0, 5), jpeg(65535, 65535)] {
            assert_eq!(
                Picture::new(bytes, Size::List),
                Err(BadPicture::TooManyPixels(Size::List))
            );
        }
    }

    #[test]
    fn a_large_file_is_refused() {
        let mut bytes = png(1, 1);
        bytes.resize(Size::List.max_bytes(), 0);
        assert!(Picture::new(bytes.clone(), Size::List).is_ok());
        bytes.push(0);
        assert_eq!(
            Picture::new(bytes, Size::List),
            Err(BadPicture::TooLarge(Size::List))
        );
    }

    #[test]
    fn a_screen_has_room_for_a_larger_picture() {
        let picture = Picture::new(png(1920, 1080), Size::Screen).unwrap();
        assert!(picture.fits(Size::Screen) && !picture.fits(Size::List));
        assert!(Picture::new(png(1921, 1), Size::Screen).is_err());
        let small = Picture::new(png(640, 360), Size::Screen).unwrap();
        assert!(small.fits(Size::List));
    }

    #[test]
    fn a_file_that_ends_early_is_refused() {
        for whole in [png(640, 360), jpeg(640, 360)] {
            // Up to the last byte of the size.
            let needed = if whole[0] == 0x89 { 24 } else { 18 };
            for length in 0..needed {
                let result = Picture::new(whole[..length].to_vec(), Size::List);
                assert_eq!(result, Err(BadPicture::UnknownFormat), "{length}");
            }
        }
        for bytes in [&b"GIF89a"[..], b"<svg/>", b"\xff\xd8\xff\xe0\0\x01\xff\xc0"] {
            let result = Picture::new(bytes.to_vec(), Size::List);
            assert_eq!(result, Err(BadPicture::UnknownFormat));
        }
    }
}
