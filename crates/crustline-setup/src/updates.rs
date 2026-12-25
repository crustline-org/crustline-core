//! Updates of the running node, on command or as its owner has agreed.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::thread::sleep;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail, ensure};
use crust_updater::trial::{Outcome, Service, Watch, on_trial};
use crust_updater::{Installed, Updater, is_insecure};
use crustline_client::join::{NodeConnection, Target};
use crustline_net::hello;
use crustline_net::identity::LocalIdentity;
use crustline_net::system_clock;
use crustline_net::tls::Connection;
use crustline_node::home::Home;
use crustline_node::query::{Query, Timing};
use crustline_node::settings::{Settings, Visibility};
use crustline_node::updates::{Change, Mode, Report, UpdateSettings, Urgent, Wait};
use jiff::{Timestamp, ZonedDateTime};
use semver::Version;

use crate::distribution::Distribution;
use crate::node::{Installation, block_on, did_not_work, print_problems};
use crate::service::{self, State};

/// For an answer of the node on this machine.
const TIMEOUT: Duration = Duration::from_secs(10);

/// The service of this machine, as the updater sees it.
struct Node<'a> {
    home: &'a Home,
    checks_hub: bool,
    start: Instant,
}

impl<'a> Node<'a> {
    fn new(home: &'a Home, report: &Report) -> Self {
        Self {
            home,
            checks_hub: !report.hub_was_down,
            start: Instant::now(),
        }
    }
}

impl Service for Node<'_> {
    fn stop(&mut self) -> Result<(), String> {
        service::stop().map_err(|error| format!("{error:#}"))
    }

    fn start(&mut self) -> Result<(), String> {
        service::start().map_err(|error| format!("{error:#}"))
    }

    fn is_stopped(&mut self) -> Result<bool, String> {
        let state = service::state().map_err(|error| format!("{error:#}"))?;
        Ok(matches!(state, State::Stopped | State::NotInstalled))
    }

    fn check(&mut self) -> Result<(), String> {
        let check = async {
            check_node(self.home).await?;
            if self.checks_hub {
                check_hub(self.home).await?;
            }
            Ok(())
        };
        block_on(check).map_err(|error: anyhow::Error| format!("{error:#}"))
    }

    fn clock(&self) -> Duration {
        self.start.elapsed()
    }

    fn wait(&mut self, time: Duration) {
        sleep(time);
    }
}

/// Reads the settings. What is wrong with them is not said, because everybody
/// can read the report of an update, and the service, which can write to its
/// settings, could have linked them to a secret file.
fn load_settings(home: &Home) -> Result<Settings> {
    Settings::load(&home.settings()).map_err(|_| anyhow!("the settings cannot be read"))
}

/// Begins to sign in, as a player would. The node has opened its database and
/// its key by then. It is not finished, because that would leave a player.
pub async fn check_node(home: &Home) -> Result<()> {
    let settings = load_settings(home)?;
    let identity = LocalIdentity::open(&home.server_identity())?;
    let target = Target {
        network: identity.network(),
        server: identity.id(),
        identity: &[],
    };
    let sign_in = async {
        let mut node = NodeConnection::open(on_this_machine(settings.sign_in_listen())).await?;
        node.begin(&target, system_clock()).await
    };
    let result = tokio::time::timeout(TIMEOUT, sign_in).await;
    result
        .context("it does not answer in time")
        .flatten()
        .context("players cannot sign in")?;
    Ok(())
}

/// The Hub inside the node, if there is one.
async fn check_hub(home: &Home) -> Result<()> {
    let settings = load_settings(home)?;
    if !settings.hub.enabled {
        return Ok(());
    }
    let identity = LocalIdentity::open(&home.hub_identity())?;
    let proof = async {
        let mut hub = Connection::open(on_this_machine(settings.hub.listen)).await?;
        hello::verify(&mut hub, identity.network(), Some(identity.id())).await
    };
    let result = tokio::time::timeout(TIMEOUT, proof).await;
    result
        .context("it does not answer in time")
        .flatten()
        .context("the own Hub does not work")?;
    Ok(())
}

/// Where to reach something that listens on this address.
fn on_this_machine(listen: SocketAddr) -> SocketAddr {
    let address = match listen.ip() {
        IpAddr::V4(address) if address.is_unspecified() => Ipv4Addr::LOCALHOST.into(),
        IpAddr::V6(address) if address.is_unspecified() => Ipv6Addr::LOCALHOST.into(),
        address => address,
    };
    SocketAddr::new(address, listen.port())
}

