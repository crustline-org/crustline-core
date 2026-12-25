//! Announces this Hub, so that others can find it.

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Result, ensure};
use crustline_core::cbor;
use crustline_core::hub_announcement::{CATALOG, HubAnnouncement, HubEndpoint, PEX, SYNC};
use crustline_net::hub::HubAddress;
use crustline_net::identity::LocalIdentity;
use tokio::sync::watch;

use crate::http::Hub;
use crate::neighbour::Introduction;
use crate::store::State;

/// Much shorter than the lifetime of an announcement.
const RENEWAL: Duration = Duration::from_secs(6 * 3600);
const RETRY: Duration = Duration::from_secs(60);
/// Leaves room for the other parts of the record, in bytes.
const MAX_BODY: usize = 1500;

pub(crate) struct Announcer {
    hub: Arc<Hub>,
    identity: LocalIdentity,
    address: HubAddress,
    announcement: HubAnnouncement,
}

impl Announcer {
    pub fn new(
        hub: Arc<Hub>,
        identity: LocalIdentity,
        address: HubAddress,
        games: &[String],
    ) -> Result<Self> {
        let announcement = HubAnnouncement {
            endpoints: vec![HubEndpoint {
                host: address.host().to_owned(),
                port: address.port(),
            }],
            capabilities: [CATALOG, SYNC, PEX].map(String::from).into(),
            games: (!games.is_empty()).then(|| games.to_vec()),
        };
        ensure!(
            cbor::encode(&announcement.to_body()).len() <= MAX_BODY,
            "the list of games is too long to be announced; store all games or fewer ones"
        );
        Ok(Self {
            hub,
            identity,
            address,
            announcement,
        })
    }

    pub async fn run(mut self, introduction: watch::Sender<Introduction>) {
        loop {
            let pause = match self.announce().await {
                Ok(records) => {
                    introduction.send_replace(records);
                    RENEWAL
                }
                Err(error) => {
                    eprintln!("cannot announce this Hub: {error:#}");
                    RETRY
                }
            };
            tokio::time::sleep(pause).await;
        }
    }

    /// Signs a new announcement and stores it here, from where neighbours that
    /// read this Hub get it.
    async fn announce(&mut self) -> Result<Introduction> {
        let check = self
            .hub
            .with_store(|store, now| Ok((store.state(now), now)));
        let (state, now) = check.await?;
        ensure!(
            state != State::ClockSuspect,
            "the system clock is behind a time that this Hub has already seen"
        );
        let record = self.identity.announce_hub(&self.announcement, now)?;
        let proof = self.identity.records();
        let records = proof.into_iter().chain([&record]);
        let records: Introduction = Arc::new(records.map(|record| record.wire().into()).collect());
        let (own, id, address) = (
            records.clone(),
            self.identity.id(),
            self.address.to_string(),
        );
        self.hub
            .with_store(move |store, now| {
                let wires: Vec<_> = own.iter().map(Vec::as_slice).collect();
                for result in store.publish(&wires, now)? {
                    result
                        .map_err(|code| anyhow::anyhow!("the announcement is refused: {code}"))?;
                }
                // So that it is in the answers to `GET /crustline/v1/hubs`.
                store.remember_hub(id, &address, false, now)
            })
            .await?;
        Ok(records)
    }
}
