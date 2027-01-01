//! The secrets in the hands of the service.

use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use anyhow::{Context, Result, bail, ensure};
use crustline_core::join::server_key;
use crustline_core::phrase::Entropy;
use crustline_core::record::Network;
use zeroize::Zeroizing;

use super::wire::{self, Request};
use super::{Player, Question, State};

/// The first byte of a file. The secret follows.
const FORMAT: u8 = 1;
const THERE_IS_ONE: &str = "there is a player of this person already";

/// The program that asks, as the system describes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Caller {
    /// Who runs it: on Windows, the security identifier as text.
    pub person: String,
    pub is_administrator: bool,
}

/// A directory with one file for each person and network. Nobody but the
/// service may be able to open it.
pub struct Vault {
    directory: PathBuf,
    /// Players that programs have offered, each under the file that it would
    /// get. One for each person, so that a program cannot fill the memory.
    offers: Mutex<HashMap<String, (PathBuf, Entropy)>>,
}

impl Vault {
    pub fn new(directory: PathBuf) -> Self {
        Self {
            directory,
            offers: Mutex::default(),
        }
    }

    /// What the service says to `request` at the time `now`, in Unix
    /// milliseconds.
    pub fn answer(&self, caller: &Caller, request: &[u8], now: u64) -> Zeroizing<Vec<u8>> {
        match self.fulfil(caller, request, now) {
            Ok(content) => wire::done(&content),
            Err(error) => wire::refusal(&error),
        }
    }

    fn fulfil(&self, caller: &Caller, request: &[u8], now: u64) -> Result<Zeroizing<Vec<u8>>> {
        let (network, request) = Request::decode(request)?;
        let own = || self.file(&caller.person, network);
        let administrator = || {
            ensure!(
                caller.is_administrator,
                "only an administrator may do this; choose \"Run as administrator\""
            );
            Ok(())
        };
        let named = |person: Option<String>| {
            administrator()?;
            self.file(person.as_ref().unwrap_or(&caller.person), network)
        };
        let nothing = Vec::new();
        Ok(Zeroizing::new(match request {
            Request::Create => {
                let mut secret = Zeroizing::new([0; 32]);
                getrandom::fill(secret.as_mut_slice())
                    .map_err(|error| anyhow::anyhow!("no random numbers: {error}"))?;
                write(&own()?, &Entropy::new(*secret))?;
                nothing
            }
            Request::Key(server) => read(&own()?)?.key(server)?.to_vec(),
            Request::Sign(question) => {
                check_server(&question, now)?;
                read(&own()?)?.sign(&question)?.to_vec()
            }
            Request::Words(person) => read(&named(person)?)?.as_bytes().to_vec(),
            Request::Restore(person, secret) => {
                write(&named(person)?, &secret)?;
                nothing
            }
            Request::Forget(person) => {
                let file = named(person)?;
                read(&file)?;
                fs::remove_file(&file).context("cannot remove the player")?;
                nothing
            }
            Request::Look(person) => {
                if person.as_ref().is_some_and(|name| *name != caller.person) {
                    administrator()?;
                }
                let person = person.as_ref().unwrap_or(&caller.person);
                vec![self.look(person, network)? as u8]
            }
            Request::Offer(secret) => {
                let file = own()?;
                ensure!(!exists(&file)?, THERE_IS_ONE);
                self.offers().insert(caller.person.clone(), (file, secret));
                nothing
            }
            Request::Accept(person) => {
                administrator()?;
                let person = person.as_ref().unwrap_or(&caller.person);
                let file = self.file(person, network)?;
                let mut offers = self.offers();
                let offer = offers.get(person).filter(|(place, _)| *place == file);
                let (_, secret) = offer.context("no program has offered a player")?;
                write(&file, secret)?;
                offers.remove(person);
                nothing
            }
        }))
    }

    fn look(&self, person: &str, network: Network) -> Result<State> {
        let file = self.file(person, network)?;
        if exists(&file)? {
            return Ok(State::Player);
        }
        let offers = self.offers();
        let is_offered = offers.get(person).is_some_and(|(place, _)| *place == file);
        Ok(if is_offered {
            State::Offered
        } else {
            State::Nothing
        })
    }

    fn offers(&self) -> MutexGuard<'_, HashMap<String, (PathBuf, Entropy)>> {
        // Each change is a single step, so a panic leaves nothing half done.
        self.offers.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn file(&self, person: &str, network: Network) -> Result<PathBuf> {
        // It becomes the name of a file.
        let is_name = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'-';
        ensure!(
            (1..=184).contains(&person.len()) && person.bytes().all(is_name),
            "this is not the identifier of a person"
        );
        let name = format!("{person}.{}", hex::encode(network.0));
        Ok(self.directory.join(name))
    }
}

/// Only a server that has proven itself gets a signature, so that nobody can
/// collect signatures for a server while the player is somewhere else.
fn check_server(question: &Question, now: u64) -> Result<()> {
    let Question {
        attempt,
        proof,
        known,
        shown,
    } = question;
    let key = server_key(attempt.network, attempt.server, known, shown, now);
    let key = key.map_err(|code| anyhow::anyhow!("this is not the expected server: {code}"))?;
    ensure!(
        attempt.is_signed_by_node(&key, proof),
        "the server has not signed this attempt"
    );
    Ok(())
}

fn read(file: &Path) -> Result<Entropy> {
    let content = match fs::read(file) {
        Ok(content) => Zeroizing::new(content),
        Err(error) if error.kind() == ErrorKind::NotFound => {
            bail!("there is no player of this person in this network")
        }
        Err(error) => return Err(error).context("cannot read the player"),
    };
    match content.split_first() {
        Some((&FORMAT, secret)) if secret.len() == 32 => Ok(Entropy::new(
            secret.try_into().expect("the length is checked"),
        )),
        _ => bail!("the file of the player is damaged; the 24 words bring the player back"),
    }
}

fn exists(file: &Path) -> Result<bool> {
    file.try_exists().context("cannot look for the player")
}

/// Never replaces a player: without the words, that would be the end of it.
fn write(file: &Path, secret: &Entropy) -> Result<()> {
    ensure!(!exists(file)?, THERE_IS_ONE);
    // A crash must not leave half a secret under the final name.
    let mut temporary = file.as_os_str().to_owned();
    temporary.push(".new");
    let temporary = Path::new(&temporary);
    let content = Zeroizing::new([&[FORMAT], secret.as_bytes().as_slice()].concat());
    let written = create(temporary).and_then(|mut new| {
        new.write_all(&content)?;
        new.sync_all()
    });
    written
        .and_then(|()| fs::rename(temporary, file))
        .context("cannot save the player")
}

fn create(path: &Path) -> std::io::Result<fs::File> {
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)
}