/// How many players the game reports. `None` if it cannot be asked or does not
/// answer.
fn players(settings: &Settings) -> Option<u64> {
    let query = settings.query.as_ref()?;
    let query = Query {
        host: query.address.host.clone(),
        port: query.address.port,
        name: None,
        encoding: query.encoding,
        timing: Timing::default(),
    };
    Some(block_on(query.ask()).ok()?.players)
}

impl Installation {
    /// Installs a version on command, and leaves the longer part of its trial to
    /// the scheduled update.
    pub fn update(&self, version: Option<&Version>, reveal_address: bool) -> Result<()> {
        self.ensure_updatable()?;
        self.ensure_not_hidden(reveal_address)?;
        let distribution = Distribution::load(&self.home)?;
        let updater = self.updater(&distribution)?;
        if let Some(version) = on_trial(self.home.path())? {
            drop(updater);
            service::start_update()?;
            bail!(
                "version {version} is still on trial, which takes some minutes; see\n\
                 `crustline-setup status`"
            );
        }
        let offered = block_on(updater.check(Timestamp::now()))?;
        print_problems(&offered);
        let installed = updater.installed()?.context("no version is installed")?;
        let candidates = updater.candidates(&offered)?;
        let Some(version) = version.or(candidates.first().map(|release| &release.version)) else {
            match offered.releases.first() {
                Some(newest) if newest.version > installed => {
                    println!("{}", did_not_work(&newest.version));
                }
                _ => println!("Version {installed} is the newest"),
            }
            return Ok(());
        };
        if service::state()? == State::Stopped {
            match block_on(updater.install(&offered, Some(version)))? {
                Installed::New(_) => println!("Installed version {version}"),
                Installed::AlreadyCurrent(_) => println!("Version {version} is already installed"),
            }
            println!("The node was not running and stays stopped.");
            return Ok(());
        }
        if let Installed::AlreadyCurrent(_) = block_on(updater.unpack(&offered, version))? {
            println!("Version {version} is already installed");
            return Ok(());
        }
        println!("Starting version {version} ...");
        let mut report = Report::load(&self.home.update_report());
        let outcome = self.replace(&updater, version, &mut report, Watch::UntilItWorks)?;
        drop(updater);
        if let Outcome::WentBack { from, to, reason } = outcome {
            bail!("version {to} does not work here: {reason}\nVersion {from} is running again");
        }
        println!("Installed version {version}");
        service::start_update()?;
        self.start_and_report(&Settings::load(&self.home.settings())?)?;
        println!("If version {version} fails in the next minutes, version {installed} returns.");
        Ok(())
    }

    /// What the system calls regularly: finishes what was interrupted, then
    /// installs what the owner allows.
    pub fn update_as_agreed(&self) -> Result<()> {
        self.ensure_updatable()?;
        let distribution = Distribution::load(&self.home)?;
        let path = self.home.update_report();
        let mut report = Report::load(&path);
        let updater = self.updater(&distribution)?;
        let watch = Watch::For(distribution.trial());
        let mut node = Node::new(&self.home, &report);
        if let Some(outcome) = updater.resume(&mut node, watch)? {
            announce(&outcome);
            record(&mut report, &outcome);
            report.save(&path)?;
            if let Outcome::Waiting { .. } = outcome {
                return Ok(());
            }
        }
        let result = self.look(&updater, &mut report);
        report.problem = result.as_ref().err().map(ToString::to_string);
        report.save(&path)?;
        if let Some(version) = result? {
            println!("Installing version {version}");
            let outcome = self.replace(&updater, &version, &mut report, watch)?;
            announce(&outcome);
        }
        Ok(())
    }

    /// Looks for a version that may be installed now, and unpacks it.
    fn look(&self, updater: &Updater, report: &mut Report) -> Result<Option<Version>> {
        let settings = load_settings(&self.home)?;
        let update = settings.update.as_ref();
        if update.is_some_and(|update| update.mode == Mode::Off) {
            report.available = None;
            return Ok(None);
        }
        self.ensure_not_hidden(false)?;
        let offered = block_on(updater.check(Timestamp::now()))?;
        print_problems(&offered);
        report.checked = Some(Timestamp::now());
        let candidates = updater.candidates(&offered)?;
        let players = || players(&settings);
        let Some(version) = report.choose(&candidates, update, &ZonedDateTime::now(), players)
        else {
            return Ok(None);
        };
        if service::state()? == State::Stopped {
            // The owner has a reason, and nobody would notice a failure.
            if let Some(available) = &mut report.available {
                available.wait = Some(Wait::Stopped);
            }
            return Ok(None);
        }
        block_on(updater.unpack(&offered, &version))?;
        Ok(Some(version))
    }

