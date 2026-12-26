//! What a `server.profile` record says: how the server looks while a player
//! waits to come in.
//!
//! Provisional. A server gives a picture, a few texts and colours, and never
//! code or a layout. The program of the player draws them, and keeps its own
//! part of the screen, with the step, the place in the queue and the way out.
//! The record counts only if the announcement says that there is one, because
//! it stays valid for much longer than a server may want it.

use crate::announcement::{field, is_line, read_hash, text, uint};
use crate::cbor::Value;
use crate::picture::PictureHash;
use crate::record::Record;

pub const KIND: &str = "server.profile";
/// How long the record is valid, in milliseconds.
pub const LIFETIME_MS: u64 = 30 * 24 * 3_600_000;

/// Red, green and blue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Colour(pub [u8; 3]);

/// All of it is the word of the server. Colours may be unreadable together, so
/// whoever draws the text has to see to that.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct JoinScreen {
    pub title: Option<String>,
    /// Tips or news. They can be shown one after another.
    pub texts: Vec<String>,
    /// For the background, see [`crate::picture::Size::Screen`].
    pub picture: Option<PictureHash>,
    /// Behind the picture, and where it does not reach.
    pub background: Option<Colour>,
    /// For what should stand out, such as the progress.
    pub accent: Option<Colour>,
}

impl JoinScreen {
    /// In characters.
    pub const MAX_TITLE: usize = 40;
    pub const MAX_TEXTS: usize = 8;
    /// In characters.
    pub const MAX_TEXT: usize = 160;

    pub fn is_title(text: &str) -> bool {
        is_line(text, Self::MAX_TITLE)
    }

    pub fn is_text(text: &str) -> bool {
        is_line(text, Self::MAX_TEXT)
    }

    /// The body of the record. The game belongs in the tag. The numbers below 8
    /// are left for the description of the server.
    pub fn to_body(&self) -> Value {
        let texts = self.texts.iter().map(Value::text);
        let texts = (!self.texts.is_empty()).then(|| Value::Array(texts.collect()));
        let colour = |Colour([red, green, blue])| {
            Value::Uint(u32::from_be_bytes([0, red, green, blue]).into())
        };
        let fields = [
            (0, self.title.as_ref().map(Value::text)),
            (1, texts),
            (2, self.picture.map(|hash| Value::Bytes(hash.0.into()))),
            (3, self.background.map(colour)),
            (4, self.accent.map(colour)),
        ];
        let fields = fields.into_iter();
        let fields = fields.filter_map(|(key, value)| Some((Value::Uint(key), value?)));
        Value::fields([(8, Value::Map(fields.collect()))])
    }

    /// `None` if the record is of another type, is a deletion, says nothing about
    /// this screen, or needs capabilities that this version does not have. What
    /// breaks a rule is left out.
    pub fn from_record(record: &Record) -> Option<Self> {
        if record.kind() != KIND || record.is_deletion() || !record.must().is_empty() {
            return None;
        }
        let screen = field(record.body()?, 8)?;
        let texts = match field(screen, 1) {
            Some(Value::Array(texts)) => texts.as_slice(),
            _ => &[],
        };
        let texts = texts.iter().filter_map(|item| match item {
            Value::Text(text) if Self::is_text(text) => Some(text.clone()),
            _ => None,
        });
        let colour = |key| {
            let [0, red, green, blue] = u32::try_from(uint(screen, key)?).ok()?.to_be_bytes()
            else {
                return None;
            };
            Some(Colour([red, green, blue]))
        };
        Some(Self {
            title: text(screen, 0).filter(|title| Self::is_title(title)),
            texts: texts.take(Self::MAX_TEXTS).collect(),
            picture: field(screen, 2).and_then(read_hash).map(PictureHash),
            background: colour(3),
            accent: colour(4),
        })
    }
}

#[cfg(test)]
mod tests {
    use ed25519_dalek::SigningKey;

    use super::*;
    use crate::record::{Draft, Network, Signer, SubjectId};

    fn largest() -> JoinScreen {
        JoinScreen {
            title: Some("П".repeat(JoinScreen::MAX_TITLE)),
            texts: vec!["😀".repeat(JoinScreen::MAX_TEXT); JoinScreen::MAX_TEXTS],
            picture: Some(PictureHash([5; 32])),
            background: Some(Colour([0, 0, 1])),
            accent: Some(Colour([255, 128, 0])),
        }
    }

    fn record(body: Value) -> Record {
        let draft = Draft {
            network: Network([1; 8]),
            kind: KIND.into(),
            subject: SubjectId([2; 32]),
            tag: b"org.example.game".to_vec(),
            ts: 1_000_000,
            expires: 1_000_000 + LIFETIME_MS,
            deleted: false,
            signer: Signer::Slot {
                slot: "node".into(),
                generation: 1,
            },
            must: Vec::new(),
            body,
        };
        draft.sign(&SigningKey::from_bytes(&[3; 32])).unwrap()
    }

    #[test]
    fn the_largest_screen_fits_in_a_record() {
        for screen in [largest(), JoinScreen::default()] {
            let read = JoinScreen::from_record(&record(screen.to_body()));
            assert_eq!(read, Some(screen));
        }
    }

    #[test]
    fn what_breaks_a_rule_is_left_out() {
        let mut screen = largest();
        screen.title = Some("two\nlines".into());
        screen.texts = vec![String::new(), "good".into(), "x".repeat(161)];
        let Value::Map(mut body) = screen.to_body() else {
            unreachable!();
        };
        let Value::Map(fields) = &mut body[0].1 else {
            unreachable!();
        };
        // A colour with more than 24 bits.
        fields.last_mut().unwrap().1 = Value::Uint(0x0100_0000);
        let read = JoinScreen::from_record(&record(Value::Map(body))).unwrap();
        assert_eq!(read.title, None);
        assert_eq!(read.texts, ["good"]);
        assert_eq!(read.accent, None);
        assert_eq!(read.background, screen.background);
    }

    #[test]
    fn a_profile_without_a_screen_has_none() {
        assert_eq!(JoinScreen::from_record(&record(Value::Map(vec![]))), None);
    }
}
