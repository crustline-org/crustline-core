//! One-time tokens, with which a player who has signed in enters the game.
//!
//! Whoever has the token is taken for the player, because the node cannot see
//! the connection to the game. So a token is short-lived and works once.
//!
//! Tokens are only in memory. When the node stops, all of them are void.

use std::collections::BTreeMap;

use anyhow::Result;
use crustline_net::random;
use sha2::{Digest, Sha256};

use crate::accounts::Ban;
use crate::newest::Newest;

/// In milliseconds. The player gets the token before the game starts, and a
/// large game takes minutes to load.
pub const LIFETIME: u64 = 5 * 60_000;
/// Most tokens that are open at the same time. Many more than strangers can
/// cause within the lifetime of a token from a few addresses.
const MAX_OPEN: usize = 100_000;
/// 100 bits. Some games can pass a token only as a nickname, and those allow
/// about 20 characters.
const LENGTH: usize = 20;
const ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

/// Who comes into the game.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Visitor {
    pub player: [u8; 32],
    /// What the player wants to be called. Others may use the same name.
    pub nickname: Option<String>,
    pub is_new: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Redeemed {
    Welcome(Visitor),
    /// The player was banned after signing in.
    Banned(Ban),
    /// Unknown, used or too old.
    Invalid,
}

struct Open {
    visitor: Visitor,
    expires: u64,
    ban: Option<Ban>,
}

pub struct Tokens {
    /// By their hashes, so that the time a search takes says nothing about the
    /// tokens.
    open: Newest<[u8; 32], Open>,
    /// The hash of the only token that each player has.
    by_player: BTreeMap<[u8; 32], [u8; 32]>,
}

impl Default for Tokens {
    fn default() -> Self {
        Self {
            open: Newest::new(MAX_OPEN),
            by_player: BTreeMap::new(),
        }
    }
}

impl Tokens {
    /// Returns a new token and when it expires. An earlier token of the same
    /// player stops working.
    pub fn issue(&mut self, visitor: Visitor, now: u64) -> Result<(String, u64)> {
        let letters = random::<LENGTH>()?.map(|byte| char::from(ALPHABET[usize::from(byte % 32)]));
        let token: String = letters.iter().collect();
        let expires = now + LIFETIME;
        let hash = hash(&token);
        if let Some(earlier) = self.by_player.insert(visitor.player, hash) {
            self.open.remove(&earlier);
        }
        let open = Open {
            visitor,
            expires,
            ban: None,
        };
        if let Some(displaced) = self.open.insert(hash, open) {
            self.by_player.remove(&displaced.visitor.player);
        }
        Ok((token, expires))
    }

    pub fn redeem(&mut self, token: &str, now: u64) -> Redeemed {
        let Some(open) = self.open.remove(&hash(token)) else {
            return Redeemed::Invalid;
        };
        self.by_player.remove(&open.visitor.player);
        match open.ban {
            _ if open.expires <= now => Redeemed::Invalid,
            Some(ban) if ban.is_active(now) => Redeemed::Banned(ban),
            _ => Redeemed::Welcome(open.visitor),
        }
    }

    /// Keeps a player out who has a token already.
    pub fn ban(&mut self, ban: &Ban) {
        let hash = self.by_player.get(&ban.player);
        if let Some(open) = hash.and_then(|hash| self.open.get_mut(hash)) {
            open.ban = Some(ban.clone());
        }
    }
}

fn hash(token: &str) -> [u8; 32] {
    Sha256::digest(token).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn visitor(player: u8) -> Visitor {
        Visitor {
            player: [player; 32],
            nickname: None,
            is_new: true,
        }
    }

    #[test]
    fn a_token_works_once_and_not_for_long() {
        let mut tokens = Tokens::default();
        let (token, expires) = tokens.issue(visitor(1), 10).unwrap();
        assert_eq!(token.len(), 20);
        assert_eq!(expires, 10 + LIFETIME);
        assert_eq!(tokens.redeem(&token, 11), Redeemed::Welcome(visitor(1)));
        assert_eq!(tokens.redeem(&token, 11), Redeemed::Invalid);
        let (token, expires) = tokens.issue(visitor(1), 10).unwrap();
        assert_eq!(tokens.redeem(&token, expires), Redeemed::Invalid);
    }

    #[test]
    fn only_the_latest_token_of_a_player_works() {
        let mut tokens = Tokens::default();
        let (first, _) = tokens.issue(visitor(1), 0).unwrap();
        let (other, _) = tokens.issue(visitor(2), 0).unwrap();
        let (second, _) = tokens.issue(visitor(1), 0).unwrap();
        assert_eq!(tokens.redeem(&first, 1), Redeemed::Invalid);
        assert_eq!(tokens.redeem(&other, 1), Redeemed::Welcome(visitor(2)));
        assert_eq!(tokens.redeem(&second, 1), Redeemed::Welcome(visitor(1)));
    }

    #[test]
    fn a_ban_reaches_tokens_that_are_open() {
        let mut tokens = Tokens::default();
        let ban = Ban {
            player: [1; 32],
            reason: "spam".into(),
            created: 1,
            expires: None,
            lifted: None,
        };
        let (token, _) = tokens.issue(visitor(1), 0).unwrap();
        let (other, _) = tokens.issue(visitor(2), 0).unwrap();
        tokens.ban(&ban);
        assert_eq!(tokens.redeem(&token, 2), Redeemed::Banned(ban));
        assert_eq!(tokens.redeem(&other, 2), Redeemed::Welcome(visitor(2)));
    }
}