    /// Goes back to the version before the present one. A later one is installed
    /// when there is one.
    pub fn go_back(&self) -> Result<()> {
        self.ensure_updatable()?;
        // It may be watching the version that the owner wants to leave.
        service::stop_update()?;
        let distribution = Distribution::load(&self.home)?;
        let mut report = Report::load(&self.home.update_report());
        let mut node = Node::new(&self.home, &report);
        let updater = self.updater(&distribution)?;
        let result = updater.undo(&mut node, "you went back");
        drop(updater);
        let Ok(outcome) = result else {
            // Whatever was interrupted has to go on.
            service::start_update()?;
            return Err(result.unwrap_err().into());
        };
        record(&mut report, &outcome);
        report.save(&self.home.update_report())?;
        announce(&outcome);
        self.start_and_report(&Settings::load(&self.home.settings())?)
    }

    fn replace(
        &self,
        updater: &Updater,
        version: &Version,
        report: &mut Report,
        watch: Watch,
    ) -> Result<Outcome> {
        report.hub_was_down = block_on(check_hub(&self.home)).is_err();
        report.available = None;
        report.save(&self.home.update_report())?;
        let mut node = Node::new(&self.home, report);
        let outcome = updater.replace(version, &mut node, watch)?;
        record(report, &outcome);
        report.save(&self.home.update_report())?;
        Ok(outcome)
    }

    /// Updates do not come through the relays yet, so whoever offers them would
    /// see the address of a protected server.
    pub fn ensure_not_hidden(&self, reveal_address: bool) -> Result<()> {
        let is_hidden = load_settings(&self.home)?.visibility == Visibility::Protected;
        ensure!(
            reveal_address || !is_hidden,
            "nobody looks for updates of a protected server, because the Hubs would see its \
             address. They would not hear which server it is. If you accept that, run\n\
             `crustline-setup update --reveal-address`"
        );
        Ok(())
    }

    fn ensure_updatable(&self) -> Result<()> {
        ensure!(
            self.fixed.is_none(),
            "the node is part of this image; replace the image instead"
        );
        service::check_system(self.home.path())
    }

    pub fn print_updates(&self, settings: Option<&UpdateSettings>) -> Result<()> {
        println!("Updates:    {}", describe(settings));
        if let Some(version) = on_trial(self.home.path())? {
            println!("  {version} is on trial. If it fails, the version before returns");
        }
        if is_insecure(self.home.path())? {
            println!("  WARNING: the installed version has a known security hole");
        }
        let report = Report::load(&self.home.update_report());
        if let Some(available) = &report.available {
            let version = &available.version;
            match &available.wait {
                Some(wait) => println!("  {version} is available: {wait}"),
                None => println!("  {version} is available"),
            }
        }
        if let Some(Change {
            to,
            failure: Some(reason),
            ..
        }) = &report.last
        {
            println!("  {to} was replaced by the version before: {reason}");
        }
        if let Some(problem) = &report.problem {
            println!("  The last look for updates has failed: {problem}");
        }
        Ok(())
    }
}

fn describe(settings: Option<&UpdateSettings>) -> &'static str {
    let Some(settings) = settings else {
        return "only by you, because nothing else is chosen yet";
    };
    let is_urgent_automatic = [settings.critical, settings.mandatory] != [Urgent::Notify; 2];
    match settings.mode {
        Mode::AutoDelayed => "by themselves",
        Mode::AutoSecurity if is_urgent_automatic => "urgent ones by themselves, others by you",
        Mode::AutoSecurity | Mode::Manual => "only by you",
        Mode::Off => "off. You are not told about security holes that are closed",
    }
}

fn announce(outcome: &Outcome) {
    match outcome {
        Outcome::Works { to, .. } => println!("Version {to} works"),
        Outcome::WentBack { from, to, reason } => {
            println!("Version {to} was replaced by {from}: {reason}");
        }
        Outcome::CalledOff { to } => println!("The change to version {to} was interrupted"),
        Outcome::Waiting { to } => println!("Version {to} is on trial, but the node is stopped"),
    }
}

fn record(report: &mut Report, outcome: &Outcome) {
    let (from, to, failure) = match outcome {
        Outcome::Works { from, to } => (from, to, None),
        Outcome::WentBack { from, to, reason } => (from, to, Some(reason.clone())),
        Outcome::CalledOff { .. } | Outcome::Waiting { .. } => return,
    };
    report.last = Some(Change {
        at: Timestamp::now(),
        from: from.clone(),
        to: to.clone(),
        failure,
    });
}
