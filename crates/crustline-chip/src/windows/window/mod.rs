//! The window for the 24 words of a player.
//!
//! It runs as an administrator. So Windows keeps ordinary programs from
//! reading it and typing into it, and the keeper answers it. While words are
//! in it, it is left out of screenshots and recordings.
//!
//! - [`Window`] decides what is shown and what a button does.
//! - [`frame`] draws it with the controls of Windows.

mod frame;
mod texts;

use anyhow::{Context, Result};
use crustline_core::phrase::Entropy;
use crustline_core::record::Network;
use zeroize::Zeroizing;

use super::service;
use crate::keeper::{Keeper, State};
use frame::{Event, Frame, Page};
use texts::Texts;

pub use frame::fail;

/// What the window is for.
pub struct Options {
    pub network: Network,
    /// Whose player it is, if not of the one who runs this program.
    pub person: Option<String>,
    /// A code such as `ru`.
    pub language: Option<String>,
    /// Puts the service in first, or replaces it with this version.
    pub install: bool,
    /// A launcher offers the player that it has held itself.
    pub is_move: bool,
}

/// How the player has closed the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Closed {
    /// They have the 24 words: they said so, or have entered them.
    WithWords,
    Otherwise,
}

impl Closed {
    /// For the program that has opened the window. 1 stands for an error.
    pub fn code(self) -> u8 {
        match self {
            Self::WithWords => 0,
            Self::Otherwise => 2,
        }
    }

    pub(super) fn from_code(code: u32) -> Option<Self> {
        let all = [Self::WithWords, Self::Otherwise];
        all.into_iter()
            .find(|closed| u32::from(closed.code()) == code)
    }
}

/// Shows the window until the player closes it.
pub fn run(options: Options) -> Result<Closed> {
    let texts = Texts::of(options.language.as_deref());
    let frame = Frame::open(texts.window)?;
    let mut window = Window {
        keeper: Keeper::of_this_computer(options.network)?,
        options,
        texts,
        frame,
        view: View::Wait,
        closed: Closed::Otherwise,
    };
    if window.options.install {
        window.show(View::Install)?;
    } else {
        window.start()?;
    }
    while let Some(event) = window.frame.next()? {
        if !window.react(event)? {
            break;
        }
    }
    Ok(window.closed)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    /// The service is put in.
    Install,
    /// The launcher has not offered its player yet.
    Wait,
    Nothing,
    Offer,
    Player,
    Words,
    Enter,
    Remove,
    Failed,
}

struct Window {
    options: Options,
    keeper: Keeper,
    texts: &'static Texts,
    frame: Frame,
    view: View,
    closed: Closed,
}

impl Window {
    /// Shows what fits to what the keeper has.
    fn start(&mut self) -> Result<()> {
        let view = match self.keeper.look(self.options.person.as_deref()) {
            Ok(State::Player) => View::Player,
            // Whoever has a player already should not make a second one.
            Ok(State::Nothing) if self.options.is_move => View::Wait,
            Ok(State::Nothing) => View::Nothing,
            Ok(State::Offered) if self.options.is_move => View::Offer,
            // No player is waiting to be moved as far as this window knows.
            Ok(State::Offered) => View::Nothing,
            Err(error) => return self.fail(&error),
        };
        self.show(view)
    }

    fn fail(&mut self, error: &anyhow::Error) -> Result<()> {
        self.view = View::Failed;
        let texts = self.texts;
        self.frame.show(&Page {
            title: texts.failed_title,
            text: &format!("{error:#}"),
            primary: Some(texts.again),
            cancel: Some(texts.close),
            ..Page::default()
        })
    }

    fn show(&mut self, view: View) -> Result<()> {
        let texts = self.texts;
        let words;
        let no_words = count(texts, 0);
        let page = match view {
            View::Install => Page {
                title: texts.wait_title,
                text: texts.wait_service,
                ..Page::default()
            },
            View::Wait => Page {
                title: texts.wait_title,
                text: texts.wait_offer,
                cancel: Some(texts.close),
                ..Page::default()
            },
            View::Nothing => Page {
                title: texts.nothing_title,
                text: texts.nothing_text,
                primary: Some(texts.create),
                other: Some(texts.enter),
                cancel: Some(texts.close),
                ..Page::default()
            },
            View::Offer => Page {
                title: texts.offer_title,
                text: texts.offer_text,
                primary: Some(texts.accept),
                cancel: Some(texts.close),
                ..Page::default()
            },
            View::Player => Page {
                title: texts.player_title,
                text: texts.player_text,
                primary: Some(texts.show),
                other: Some(texts.remove),
                cancel: Some(texts.close),
                ..Page::default()
            },
            View::Words => {
                let secret = match self.keeper.secret(self.options.person.as_deref()) {
                    Ok(secret) => secret,
                    Err(error) => return self.fail(&error),
                };
                words = secret.to_phrase();
                Page {
                    title: texts.words_title,
                    text: texts.words_text,
                    words: Some(&words),
                    primary: Some(texts.saved),
                    cancel: Some(texts.close),
                    ..Page::default()
                }
            }
            View::Enter => Page {
                title: texts.enter_title,
                text: texts.enter_text,
                has_field: true,
                note: &no_words,
                primary: Some(texts.restore),
                cancel: Some(texts.back),
                ..Page::default()
            },
            View::Remove => Page {
                title: texts.remove_title,
                text: texts.remove_text,
                other: Some(texts.remove),
                cancel: Some(texts.back),
                ..Page::default()
            },
            View::Failed => return self.start(),
        };
        self.frame.show(&page)?;
        self.view = view;
        Ok(())
    }

