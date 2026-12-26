//! The keeper without Windows: the messages, the files and who may do what.

use std::path::Path;
use std::sync::Arc;

use crustline_chip::keeper::{Caller, Keeper, Player, Question, State, Vault};
use crustline_core::identity::{D_MAX, ENDPOINT, NODE_SLOT, NewDelegation, RootKeys};
use crustline_core::join::{Attempt, Place, player_key};
use crustline_core::phrase::Entropy;
use crustline_core::record::{Network, SubjectId};
use crustline_core::signature::PublicKey;
use ed25519_dalek::SigningKey;

const NET: Network = Network([1; 8]);
const NOW: u64 = 1_800_000_000_000;

/// The keeper of `directory`, asked by a program of this person.
fn keeper(directory: &Path, person: &str, is_administrator: bool) -> Keeper {
    let vault = Vault::new(directory.into());
    let caller = Caller {
        person: person.into(),
        is_administrator,
    };
    Keeper::new(
        NET,
        Box::new(move |request| Ok(vault.answer(&caller, request, NOW))),
    )
}

fn refused<T>(result: anyhow::Result<T>, reason: &str) {
    let error = result.err().expect("this has to be refused").to_string();
    assert!(error.contains(reason), "{error}");
}

/// A server with its records and an attempt that it has signed.
fn question(place: Place) -> Question {
    let node = SigningKey::from_bytes(&[8; 32]);
    let root = RootKeys::derive(&Entropy::new([9; 32]), 0);
    let delegation = NewDelegation {
        slot: NODE_SLOT.into(),
        generation: NOW / 1000,
        key: Some(PublicKey::ed25519(&node.verifying_key())),
        caps: vec![ENDPOINT.into()],
        not_before: NOW / 1000,
        not_after: NOW / 1000 + D_MAX,
    };
    let inception = root.inception(NET);
    let delegation = root.delegate(NET, NOW, &delegation).unwrap();
    let attempt = Attempt {
        place,
        network: NET,
        server: inception.subject_id(),
        client_nonce: [2; 32],
        server_nonce: [3; 32],
        channel: [4; 32],
        expires: NOW + 60_000,
    };
    Question {
        proof: attempt.sign_as_node(&node),
        attempt,
        known: vec![b"not a record any more".to_vec()],
        shown: vec![inception.wire().to_vec(), delegation.wire().to_vec()],
    }
}

#[test]
fn a_program_signs_in_without_ever_getting_the_secret() {
    let directory = tempfile::tempdir().unwrap();
    let launcher = keeper(directory.path(), "S-1-5-21-1", false);
    refused(launcher.key(SubjectId([5; 32])), "there is no player");
    launcher.create().unwrap();
    for place in [Place::Node, Place::Game] {
        let question = question(place);
        let player = launcher.key(question.attempt.server).unwrap();
        let signature = launcher.sign(&question).unwrap();
        assert!(question.attempt.is_signed_by_player(&player, &signature));
    }
    refused(launcher.secret(None), "only an administrator");
    refused(launcher.forget(None), "only an administrator");
    let own = Entropy::new([6; 32]);
    refused(launcher.restore(None, &own), "only an administrator");
}

#[test]
fn a_server_that_has_not_proven_itself_gets_no_signature() {
    let directory = tempfile::tempdir().unwrap();
    let launcher = keeper(directory.path(), "S-1-5-21-1", false);
    launcher.create().unwrap();
    let good = question(Place::Node);

    let mut forged = good.clone();
    forged.proof = good.attempt.sign_as_node(&SigningKey::from_bytes(&[7; 32]));
    refused(launcher.sign(&forged), "has not signed");

    let mut other_connection = good.clone();
    other_connection.attempt.channel = [0; 32];
    refused(launcher.sign(&other_connection), "has not signed");

    let mut other_server = good.clone();
    other_server.attempt.server = SubjectId([5; 32]);
    refused(launcher.sign(&other_server), "not the expected server");

    let mut other_network = good.clone();
    other_network.attempt.network = Network([2; 8]);
    refused(launcher.sign(&other_network), "another network");

    let mut without_records = good;
    without_records.shown.clear();
    refused(launcher.sign(&without_records), "not the expected server");
}

#[test]
fn the_words_bring_the_same_player_to_another_computer() {
    let (old, new) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let server = SubjectId([5; 32]);
    let launcher = keeper(old.path(), "S-1-5-21-1", false);
    launcher.create().unwrap();
    // The window may run under the account of somebody else.
    let window = keeper(old.path(), "S-1-5-21-500", true);
    refused(window.secret(None), "there is no player");
    let words = window.secret(Some("S-1-5-21-1")).unwrap().to_phrase();

    let window = keeper(new.path(), "S-1-5-21-2", true);
    let secret = Entropy::from_phrase(&words).unwrap();
    window.restore(None, &secret).unwrap();
    let launcher_there = keeper(new.path(), "S-1-5-21-2", false);
    assert_eq!(
        launcher_there.key(server).unwrap(),
        launcher.key(server).unwrap()
    );
    let key = player_key(&secret, server).verifying_key().to_bytes();
    assert_eq!(launcher.key(server).unwrap(), key);
}

