//! The keeper of the player's secret.
//!
//! The service holds the secret, and programs of the player get signatures
//! from it, each for one attempt at one server that has proven itself. So a
//! launcher cannot take the secret away. `docs/player-keeper.md` says what
//! this prevents and what it does not.
//!
//! - [`Player`] is what a sign-in needs, whoever holds the secret.
//! - [`Keeper`] asks the service.
//! - [`Vault`] is the service's side: the files, and who may do what.

mod vault;
mod wire;

use anyhow::{Result, bail};
use crustline_core::join::{Attempt, player_key};
use crustline_core::phrase::Entropy;
use crustline_core::record::{Network, SubjectId};
use zeroize::Zeroizing;

pub use vault::{Caller, Vault};
use wire::Request;
pub use wire::{MAX_BYTES, refusal};

/// Somebody who can sign in to servers.
pub trait Player: Send + Sync {
    /// The public key by which this server knows the player.
    fn key(&self, server: SubjectId) -> Result<[u8; 32]>;

    /// Signs the attempt as the player.
    fn sign(&self, question: &Question) -> Result<[u8; 64]>;
}

/// An attempt to sign in, with what proves that it is at the right server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Question {
    pub attempt: Attempt,
    /// The signature of the server for the attempt.
    pub proof: [u8; 64],
    /// Identity records of the server from before. They may have expired.
    pub known: Vec<Vec<u8>>,
    /// Identity records that the server has shown now.
    pub shown: Vec<Vec<u8>>,
}

/// The program holds the secret itself, and has checked the server.
impl Player for Entropy {
    fn key(&self, server: SubjectId) -> Result<[u8; 32]> {
        Ok(player_key(self, server).verifying_key().to_bytes())
    }

    fn sign(&self, question: &Question) -> Result<[u8; 64]> {
        let attempt = &question.attempt;
        Ok(attempt.sign_as_player(&player_key(self, attempt.server)))
    }
}

/// What the keeper has of a person in a network.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Nothing,
    /// A program has offered a player, and an administrator has to accept it.
    Offered,
    Player,
}

type Exchange = dyn Fn(&[u8]) -> Result<Zeroizing<Vec<u8>>> + Send + Sync;

/// The player whose secret the service holds.
pub struct Keeper {
    network: Network,
    exchange: Box<Exchange>,
}

impl Keeper {
    /// `exchange` brings a request to the service and returns its answer.
    pub fn new(network: Network, exchange: Box<Exchange>) -> Self {
        Self { network, exchange }
    }

    /// The service of this computer.
    #[cfg(windows)]
    pub fn of_this_computer(network: Network) -> Result<Self> {
        Ok(Self::new(network, Box::new(crate::windows::keeper::ask)))
    }

    /// The service of this computer.
    #[cfg(not(windows))]
    pub fn of_this_computer(_: Network) -> Result<Self> {
        bail!("the keeper works only on Windows so far")
    }

    /// Has the service make a new secret. Fails if there is one.
    pub fn create(&self) -> Result<()> {
        self.ask(&Request::Create).map(drop)
    }

    /// The secret, for the window that shows the words. Only for an
    /// administrator, as are the next two. `person` is who the player is, if
    /// not the one who runs this program.
    pub fn secret(&self, person: Option<&str>) -> Result<Entropy> {
        let answer = self.ask(&Request::Words(person.map(Into::into)))?;
        sized(&answer).map(Entropy::new)
    }

    /// Hands a secret to the service. Fails if there is one.
    pub fn restore(&self, person: Option<&str>, secret: &Entropy) -> Result<()> {
        let secret = Entropy::new(*secret.as_bytes());
        self.ask(&Request::Restore(person.map(Into::into), secret))
            .map(drop)
    }

    /// Removes the secret. After that, only the words bring the player back.
    pub fn forget(&self, person: Option<&str>) -> Result<()> {
        self.ask(&Request::Forget(person.map(Into::into))).map(drop)
    }

    /// What the keeper has. Only an administrator may ask about somebody else.
    pub fn look(&self, person: Option<&str>) -> Result<State> {
        let answer = self.ask(&Request::Look(person.map(Into::into)))?;
        match answer.as_slice() {
            [0] => Ok(State::Nothing),
            [1] => Ok(State::Offered),
            [2] => Ok(State::Player),
            _ => bail!(wire::MALFORMED),
        }
    }

    /// Offers the player that a program has held itself until now. It counts
    /// only after an administrator has [accepted](Self::accept) it, because
    /// the program knows the secret. Fails if there is a player.
    pub fn offer(&self, secret: &Entropy) -> Result<()> {
        let secret = Entropy::new(*secret.as_bytes());
        self.ask(&Request::Offer(secret)).map(drop)
    }

    /// Takes the player that was offered. Only for an administrator.
    pub fn accept(&self, person: Option<&str>) -> Result<()> {
        self.ask(&Request::Accept(person.map(Into::into))).map(drop)
    }

    fn ask(&self, request: &Request) -> Result<Zeroizing<Vec<u8>>> {
        let request = request.encode(self.network);
        wire::content(&(self.exchange)(&request)?)
    }
}

impl Player for Keeper {
    fn key(&self, server: SubjectId) -> Result<[u8; 32]> {
        sized(&self.ask(&Request::Key(server))?)
    }

    fn sign(&self, question: &Question) -> Result<[u8; 64]> {
        if question.attempt.network != self.network {
            bail!("the player belongs to another network");
        }
        sized(&self.ask(&Request::Sign(Box::new(question.clone())))?)
    }
}

fn sized<const N: usize>(bytes: &[u8]) -> Result<[u8; N]> {
    match bytes.try_into() {
        Ok(bytes) => Ok(bytes),
        Err(_) => bail!(wire::MALFORMED),
    }
}
