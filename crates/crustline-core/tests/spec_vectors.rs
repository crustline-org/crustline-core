//! Runs the test vectors that accompany CRUST-1, CRUST-2 and CRUST-5.

use std::path::Path;

use crustline_core::identity::{ENDPOINT, RootKeys};
use crustline_core::join::{Attempt, Place, game_channel, player_key};
use crustline_core::phrase::Entropy;
use crustline_core::record::{Network, SubjectId};
use crustline_core::verifier::Verifier;
use crustline_core::{Code, cbor, signature};
use ed25519_dalek::SigningKey;
use serde::Deserialize;
use serde::de::DeserializeOwned;

fn load<T: DeserializeOwned>(name: &str) -> T {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/spec/vectors");
    let text = std::fs::read_to_string(path.join(name)).expect("vector file is readable");
    serde_json::from_str(&text).expect("vector file has the documented form")
}

fn bytes(text: &str) -> Vec<u8> {
    hex::decode(text).expect("vector contains hexadecimal")
}

fn array<const N: usize>(text: &str) -> [u8; N] {
    bytes(text).try_into().expect("vector has the right length")
}

fn report(failures: &[String], total: usize) {
    assert!(total > 0, "no vectors found");
    assert!(
        failures.is_empty(),
        "{} of {total} failed:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

#[derive(Deserialize)]
struct SignatureCase {
    name: String,
    public_key: String,
    message: String,
    signature: String,
    valid: bool,
}

#[test]
fn ed25519() {
    let cases: Vec<SignatureCase> = load("ed25519.json");
    let failures: Vec<_> = cases
        .iter()
        .filter(|case| {
            let key = array(&case.public_key);
            let sig = array(&case.signature);
            signature::verify(&key, &bytes(&case.message), &sig) != case.valid
        })
        .map(|case| case.name.clone())
        .collect();
    report(&failures, cases.len());
}

#[derive(Deserialize)]
struct CborCase {
    name: String,
    cbor: String,
    valid: bool,
}

#[test]
fn cbor_profile() {
    let cases: Vec<CborCase> = load("cbor.json");
    let failures: Vec<_> = cases
        .iter()
        .filter(|case| cbor::decode(&bytes(&case.cbor)).is_ok() != case.valid)
        .map(|case| case.name.clone())
        .collect();
    report(&failures, cases.len());
}

#[derive(Deserialize)]
struct IdentityFile {
    valid: Vec<IdentityCase>,
    accepted_input: Vec<PhraseCase>,
    rejected_input: Vec<PhraseCase>,
}

#[derive(Deserialize)]
struct IdentityCase {
    phrase: String,
    idx: u32,
    net: String,
    entropy: String,
    root_pub: String,
    next_root_pub: String,
    inception_payload: String,
    server_id: String,
    inception_wire: String,
}

#[derive(Deserialize)]
struct PhraseCase {
    name: String,
    phrase: String,
    entropy: Option<String>,
}

#[test]
fn identity_from_phrase() {
    let file: IdentityFile = load("identity.json");
    assert!(!file.valid.is_empty());
    for case in &file.valid {
        let entropy = Entropy::from_phrase(&case.phrase).expect("phrase is valid");
        assert_eq!(entropy.as_bytes(), &array(&case.entropy));
        assert_eq!(*entropy.to_phrase(), case.phrase);

        let keys = RootKeys::derive(&entropy, case.idx);
        assert_eq!(keys.root_pub().as_bytes(), bytes(&case.root_pub));
        assert_eq!(keys.next_root_pub().as_bytes(), bytes(&case.next_root_pub));

        let inception = keys.inception(Network(array(&case.net)));
        assert_eq!(hex::encode(inception.payload()), case.inception_payload);
        assert_eq!(hex::encode(inception.wire()), case.inception_wire);
        assert_eq!(hex::encode(inception.subject_id().0), case.server_id);
    }
    for case in &file.accepted_input {
        let entropy = Entropy::from_phrase(&case.phrase).expect(&case.name);
        assert_eq!(Some(hex::encode(entropy.as_bytes())), case.entropy);
    }
    for case in &file.rejected_input {
        assert!(Entropy::from_phrase(&case.phrase).is_err(), "{}", case.name);
    }
}

#[derive(Deserialize)]
struct Scenario {
    name: String,
    net: String,
    now: u64,
    steps: Vec<Step>,
}

#[derive(Deserialize)]
struct Step {
    wire: String,
    result: String,
    now: Option<u64>,
}

#[test]
fn records() {
    let scenarios: Vec<Scenario> = load("records.json");
    let mut failures = Vec::new();
    for scenario in &scenarios {
        let mut verifier = Verifier::new(Network(array(&scenario.net)));
        for (index, step) in scenario.steps.iter().enumerate() {
            let now = step.now.unwrap_or(scenario.now);
            let result = verifier.process(&bytes(&step.wire), now);
            let result = result.map_or_else(Code::as_str, |_| "ok");
            if result != step.result {
                failures.push(format!(
                    "{}, step {index}: expected {}, got {result}",
                    scenario.name, step.result
                ));
            }
        }
    }
    report(&failures, scenarios.len());
}

#[derive(Deserialize)]
struct JoinFile {
    player_keys: Vec<PlayerKeyCase>,
    attempts: Vec<AttemptCase>,
    game_attempts: Vec<AttemptCase>,
    node_keys: Vec<NodeKeyCase>,
}

#[derive(Deserialize)]
struct PlayerKeyCase {
    secret: String,
    server_id: String,
    seed: String,
}

#[derive(Deserialize)]
struct AttemptCase {
    net: String,
    server_id: String,
    client_nonce: String,
    server_nonce: String,
    /// Only for a game.
    binding: Option<String>,
    channel: String,
    expires: String,
    node_seed: String,
    node_signature: String,
    player_seed: String,
    player_signature: String,
}

#[derive(Deserialize)]
struct NodeKeyCase {
    name: String,
    net: String,
    server_id: String,
    now: u64,
    known: Vec<String>,
    shown: Vec<String>,
    result: String,
    key: Option<String>,
}

#[test]
fn sign_in_messages() {
    let file: JoinFile = load("join.json");
    assert!(!file.player_keys.is_empty() && !file.attempts.is_empty());
    assert!(!file.game_attempts.is_empty());
    for case in &file.player_keys {
        let secret = Entropy::new(array(&case.secret));
        let key = player_key(&secret, SubjectId(array(&case.server_id)));
        assert_eq!(hex::encode(key.to_bytes()), case.seed);
    }
    let at_node = file.attempts.iter().map(|case| (Place::Node, case));
    let in_game = file.game_attempts.iter().map(|case| (Place::Game, case));
    for (place, case) in at_node.chain(in_game) {
        if let Some(binding) = &case.binding {
            assert_eq!(game_channel(&bytes(binding)), array(&case.channel));
        }
        let attempt = Attempt {
            place,
            network: Network(array(&case.net)),
            server: SubjectId(array(&case.server_id)),
            client_nonce: array(&case.client_nonce),
            server_nonce: array(&case.server_nonce),
            channel: array(&case.channel),
            expires: case.expires.parse().unwrap(),
        };
        let key = |seed: &str| SigningKey::from_bytes(&array(seed));
        let by_node = attempt.sign_as_node(&key(&case.node_seed));
        let by_player = attempt.sign_as_player(&key(&case.player_seed));
        assert_eq!(hex::encode(by_node), case.node_signature);
        assert_eq!(hex::encode(by_player), case.player_signature);
    }
}

#[test]
fn keys_of_nodes() {
    let file: JoinFile = load("join.json");
    let find = |case: &NodeKeyCase| -> Result<[u8; 32], Code> {
        let mut verifier = Verifier::new(Network(array(&case.net)));
        for wire in &case.known {
            let _ = verifier.process(&bytes(wire), case.now);
        }
        for wire in &case.shown {
            verifier.process(&bytes(wire), case.now)?;
        }
        let server = SubjectId(array(&case.server_id));
        let identity = verifier.identity(server).ok_or(Code::BadChain)?;
        identity.working_key("node", ENDPOINT, case.now).copied()
    };
    let failures: Vec<_> = file
        .node_keys
        .iter()
        .filter(|case| match find(case) {
            Ok(key) => case.key.as_deref() != Some(&hex::encode(key)),
            Err(code) => case.result != code.as_str(),
        })
        .map(|case| case.name.clone())
        .collect();
    report(&failures, file.node_keys.len());
}