    /// Returns whether the window stays open.
    fn react(&mut self, event: Event) -> Result<bool> {
        let done = match (self.view, event) {
            (View::Install, Event::Tick) => {
                let installed = service::install().and_then(|()| self.wait_for_service());
                self.options.install = installed.is_err();
                installed.and_then(|()| self.start())
            }
            // It cannot be stopped halfway.
            (View::Install, _) => return Ok(true),
            // The launcher may offer its player at any time.
            (View::Wait, Event::Tick) => match self.keeper.look(self.options.person.as_deref()) {
                Ok(State::Nothing) => Ok(()),
                _ => self.start(),
            },
            (View::Nothing, Event::Primary) => self.create(),
            (View::Nothing, Event::Other) => self.show(View::Enter),
            (View::Offer, Event::Primary) => {
                let person = self.options.person.as_deref();
                self.keeper.accept(person).and_then(|()| self.start())
            }
            (View::Player, Event::Primary) => self.show(View::Words),
            (View::Player, Event::Other) => self.show(View::Remove),
            (View::Words, Event::Primary) => {
                self.closed = Closed::WithWords;
                return Ok(false);
            }
            (View::Enter, Event::Typed) => {
                let len = self.frame.typed().split_whitespace().count();
                self.frame.note(&count(self.texts, len), false);
                Ok(())
            }
            (View::Enter, Event::Primary) => match self.entered() {
                Some(secret) => return self.restore(&secret),
                None => {
                    self.frame.note(self.texts.wrong_words, true);
                    Ok(())
                }
            },
            (View::Enter | View::Remove, Event::Cancel) => self.start(),
            (View::Remove, Event::Other) => {
                let person = self.options.person.as_deref();
                let removed = self.keeper.forget(person);
                self.closed = Closed::Otherwise;
                removed.and_then(|()| self.start())
            }
            (View::Failed, Event::Primary) if self.options.install => self.show(View::Install),
            (View::Failed, Event::Primary) => self.start(),
            (_, Event::Cancel | Event::Closed) => return Ok(false),
            _ => Ok(()),
        };
        if let Err(error) = done {
            self.fail(&error)?;
        }
        Ok(true)
    }

    /// The service has started, but its pipe can take a moment.
    fn wait_for_service(&self) -> Result<()> {
        let person = self.options.person.as_deref();
        for _ in 0..50 {
            if self.keeper.look(person).is_ok() {
                return Ok(());
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        self.keeper.look(person).map(drop)
    }

    /// The keeper makes players only for the person who asks, and this window
    /// can run under the account of somebody else.
    fn create(&mut self) -> Result<()> {
        let mut secret = Zeroizing::new([0; 32]);
        getrandom::fill(secret.as_mut_slice())
            .ok()
            .context("no random numbers")?;
        let person = self.options.person.as_deref();
        self.keeper.restore(person, &Entropy::new(*secret))?;
        self.show(View::Words)
    }

    /// The words as people type them.
    fn entered(&self) -> Option<Entropy> {
        let words = Zeroizing::new(self.frame.typed().to_lowercase());
        let words: Vec<_> = words.split_whitespace().collect();
        Entropy::from_phrase(&Zeroizing::new(words.join(" "))).ok()
    }

    fn restore(&mut self, secret: &Entropy) -> Result<bool> {
        let person = self.options.person.as_deref();
        match self.keeper.restore(person, secret) {
            Ok(()) => {
                self.closed = Closed::WithWords;
                self.start()?;
            }
            Err(error) => self.fail(&error)?,
        }
        Ok(true)
    }
}

fn count(texts: &Texts, len: usize) -> String {
    format!("{} {len} / 24", texts.count)
}
