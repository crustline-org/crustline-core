//! The window for the 24 words, used as a player would, with the keeper behind
//! the real pipe. Needs the rights of an administrator.
#![cfg(windows)]
#![allow(unsafe_code)]

use std::ptr::null;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crustline_chip::keeper::{Keeper, Player, State};
use crustline_chip::windows::service;
use crustline_chip::windows::window::{Closed, Options, run};
use crustline_core::phrase::Entropy;
use crustline_core::record::{Network, SubjectId};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Controls::{EM_REPLACESEL, EM_SETSEL};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    BM_CLICK, FindWindowExW, FindWindowW, GetWindowTextW, SendMessageW, WM_CLOSE,
};

const NET: Network = Network([1; 8]);
const SERVER: SubjectId = SubjectId([5; 32]);

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// Waits until `look` finds something.
fn wait<T>(what: &str, mut look: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(found) = look() {
            return found;
        }
        assert!(start.elapsed() < Duration::from_secs(20), "no {what}");
        thread::sleep(Duration::from_millis(20));
    }
}

struct Opened {
    window: usize,
    thread: JoinHandle<anyhow::Result<Closed>>,
}

impl Opened {
    fn new(is_move: bool) -> Self {
        let options = Options {
            network: NET,
            person: None,
            language: Some("en".into()),
            install: false,
            is_move,
        };
        let thread = thread::spawn(move || run(options));
        let (class, title) = (wide("CrustlinePlayer"), wide("Crustline player"));
        let window = wait("window", || {
            // SAFETY: both texts have an end and live during the call.
            let window = unsafe { FindWindowW(class.as_ptr(), title.as_ptr()) };
            (!window.is_null()).then_some(window as usize)
        });
        Self { window, thread }
    }

    /// The texts of all controls of a kind, and the controls.
    fn controls(&self, class: &str) -> Vec<(HWND, String)> {
        let class = wide(class);
        let mut found = Vec::new();
        let mut last = std::ptr::null_mut();
        loop {
            // SAFETY: the class has an end, and Windows refuses a control that
            // is gone. The buffer has the length that Windows is told.
            unsafe {
                last = FindWindowExW(self.window as HWND, last, class.as_ptr(), null());
                if last.is_null() {
                    return found;
                }
                let mut text = [0_u16; 2048];
                let len = GetWindowTextW(last, text.as_mut_ptr(), 2048);
                found.push((last, String::from_utf16_lossy(&text[..len.max(0) as usize])));
            }
        }
    }

    fn sees(&self, text: &str) {
        wait(text, || {
            let labels = self.controls("STATIC");
            labels.iter().any(|(_, label)| label == text).then_some(())
        });
    }

    fn click(&self, text: &str) {
        let button = wait(text, || {
            let buttons = self.controls("BUTTON");
            let button = buttons.into_iter().find(|(_, label)| label == text);
            button.map(|(button, _)| button)
        });
        // SAFETY: Windows refuses a control that is gone.
        unsafe { SendMessageW(button, BM_CLICK, 0, 0) };
    }

    fn enter(&self, text: &str) {
        let field = wait("field", || self.controls("EDIT").pop()).0;
        let text = wide(text);
        // As a paste over everything that was there.
        // SAFETY: the text has an end and lives during the call.
        unsafe {
            SendMessageW(field, EM_SETSEL, 0, -1);
            SendMessageW(field, EM_REPLACESEL, 0, text.as_ptr() as isize);
        }
    }

    /// The words, which stand after their numbers.
    fn words(&self) -> String {
        let labels = self.controls("STATIC").into_iter().map(|(_, text)| text);
        let labels: Vec<_> = labels.collect();
        let word = |number: usize| {
            let number = format!("{number}.");
            let place = labels.iter().position(|text| *text == number)?;
            labels.get(place + 1).cloned()
        };
        (1..=24)
            .map(|number| word(number).unwrap())
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn closed(self) -> Closed {
        self.thread.join().unwrap().unwrap()
    }

    fn close(self) -> Closed {
        // SAFETY: Windows refuses a window that is gone.
        unsafe { SendMessageW(self.window as HWND, WM_CLOSE, 0, 0) };
        self.closed()
    }
}

#[test]
fn a_player_is_made_removed_brought_back_and_moved() {
    let parent = tempfile::tempdir().unwrap();
    let players = parent.path().join("players");
    thread::spawn(move || {
        service::in_foreground(std::future::pending(), &players).unwrap();
    });
    let keeper = Keeper::of_this_computer(NET).unwrap();
    wait("keeper", || keeper.look(None).ok());

    let window = Opened::new(false);
    window.sees("There is no player on this computer yet");
    window.click("Create a player");
    window.sees("Your 24 words");
    let words = window.words();
    let secret = Entropy::from_phrase(&words).unwrap();
    let key = keeper.key(SERVER).unwrap();
    assert_eq!(key, secret.key(SERVER).unwrap());
    window.click("I have written them down");
    assert_eq!(window.closed(), Closed::WithWords);

    let window = Opened::new(false);
    window.sees("Your player is on this computer");
    window.click("Remove the player");
    window.sees("Remove the player from this computer?");
    window.click("Back");
    window.sees("Your player is on this computer");
    assert_eq!(keeper.look(None).unwrap(), State::Player);
    window.click("Remove the player");
    window.sees("Remove the player from this computer?");
    window.click("Remove the player");
    window.sees("There is no player on this computer yet");
    assert_eq!(keeper.look(None).unwrap(), State::Nothing);

    window.click("I have 24 words");
    window.enter("not the words");
    window.sees("Words: 3 / 24");
    window.click("Bring the player back");
    window.sees("These are not the right words. Check their spelling and order.");
    // As people type it.
    window.enter(&format!(
        "  {}\r\n",
        words.to_uppercase().replace(' ', "  ")
    ));
    window.sees("Words: 24 / 24");
    window.click("Bring the player back");
    window.sees("Your player is on this computer");
    assert_eq!(keeper.key(SERVER).unwrap(), key);
    assert_eq!(window.close(), Closed::WithWords);

    keeper.forget(None).unwrap();
    let window = Opened::new(true);
    window.sees("Waiting for the player from your launcher.");
    keeper.offer(&secret).unwrap();
    window.sees("Move your player here");
    assert_eq!(keeper.look(None).unwrap(), State::Offered);
    window.click("Move the player");
    window.sees("Your player is on this computer");
    assert_eq!(keeper.key(SERVER).unwrap(), key);
    assert_eq!(window.close(), Closed::Otherwise);
}
