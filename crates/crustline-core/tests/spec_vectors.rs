//! Runs the test vectors that accompany CRUST-1 and CRUST-2.

use std::path::Path;

use crustline_core::identity::RootKeys;
use crustline_core::phrase::Entropy;
use crustline_core::record::Network;
use crustline_core::verifier::Verifier;
use crustline_core::{Code, cbor, signature};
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
