//! Where updates can be read from.

use std::fmt;

use crustline_core::record::Network;
use crustline_net::hello::Impostor;
use crustline_net::hub::{HubAddress, HubConnector};
use tokio::sync::Mutex;
use url::Url;

use crate::error::SourceStatus;
use crate::source::Source;
use crate::updater::RepoId;

/// The address of an update source. It decides how to connect, not what to
/// trust: updates are verified in the same way wherever they come from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Address {
    /// A directory with `metadata/` and `targets/`. With `https`, the server
    /// needs a certificate from an authority.
    FileServer(Url),
    /// A Hub of this network, which proves its identity itself.
    Hub(HubAddress, Network),
}

impl From<Url> for Address {
    fn from(url: Url) -> Self {
        Self::FileServer(url)
    }
}

impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::FileServer(url) => url.fmt(f),
            Self::Hub(address, _) => address.fmt(f),
        }
    }
}

/// An address together with the open connection.
#[derive(Debug)]
pub(crate) struct Origin {
    pub(crate) address: Address,
    source: Mutex<Option<Source>>,
}

impl Origin {
    pub(crate) fn new(address: Address) -> Self {
        Self {
            address,
            source: Mutex::default(),
        }
    }

    /// Connects anew. A Hub has to prove its identity again, because it has a
    /// new certificate after every start.
    pub(crate) async fn connect(&self, repository: &RepoId) -> Result<Source, SourceStatus> {
        let source = match &self.address {
            Address::FileServer(url) => {
                Source::new(url).map_err(|error| SourceStatus::Unreachable(error.to_string()))?
            }
            Address::Hub(address, network) => connect_to_hub(address, *network, repository)
                .await
                .map_err(|error| {
                let text = format!("{error:#}");
                if error.is::<Impostor>() {
                    SourceStatus::Rejected(text)
                } else {
                    SourceStatus::Unreachable(text)
                }
            })?,
        };
        *self.source.lock().await = Some(source.clone());
        Ok(source)
    }

    /// Uses the open connection if there is one.
    pub(crate) async fn source(&self, repository: &RepoId) -> Result<Source, SourceStatus> {
        let open = self.source.lock().await.clone();
        match open {
            Some(source) => Ok(source),
            None => self.connect(repository).await,
        }
    }
}

async fn connect_to_hub(
    address: &HubAddress,
    network: Network,
    repository: &RepoId,
) -> anyhow::Result<Source> {
    let hub = HubConnector::new(address.clone(), network);
    let client = hub.connect().await?;
    let source = Source::new(&hub.url(&format!("mirror/{repository}/"))?)?;
    Ok(source.client(client))
}
