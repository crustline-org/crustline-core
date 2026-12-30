//! Synchronization with a neighbour. The reader always takes the initiative.

use std::sync::Arc;

use anyhow::{Result, ensure};
use crustline_core::DELTA_MS;
use crustline_core::record::RecordHash;

use crate::client::HttpPeer;
use crate::http::Hub;
use crate::store::{Header, HeadsPage, LogPage, MAX_FETCH, Position, Scope};

/// Bounds the work caused by one neighbour in one session.
const MAX_PAGES: usize = 10_000;

/// Most pictures to get from one neighbour in one synchronization.
const MAX_PICTURES: usize = 256;
/// How many pictures in a row a neighbour may not have before the rest is left
/// for the next time. Older Hubs have none.
const MAX_MISSES: usize = 8;

/// Another Hub, as seen by the reader. Its answers are not trusted.
pub trait Peer: Sync {
    /// The games whose servers it stores.
    fn scope(&self) -> impl Future<Output = Result<Scope>> + Send;
    fn log(&self, since: Option<Position>) -> impl Future<Output = Result<LogPage>> + Send;
    fn heads(&self, after: Option<(u8, u64)>) -> impl Future<Output = Result<HeadsPage>> + Send;
    fn fetch(
        &self,
        hashes: Vec<RecordHash>,
    ) -> impl Future<Output = Result<Vec<Vec<Vec<u8>>>>> + Send;
}

/// Brings a Hub up to date with one neighbour. `name` identifies the
/// neighbour in the database.
///
/// Safe to interrupt at any point: the cursor moves only after the records
/// before it have been processed, and receiving a record twice is harmless.
pub async fn pull(hub: &Arc<Hub>, name: &str, peer: &impl Peer) -> Result<()> {
    let session = Session { hub, name, peer };
    let owned = name.to_owned();
    let (cursor, deferred) = hub
        .with_store(move |store, _| Ok((store.cursor(&owned)?, store.deferred(&owned)?)))
        .await?;
    let mut page = peer.log(cursor).await?;
    if page.reset {
        // The end of the log was read before the comparison, so a change made
        // during the comparison is found in the log afterwards.
        let end = page.position;
        if !session.compare_everything().await? {
            return session.process(deferred).await.map(drop);
        }
        session.set_cursor(end).await?;
        page = peer.log(Some(end)).await?;
        ensure!(!page.reset, "the neighbour started a new log meanwhile");
    }
    let mut previous = None;
    let mut may_advance = true;
    for _ in 0..MAX_PAGES {
        let position = page.position;
        ensure!(
            !page.more || previous.is_none_or(|previous| position.pos > previous),
            "the log of the neighbour does not advance"
        );
        previous = Some(position.pos);
        may_advance &= session.process(page.headers).await? && session.is_near(page.now).await?;
        if may_advance {
            session.set_cursor(position).await?;
        }
        if !page.more {
            break;
        }
        page = peer.log(Some(position)).await?;
        ensure!(!page.reset, "the neighbour started a new log meanwhile");
    }
    session.process(deferred).await?;
    let is_complete = may_advance && !page.more;
    if is_complete && hub.with_store(|store, _| Ok(store.is_recovering())).await? {
        let scope = peer.scope().await?;
        let name = name.to_owned();
        hub.with_store(move |store, _| store.finish_recovery(&name, scope))
            .await?;
    }
    Ok(())
}

/// Gets the approved list if this Hub carries it and the neighbour has a newer one.
pub async fn pull_approved(hub: &Arc<Hub>, peer: &HttpPeer) -> Result<()> {
    let is_wanted = hub.with_store(|store, _| Ok(store.carries_approved_list()));
    if is_wanted.await?
        && let Some(file) = peer.approved().await?
    {
        hub.with_store(move |store, _| store.take_approved_list(&file))
            .await?;
    }
    Ok(())
}

/// Gets pictures that this Hub misses.
pub async fn pull_pictures(hub: &Arc<Hub>, peer: &HttpPeer) -> Result<()> {
    let missing = hub
        .with_store(|store, now| store.missing_pictures(MAX_PICTURES, now))
        .await?;
    let mut misses = 0;
    for hash in missing {
        let Some(picture) = peer.picture(hash).await? else {
            misses += 1;
            if misses == MAX_MISSES {
                break;
            }
            continue;
        };
        misses = 0;
        hub.with_store(move |store, now| store.take_picture(&picture, now))
            .await?;
    }
    Ok(())
}

struct Session<'a, P> {
    hub: &'a Arc<Hub>,
    name: &'a str,
    peer: &'a P,
}

impl<P: Peer> Session<'_, P> {
    /// Returns whether the cursor may move to a place after the comparison.
    async fn compare_everything(&self) -> Result<bool> {
        let mut after = None;
        let mut may_advance = true;
        for _ in 0..MAX_PAGES {
            let page = self.peer.heads(after).await?;
            may_advance &= self.process(page.headers).await? && self.is_near(page.now).await?;
            ensure!(
                page.next.is_none() || page.next > after,
                "the list of the neighbour does not advance"
            );
            after = page.next;
            if after.is_none() {
                return Ok(may_advance);
            }
        }
        anyhow::bail!("the list of the neighbour is too long");
    }

    /// Whether the neighbour's clock is not far ahead. If it is, this Hub
    /// cannot tell which records are only early, so it has to read them again.
    async fn is_near(&self, neighbour_now: u64) -> Result<bool> {
        let now = self.hub.with_store(|_, now| Ok(now)).await?;
        Ok(neighbour_now <= now + DELTA_MS)
    }

    async fn set_cursor(&self, position: Position) -> Result<()> {
        let name = self.name.to_owned();
        self.hub
            .with_store(move |store, _| store.set_cursor(&name, position))
            .await
    }

    /// Requests and takes in what is missing, identity records first. Returns
    /// whether the cursor may move past these headers.
    async fn process(&self, headers: Vec<Header>) -> Result<bool> {
        let mut is_complete = true;
        let (identities, others): (Vec<_>, Vec<_>) =
            headers.into_iter().partition(Header::is_identity);
        for group in [identities, others] {
            let name = self.name.to_owned();
            let mut wanted = self
                .hub
                .with_store(move |store, _| store.select_wanted(&name, group))
                .await?;
            while !wanted.is_empty() {
                let batch = &wanted[..wanted.len().min(MAX_FETCH)];
                let hashes: Vec<_> = batch.iter().map(|header| header.hash).collect();
                let answers = self.peer.fetch(hashes).await?;
                ensure!(
                    (1..=batch.len()).contains(&answers.len()),
                    "the neighbour gave a wrong number of answers"
                );
                let rest = wanted.split_off(answers.len());
                let answers: Vec<_> = wanted.into_iter().zip(answers).collect();
                let name = self.name.to_owned();
                is_complete &= self
                    .hub
                    .with_store(move |store, now| store.take_answers(&name, &answers, now))
                    .await?;
                wanted = rest;
            }
        }
        Ok(is_complete)
    }
}
