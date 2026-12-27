//! A player moves to another computer with nothing but the recovery phrase.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use crustline_client::profile::Profile;

const NETWORK: &str = "0011223344556677";

fn crustline(folder: &Path, command: &str, input: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_crustline"))
        .args([command, "--network", NETWORK])
        .current_dir(folder)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // The program may end without reading its input.
    let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
    child.wait_with_output().unwrap()
}

fn secret(folder: &Path) -> [u8; 32] {
    let profile = Profile::open(&folder.join("player.profile")).unwrap();
    assert_eq!(hex::encode(profile.network().0), NETWORK);
    *profile.secret().unwrap().as_bytes()
}

/// Creates a player and returns the phrase that was shown.
fn create(folder: &Path) -> String {
    let output = crustline(folder, "create-player", "");
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    let phrase = text.lines().find(|line| line.split(' ').count() == 24);
    phrase.unwrap().to_owned()
}

#[test]
fn the_phrase_brings_the_player_to_another_computer() {
    let [old, new] = [(); 2].map(|()| tempfile::tempdir().unwrap());
    let phrase = create(old.path());
    let output = crustline(new.path(), "restore-player", &format!("{phrase}\n"));
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{errors}");
    assert_eq!(secret(new.path()), secret(old.path()));
    let shown = String::from_utf8_lossy(&output.stdout);
    assert!(!shown.contains(&phrase), "the phrase is not repeated");
}

#[test]
fn a_wrong_phrase_creates_no_player() {
    let folder = tempfile::tempdir().unwrap();
    // 24 known words with a wrong checksum.
    let output = crustline(folder.path(), "restore-player", &"abandon ".repeat(24));
    assert!(!output.status.success());
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(
        errors.contains("not a valid recovery phrase of 24 words"),
        "{errors}"
    );
    assert!(!folder.path().join("player.profile").exists());
}

#[test]
fn another_player_on_the_computer_is_not_replaced() {
    let [old, new] = [(); 2].map(|()| tempfile::tempdir().unwrap());
    let phrase = create(old.path());
    create(new.path());
    let before = secret(new.path());
    // Noticed before the player has typed 24 words.
    for input in ["", &phrase] {
        let output = crustline(new.path(), "restore-player", input);
        assert!(!output.status.success());
        let errors = String::from_utf8_lossy(&output.stderr);
        assert!(errors.contains("already contains a player"), "{errors}");
    }
    assert_eq!(secret(new.path()), before);
}
