//! A program and the service, with the real pipe of Windows between them.
#![cfg(windows)]

use std::time::{Duration, Instant};

use crustline_chip::activation::Activator;
use crustline_chip::tpm::Key;
use crustline_chip::windows::{pipe, service};

#[test]
fn the_service_answers_one_program_after_another() {
    std::thread::spawn(|| service::device_check_in_foreground(std::future::pending()));
    // Not a key of any chip, so the answer is a refusal, whether this
    // computer has a chip or not.
    let key = Key {
        public: vec![1; 300],
        private: vec![2; 200],
    };
    let refusal = || {
        pipe::Service
            .activate(&key, &[3; 50], &[4; 256])
            .unwrap_err()
            .to_string()
    };

    let start = Instant::now();
    let mut first = refusal();
    while first.contains("not installed") && start.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(50));
        first = refusal();
    }
    for answer in [first, refusal(), refusal()] {
        assert!(
            answer.contains("TPM") || answer.contains("the chip refused"),
            "{answer}"
        );
    }
}
