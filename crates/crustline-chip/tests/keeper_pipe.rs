//! A program and the keeper, with the real pipe of Windows between them. The
//! service needs the rights of an administrator, and so does this test.
#![cfg(windows)]

use std::process::Command;
use std::time::{Duration, Instant};

use crustline_chip::keeper::{Keeper, Player};
use crustline_chip::windows::service;
use crustline_core::phrase::Entropy;
use crustline_core::record::{Network, SubjectId};

#[test]
fn windows_tells_the_keeper_who_asks() {
    let parent = tempfile::tempdir().unwrap();
    let players = parent.path().join("players");
    let of_service = players.clone();
    let service = std::thread::spawn(move || {
        service::in_foreground(std::future::pending(), &of_service).unwrap();
    });
    let keeper = Keeper::of_this_computer(Network([1; 8])).unwrap();
    let start = Instant::now();
    while let Err(error) = keeper.create() {
        assert!(!service.is_finished(), "the service has ended");
        assert!(start.elapsed() < Duration::from_secs(10), "{error:#}");
        std::thread::sleep(Duration::from_millis(50));
    }

    // The file has the name of the person who runs this test.
    let mut command = Command::new("whoami");
    let output = command.args(["/user", "/fo", "csv", "/nh"]).output();
    let output = output.unwrap();
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    let person = text.trim().rsplit('"').nth(1).unwrap();
    let file = players.join(format!("{person}.0101010101010101"));
    assert!(file.exists(), "{}", file.display());

    // This program has the rights of an administrator.
    let secret = keeper.secret(None).unwrap();
    let server = SubjectId([5; 32]);
    assert_eq!(keeper.key(server).unwrap(), secret.key(server).unwrap());
    keeper.forget(Some(person)).unwrap();
    keeper.restore(None, &Entropy::new([6; 32])).unwrap();
    let restored = keeper.key(server).unwrap();
    assert_eq!(restored, Entropy::new([6; 32]).key(server).unwrap());

    // Nobody else gets into the directory: no entry for everybody, for users
    // or for the people who have signed in.
    let output = Command::new("icacls").arg(&players).output().unwrap();
    let access = String::from_utf8_lossy(&output.stdout).into_owned();
    // With the colon, because the path of the directory is in the text too.
    for name in ["Everyone:", "\\Users:", "\\INTERACTIVE:", "(I)"] {
        assert!(!access.contains(name), "{access}");
    }
}