#[test]
fn a_player_is_never_replaced_and_only_removed_on_purpose() {
    let directory = tempfile::tempdir().unwrap();
    let window = keeper(directory.path(), "S-1-5-21-1", true);
    window.create().unwrap();
    let before = window.key(SubjectId([5; 32])).unwrap();
    refused(window.create(), "already");
    refused(window.restore(None, &Entropy::new([6; 32])), "already");
    assert_eq!(window.key(SubjectId([5; 32])).unwrap(), before);
    window.forget(None).unwrap();
    refused(window.forget(None), "there is no player");
    window.restore(None, &Entropy::new([6; 32])).unwrap();
    assert_ne!(window.key(SubjectId([5; 32])).unwrap(), before);
}

/// Keepers of the same service, for a program and for the window.
fn program_and_window(directory: &Path) -> (Keeper, Keeper) {
    let vault = Arc::new(Vault::new(directory.into()));
    let of = |person: &str, is_administrator| {
        let vault = Arc::clone(&vault);
        let caller = Caller {
            person: person.into(),
            is_administrator,
        };
        let answer = move |request: &[u8]| Ok(vault.answer(&caller, request, NOW));
        Keeper::new(NET, Box::new(answer))
    };
    (of("S-1-5-21-1", false), of("S-1-5-21-500", true))
}

#[test]
fn an_offered_player_counts_only_after_an_administrator_has_accepted_it() {
    let directory = tempfile::tempdir().unwrap();
    let (program, window) = program_and_window(directory.path());
    let player = Some("S-1-5-21-1");
    let server = SubjectId([5; 32]);
    assert_eq!(program.look(None).unwrap(), State::Nothing);
    refused(window.accept(player), "no program has offered");

    program.offer(&Entropy::new([6; 32])).unwrap();
    assert_eq!(program.look(None).unwrap(), State::Offered);
    refused(program.key(server), "there is no player");
    refused(program.accept(None), "only an administrator");
    // The administrator has offered nothing.
    assert_eq!(window.look(None).unwrap(), State::Nothing);

    assert_eq!(window.look(player).unwrap(), State::Offered);
    window.accept(player).unwrap();
    assert_eq!(program.look(None).unwrap(), State::Player);
    let key = Entropy::new([6; 32]).key(server).unwrap();
    assert_eq!(program.key(server).unwrap(), key);
    refused(program.offer(&Entropy::new([7; 32])), "already");
    refused(window.accept(player), "no program has offered");
}

#[test]
fn a_program_cannot_look_at_other_people() {
    let directory = tempfile::tempdir().unwrap();
    let (program, _) = program_and_window(directory.path());
    assert_eq!(program.look(Some("S-1-5-21-1")).unwrap(), State::Nothing);
    refused(program.look(Some("S-1-5-21-500")), "only an administrator");
}

#[test]
fn an_offer_is_for_one_network() {
    let directory = tempfile::tempdir().unwrap();
    let vault = Arc::new(Vault::new(directory.path().into()));
    let of = |network| {
        let vault = Arc::clone(&vault);
        let caller = Caller {
            person: "S-1-5-21-1".into(),
            is_administrator: true,
        };
        let answer = move |request: &[u8]| Ok(vault.answer(&caller, request, NOW));
        Keeper::new(network, Box::new(answer))
    };
    let (one, other) = (of(NET), of(Network([2; 8])));
    one.offer(&Entropy::new([6; 32])).unwrap();
    assert_eq!(other.look(None).unwrap(), State::Nothing);
    refused(other.accept(None), "no program has offered");
    // The next offer of the same person takes the place of the first.
    other.offer(&Entropy::new([7; 32])).unwrap();
    assert_eq!(one.look(None).unwrap(), State::Nothing);
}

#[test]
fn people_and_networks_do_not_mix() {
    let directory = tempfile::tempdir().unwrap();
    let alice = keeper(directory.path(), "S-1-5-21-1", false);
    let bob = keeper(directory.path(), "S-1-5-21-2", false);
    alice.create().unwrap();
    refused(bob.key(SubjectId([5; 32])), "there is no player");
    bob.create().unwrap();
    assert_ne!(
        alice.key(SubjectId([5; 32])).unwrap(),
        bob.key(SubjectId([5; 32])).unwrap()
    );
}

#[test]
fn a_person_is_not_a_path_and_nonsense_is_refused() {
    let directory = tempfile::tempdir().unwrap();
    let window = keeper(directory.path(), "S-1-5-21-1", true);
    for person in ["", "..", "../S-1", "a\\b", "C:x"] {
        refused(window.secret(Some(person)), "not the identifier");
    }
    let vault = Vault::new(directory.path().into());
    let caller = Caller {
        person: "S-1-5-21-1".into(),
        is_administrator: true,
    };
    for request in [&b""[..], b"\x80", b"\x83\x01\x09\x48", &[0xff; 40]] {
        let answer = vault.answer(&caller, request, NOW).to_vec();
        let keeper = Keeper::new(NET, Box::new(move |_| Ok(answer.clone().into())));
        refused(keeper.create(), "malformed");
    }
}

#[test]
fn a_damaged_file_is_reported_and_kept() {
    let directory = tempfile::tempdir().unwrap();
    let window = keeper(directory.path(), "S-1-5-21-1", true);
    window.create().unwrap();
    let file = std::fs::read_dir(directory.path()).unwrap().next();
    let file = file.unwrap().unwrap().path();
    std::fs::write(&file, [1, 2, 3]).unwrap();
    refused(window.key(SubjectId([5; 32])), "24 words");
    refused(window.create(), "already");
}
