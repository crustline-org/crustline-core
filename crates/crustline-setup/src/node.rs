//! What the commands do to the node on this machine.

use std::io::Write;
use std::net::{SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use crust_updater::trial::on_trial;
use crust_updater::{Address, Installed, RepoId, Report, SourceStatus, Updater};
use crustline_client::hub::HubClient;
use crustline_core::announcement::Announcement;
use crustline_core::record::{Network, Record, SubjectId};
use crustline_net::hub::HubAddress;
use crustline_net::identity::LocalIdentity;
use crustline_node::home::Home;
use crustline_node::settings::{Settings, Visibility};
use crustline_node::updates::UpdateSettings;
use fs_err as fs;
use jiff::Timestamp;
use semver::Version;

use crate::automatic::{self, Automatic, GameServer, done};
use crate::distribution::Distribution;
use crate::guide::{Guide, Step};
use crate::launch::program_in;
use crate::owner::{
    Answers, choose_identity, choose_settings, choose_updates, create_identity, warnings,
};
use crate::prompt::Prompt;
use crate::service::{self, State};
use crate::updates::check_node;

/// For the node to start, and for the Hubs to list it.
const PATIENCE: Duration = Duration::from_secs(30);

pub struct Installation {
    pub home: Home,
    /// The only version there is, in a container.
    pub fixed: Option<PathBuf>,
}

/// What to install, and whom to trust.
struct Source<'a> {
    distribution: &'a Distribution,
    root: &'a [u8],
    repo_id: Option<RepoId>,
    version: Option<&'a Version>,
}

impl Installation {
    /// Installs the node, or completes and repairs an earlier installation.
    pub fn install(
        &self,
        distribution: Option<&Path>,
        repo_id: Option<RepoId>,
        version: Option<&Version>,
        automatic: &Automatic,
        answers: &Answers,
        prompt: Option<&mut Prompt>,
    ) -> Result<()> {
        ensure!(
            self.fixed.is_none(),
            "the node is already in this container; use `configure`"
        );
        service::check_system(self.home.path())?;
        let (distribution, root) = Distribution::choose(distribution)?;
        let source = Source {
            distribution: &distribution,
            root: &root,
            repo_id,
            version,
        };
        if !automatic.auto {
            introduce(&distribution);
            self.install_one(&source, None, answers, prompt)?;
            return Ok(());
        }
        if distribution.test {
            introduce(&distribution);
        }
        let mut guide = automatic.guide()?;
        let result = self.install_beside(&source, automatic, answers, prompt, guide.as_mut());
        if let (Err(error), Some(guide)) = (&result, &mut guide) {
            guide.fail(error);
        }
        result
    }

    /// Finds the game servers on this machine and gives each a node.
    fn install_beside(
        &self,
        source: &Source,
        automatic: &Automatic,
        answers: &Answers,
        mut prompt: Option<&mut Prompt>,
        mut guide: Option<&mut Guide>,
    ) -> Result<()> {
        // Before anything is changed.
        let mut games = automatic.find(prompt.as_deref_mut(), guide.as_deref_mut())?;
        ensure!(
            games.len() == 1 || (answers.address.is_none() && answers.name.is_none()),
            "--address and --name are for one game server; name it with --server"
        );
        if let Some(guide) = guide.as_deref_mut() {
            guide.tell(Step::Installing);
        }
        for (number, game) in games.iter_mut().enumerate() {
            let node = Self {
                home: game.home(&self.home)?,
                fixed: None,
            };
            service::check_system(node.home.path())?;
            let is_new_server = !node.home.server_identity().exists();
            let answers = game.answer(answers, &node.home)?;
            node.install_one(source, Some(game), &answers, prompt.as_deref_mut())?;
            game.tell(answers.phrase_to.as_deref().filter(|_| is_new_server));
            match guide.as_deref_mut() {
                Some(guide) => {
                    let link = automatic::wait_for_link(&node.home);
                    let link = link.context("the node does not reach the panel")?;
                    guide.servers[number].link = Some(link);
                    guide.tell(Step::Installing);
                }
                None => automatic::show_link(&node.home),
            }
        }
        match guide {
            Some(guide) => automatic::finish(&games, guide),
            None => Ok(()),
        }
    }

    fn install_one(
        &self,
        source: &Source,
        mut game: Option<&mut GameServer>,
        answers: &Answers,
        mut prompt: Option<&mut Prompt>,
    ) -> Result<()> {
        let Source {
            distribution,
            root,
            repo_id,
            version,
        } = *source;
        self.trust(distribution, root, repo_id, prompt.as_deref_mut())?;
        let was_running = service::state(&self.home)? == State::Running;

        let is_new = crust_updater::active_program(self.home.path())?.is_none();
        if is_new {
            println!("Looking for the newest version ...");
            self.install_files(distribution, version)?;
        }
        self.copy_program()?;
        for directory in self.home.writable() {
            fs::create_dir_all(directory)?;
        }
        // The account of the service must exist before files are given to it.
        service::register(&self.home)?;
        service::secure(&self.home)?;
        let has_settings = self.home.settings().exists();
        let mut settings = match &game {
            // Nobody is asked, and the panel shows what is chosen.
            Some(game) => self.decide(distribution, answers, None, game.updates())?,
            None => self.decide(distribution, answers, prompt, None)?,
        };
        if game.is_some() && !has_settings {
            automatic::free_ports(&mut settings, &self.home);
        }
        if was_running {
            service::stop(&self.home)?;
        } else {
            check_port(settings.sign_in_listen())?;
        }
        if let Some(game) = &mut game {
            game.connect(&self.home, &mut settings)?;
        }
        service::secure(&self.home)?;
        match &game {
            Some(_) => self.start_quietly(&settings)?,
            None => self.start_and_report(&settings)?,
        }
        if !is_new {
            println!("\nLooking for the newest version ...");
            self.update(version, false)?;
        }
        service::register_updates(&self.home)
    }

    /// Makes identity and settings without a service, for a container.
    pub fn configure(
        &self,
        distribution: Option<&Path>,
        answers: &Answers,
        prompt: Option<&mut Prompt>,
    ) -> Result<()> {
        let (distribution, root) = Distribution::choose(distribution)?;
        introduce(&distribution);
        // Whoever chose the image has already chosen what is in it.
        let repo_id = distribution.repo_id()?;
        self.trust(&distribution, &root, Some(repo_id), None)?;
        for directory in self.home.writable() {
            fs::create_dir_all(directory)?;
        }
        self.decide(&distribution, answers, prompt, None)?;
        println!(
            "\nUpdates are never installed in a container. Look for them with `update --check`,"
        );
        println!("and replace the image when there is one.");
        println!("\nThe node is ready. Start it now.");
        Ok(())
    }

    /// Makes sure that the owner means the repository of the distribution.
    fn trust(
        &self,
        distribution: &Distribution,
        root: &[u8],
        expected: Option<RepoId>,
        prompt: Option<&mut Prompt>,
    ) -> Result<()> {
        let repo_id = distribution.repo_id()?;
        let installed = if self.home.trusted_root().exists() {
            Some(self.open_updater(Vec::new())?.repo_id()?)
        } else {
            None
        };
        if let Some(installed) = installed {
            ensure!(
                installed == repo_id,
                "{} trusts the repository {installed}, but this installer is for {repo_id}",
                self.home.path().display()
            );
        } else {
            let show = || {
                println!("\nAll updates have to be signed by the repository with this RepoID:\n");
                println!("  {repo_id}\n");
            };
            match (expected, prompt) {
                (Some(expected), _) => ensure!(
                    expected == repo_id,
                    "the RepoID differs from the expected {expected}; do not use this installer"
                ),
                (None, Some(prompt)) => {
                    show();
                    prompt.say(
                        "Compare it with a source that you did not get this installer from, such as\n\
                         another operator. If it differs, the installer is a fake.",
                    )?;
                    ensure!(prompt.confirm("Is it the same?")?, "nothing was installed");
                }
                (None, None) => {
                    show();
                    bail!("--repo-id is needed, because there is no terminal to ask on")
                }
            }
            Updater::init(self.home.path(), root, &repo_id)?;
        }
        distribution.save(&self.home)
    }

    /// Asks the owner for what is not decided yet.
    fn decide(
        &self,
        distribution: &Distribution,
        answers: &Answers,
        mut prompt: Option<&mut Prompt>,
        chosen: Option<UpdateSettings>,
    ) -> Result<Settings> {
        let path = self.home.settings();
        let is_new = !path.exists();
        let mut settings = if path.exists() {
            println!("\nKeeping the settings in {}", path.display());
            Settings::load(&path)?
        } else {
            if chosen.is_none() {
                println!();
            }
            choose_settings(answers, distribution, prompt.as_deref_mut())?
        };
        let is_asked = chosen.is_none();
        settings.update = settings.update.or(chosen);
        let has_answer = prompt.is_some() || answers.updates.is_some();
        if self.fixed.is_none() && settings.update.is_none() && (is_new || has_answer) {
            let sees_players = settings.query.is_some();
            let update = choose_updates(answers, sees_players, prompt.as_deref_mut())?;
            settings.update = Some(update);
        }
        for warning in warnings(&settings).iter().filter(|_| is_asked) {
            println!("\nWarning: {warning}");
        }
        let path = self.home.server_identity();
        if path.exists() {
            LocalIdentity::open(&path)?;
            println!("Keeping the identity of the server");
        } else {
            choose_identity(&path, distribution.network()?, answers, prompt)?;
        }
        // Last, because the node starts only with settings.
        settings.save(&self.home.settings())?;
        Ok(settings)
    }

    fn copy_program(&self) -> Result<()> {
        let source = std::env::current_exe()?;
        let destination = program_in(&self.home);
        if destination.exists() && fs::canonicalize(&source)? == fs::canonicalize(&destination)? {
            return Ok(());
        }
        let directory = destination.parent().expect("the program has a directory");
        fs::create_dir_all(directory)?;
        // A running program can be renamed on every system, but not replaced.
        if destination.exists() {
            let old = destination.with_extension("old");
            let _ = fs::remove_file(&old);
            fs::rename(&destination, old)?;
        }
        fs::copy(source, &destination)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let permissions = std::fs::Permissions::from_mode(0o755);
            fs::set_permissions(&destination, permissions)?;
        }
        Ok(())
    }

    /// Hubs and file servers that may have updates.
    pub fn updater(&self, distribution: &Distribution) -> Result<Updater> {
        let network = distribution.network()?;
        let mut hubs = distribution.hubs.clone();
        if let Ok(settings) = Settings::load(&self.home.settings()) {
            hubs.extend(settings.hubs);
        }
        let mut sources: Vec<Address> = Vec::new();
        for hub in hubs {
            let address = Address::Hub(hub, network);
            if !sources.contains(&address) {
                sources.push(address);
            }
        }
        sources.extend(distribution.sources.iter().cloned().map(Address::from));
        ensure!(!sources.is_empty(), "no source of updates is known");
        self.open_updater(sources)
    }

    /// Waits for another updater that is only looking for updates.
    fn open_updater(&self, sources: Vec<Address>) -> Result<Updater> {
        let root = self.home.path();
        let start = Instant::now();
        loop {
            match Updater::open(root, sources.clone()) {
                Err(crust_updater::Error::Busy(_)) if start.elapsed() < PATIENCE => {
                    if let Some(version) = on_trial(root)? {
                        bail!(
                            "version {version} is still on trial, which takes some minutes; see\n\
                             `crustline-setup status`"
                        );
                    }
                    sleep(Duration::from_millis(500));
                }
                result => return Ok(result?),
            }
        }
    }

    /// Installs the first version. There is no service yet that could be watched.
    fn install_files(&self, distribution: &Distribution, version: Option<&Version>) -> Result<()> {
        let updater = self.updater(distribution)?;
        block_on(async {
            let report = updater.check(Timestamp::now()).await?;
            print_problems(&report);
            let (Installed::New(version) | Installed::AlreadyCurrent(version)) =
                updater.install(&report, version).await?;
            println!("Installed version {version}");
            Ok(())
        })
    }

    /// Shows whether there is a newer version, and installs nothing.
    pub fn check(&self, reveal_address: bool) -> Result<()> {
        self.ensure_not_hidden(reveal_address)?;
        let distribution = Distribution::load(&self.home)?;
        let updater = self.updater(&distribution)?;
        let report = block_on(updater.check(Timestamp::now()))?;
        print_problems(&report);
        let installed = self.version()?;
        match (report.releases.first(), installed) {
            (Some(newest), Some(installed)) if newest.version <= installed => {
                println!("Version {installed} is the newest");
            }
            (Some(newest), Some(_)) if updater.unfit()?.contains_key(&newest.version) => {
                println!("{}", did_not_work(&newest.version));
            }
            (Some(newest), Some(installed)) => println!(
                "Version {} is available, {installed} is installed",
                newest.version
            ),
            (Some(newest), None) => println!("Version {} is available", newest.version),
            (None, _) => println!("No version is offered for this system"),
        }
        Ok(())
    }

    /// Downloads the container image of the newest version, verified like every
    /// other release.
    pub fn image(&self, distribution: Option<&Path>, repo_id: RepoId, output: &Path) -> Result<()> {
        const PLATFORM: &str = "docker-x86_64";
        let (distribution, root) = Distribution::choose(distribution)?;
        introduce(&distribution);
        self.trust(&distribution, &root, Some(repo_id), None)?;
        let updater = self.updater(&distribution)?.platform(PLATFORM);
        block_on(async {
            let report = updater.check(Timestamp::now()).await?;
            print_problems(&report);
            let release = report.releases.first().context("no image is offered")?;
            // Complete or not there at all.
            let partial = output.with_extension("part");
            let mut file = std::fs::File::create(&partial)?;
            updater.fetch(&report, release, &mut file).await?;
            drop(file);
            fs::rename(partial, output)?;
            println!("Saved the image of version {}", release.version);
            Ok(())
        })
    }

    fn version(&self) -> Result<Option<Version>> {
        if self.fixed.is_some() {
            let version = std::env::var("CRUSTLINE_VERSION");
            return Ok(version.ok().and_then(|version| version.parse().ok()));
        }
        Ok(crust_updater::active_program(self.home.path())?.map(|(version, _)| version))
    }

    pub fn status(&self) -> Result<()> {
        let distribution = Distribution::load(&self.home)?;
        let settings = Settings::load(&self.home.settings())?;
        let identity = LocalIdentity::open(&self.home.server_identity())?;
        println!("Network:    {}", describe(&distribution));
        match self.version()? {
            Some(version) => println!("Version:    {version}"),
            None => println!("Version:    unknown"),
        }
        if self.fixed.is_none() {
            let state = match service::state(&self.home)? {
                State::Running if block_on(check_node(&self.home)).is_err() => {
                    "running, but players cannot sign in"
                }
                State::Running => "running",
                State::Stopped => "stopped",
                State::Changing => "starting or stopping",
                State::NotInstalled => "not installed",
            };
            println!("Service:    {state}");
            self.print_updates(settings.update.as_ref())?;
        }
        let name = settings.name.as_deref();
        println!("Server:     {}", name.unwrap_or("named by the game"));
        println!("ServerID:   {}", hex::encode(identity.id().0));
        println!("Address:    {}", settings.address);
        println!("Settings:   {}", self.home.settings().display());
        if settings.hub.enabled {
            let hub = LocalIdentity::open(&self.home.hub_identity())?;
            let port = settings.hub.listen.port();
            let host = &settings.address.host;
            println!(
                "Own Hub:    https://{host}:{port}#{}",
                hex::encode(hub.id().0)
            );
        }
        match settings.visibility {
            Visibility::Private => println!("Visibility: private, no Hub is told"),
            Visibility::Protected => {
                println!("Visibility: protected, players come through");
                for relay in &settings.relays {
                    println!("  {}", relay.host_and_port());
                }
                // To ask the Hubs from here would show them this address.
                println!("  The panel shows whether they work: crustline-setup panel");
            }
            Visibility::Public => {
                println!("Visibility: public");
                for (hub, result) in block_on(listing(&settings, identity.id(), identity.network()))
                {
                    println!(
                        "  {hub}: {}",
                        result.unwrap_or_else(|error| error.to_string())
                    );
                }
            }
        }
        Ok(())
    }

    /// Starts the node and opens the firewall of this machine.
    fn start_quietly(&self, settings: &Settings) -> Result<()> {
        self.start()?;
        done("Installed the program. It also starts with this machine");
        let (ports, door) = ports(settings);
        match service::open_ports_now(&self.home, &ports, door) {
            Ok(true) => done(&format!(
                "Opened port {} in the firewall of this machine",
                settings.listen.port()
            )),
            Ok(false) => {}
            // The panel tries the port from outside and says what to do.
            Err(error) => println!("The firewall could not be changed: {error:#}"),
        }
        Ok(())
    }

    /// Starts the node and waits until players can sign in.
    fn start(&self) -> Result<()> {
        service::start(&self.home)?;
        let start = Instant::now();
        // The service can be running although the node in it keeps failing.
        while let Err(error) = block_on(check_node(&self.home)) {
            ensure!(
                start.elapsed() < PATIENCE,
                "the node does not work: {error:#}; see {}",
                service::log_hint(&self.home)
            );
            sleep(Duration::from_millis(500));
        }
        Ok(())
    }

    /// Starts the node and waits until it can be found, or says why not.
    pub fn start_and_report(&self, settings: &Settings) -> Result<()> {
        self.start()?;
        let start = Instant::now();
        println!("\nThe node is running, also after a restart of this machine.");
        self.report_ports(settings)?;
        let identity = LocalIdentity::open(&self.home.server_identity())?;
        println!("ServerID: {}", hex::encode(identity.id().0));
        if settings.visibility == Visibility::Public && !settings.hubs.is_empty() {
            print!("Waiting for the Hubs ...");
            std::io::stdout().flush()?;
            let mut results;
            loop {
                results = block_on(listing(settings, identity.id(), identity.network()));
                let is_done = results
                    .iter()
                    .all(|(_, result)| result.as_ref().is_ok_and(|text| text == LISTED));
                if is_done || start.elapsed() > PATIENCE {
                    break;
                }
                sleep(Duration::from_secs(1));
            }
            println!();
            for (hub, result) in results {
                println!(
                    "  {hub}: {}",
                    result.unwrap_or_else(|error| error.to_string())
                );
            }
        }
        println!("\nState at any time:  crustline-setup status");
        println!("Open the panel:     crustline-setup panel");
        println!("Install an update:  crustline-setup update");
        Ok(())
    }

    /// Opens the firewall of this machine for the node.
    pub fn open_ports(&self) -> Result<()> {
        ensure!(
            self.fixed.is_none(),
            "do this on the machine, not in the container"
        );
        service::check_system(self.home.path())?;
        let settings = Settings::load(&self.home.settings())?;
        ensure!(
            settings.visibility != Visibility::Protected,
            "nobody needs to reach this machine from outside"
        );
        let (ports, door) = ports(&settings);
        match service::open_ports_now(&self.home, &ports, door)? {
            true => println!("The ports of the node are open in the firewall of this machine."),
            false => println!("This machine has no firewall that refuses connections."),
        }
        Ok(())
    }

    /// Adds the rules for the present settings, or removes them.
    #[cfg(unix)]
    pub fn change_firewall(&self, enable: bool) -> Result<()> {
        if !enable {
            return service::change_rules(&self.home, &[], None);
        }
        let settings = Settings::load(&self.home.settings())?;
        if settings.visibility == Visibility::Protected {
            return service::change_rules(&self.home, &[], None);
        }
        let (ports, door) = ports(&settings);
        service::change_rules(&self.home, &ports, door)
    }

    fn report_ports(&self, settings: &Settings) -> Result<()> {
        if settings.visibility == Visibility::Protected {
            println!(
                "Nobody needs to reach this machine from outside. Keep the port of the game closed\n\
                 in the firewall, because the address can be found where it is open."
            );
            return Ok(());
        }
        let (ports, door) = ports(settings);
        let list = ports.iter().map(|port| format!("TCP {port}"));
        let list = list.chain(door.map(|port| format!("UDP {port}")));
        let list: Vec<_> = list.collect();
        println!(
            "Players and Hubs need to reach {} here.",
            list.join(" and ")
        );
        if self.fixed.is_none()
            && let Some(command) = service::open_ports(&self.home, &ports, door)?
        {
            println!("The firewall is on. Open it with: {command}");
        }
        Ok(())
    }

    /// Turns the own Hub of the node on or off.
    pub fn hub(
        &self,
        enable: bool,
        phrase_to: Option<&Path>,
        prompt: Option<&mut Prompt>,
    ) -> Result<()> {
        if self.fixed.is_none() {
            service::check_system(self.home.path())?;
        }
        let distribution = Distribution::load(&self.home)?;
        let mut settings = Settings::load(&self.home.settings())?;
        if settings.hub.enabled == enable {
            println!("The Hub is already {}.", if enable { "on" } else { "off" });
            return Ok(());
        }
        settings.hub.enabled = enable;
        settings.check()?;
        let path = self.home.hub_identity();
        if enable && !path.exists() {
            println!("The Hub gets an identity and a recovery phrase of its own.");
            create_identity(&path, distribution.network()?, phrase_to, prompt)?;
        }
        settings.save(&self.home.settings())?;
        if self.fixed.is_some() {
            println!("Restart the container to apply this.");
            return self.report_ports(&settings);
        }
        service::secure(&self.home)?;
        if service::state(&self.home)? == State::Running {
            service::stop(&self.home)?;
        }
        self.start_and_report(&settings)
    }

    /// Removes the program. The identity and settings stay unless `everything`.
    pub fn uninstall(&self, everything: bool) -> Result<()> {
        ensure!(self.fixed.is_none(), "remove the container instead");
        service::check_system(self.home.path())?;
        // Never deletes in a directory that is not an installation.
        Distribution::load(&self.home)?;
        service::unregister(&self.home)?;
        let root = self.home.path();
        let mut directories = vec![root.join("releases"), root.join("state")];
        if everything {
            directories.extend(self.home.writable());
        }
        directories.push(root.join("trust"));
        for directory in directories {
            if directory.exists() {
                fs::remove_dir_all(directory)?;
            }
        }
        let _ = fs::remove_file(root.join("updater.lock"));
        let boot = program_in(&self.home);
        service::remove_program(boot.parent().expect("the program has a directory"))?;
        if everything {
            // Fails if the owner keeps something else in it.
            let _ = std::fs::remove_dir(root);
            println!("The node and all its data are removed.");
            // Whoever has not written the words down could never get them back.
            for phrase in automatic::phrases(&self.home) {
                println!(
                    "The key of your server is still in {}. Delete the file yourself.",
                    phrase.display()
                );
            }
        } else {
            println!(
                "The node is removed. Its identity, settings and data are still in {}.",
                root.display()
            );
        }
        Ok(())
    }
}

/// What others need to reach: over TCP, and over UDP.
fn ports(settings: &Settings) -> (Vec<u16>, Option<u16>) {
    let mut ports = vec![settings.listen.port()];
    if settings.hub.enabled {
        ports.push(settings.hub.listen.port());
    }
    (ports, settings.door().map(|(listen, _)| listen.port()))
}

const LISTED: &str = "listed";

/// Asks each Hub whether it knows an address of the server.
async fn listing(
    settings: &Settings,
    id: SubjectId,
    network: Network,
) -> Vec<(HubAddress, Result<String>)> {
    let mut results = Vec::new();
    for hub in &settings.hubs {
        let client = HubClient::new(hub.clone(), network);
        let result = client.server(id).await.map(|entry| {
            let mut records = entry.announcements.iter();
            let is_listed = records.any(|wire| {
                let record = Record::parse(wire).ok();
                record.is_some_and(|record| Announcement::from_record(&record).is_some())
            });
            let text = if is_listed { LISTED } else { "not listed" };
            text.to_owned()
        });
        results.push((hub.clone(), result));
    }
    results
}

pub fn did_not_work(version: &Version) -> String {
    format!(
        "Version {version} did not work here before. To try it again, run\n\
         `crustline-setup update --version {version}`"
    )
}

fn describe(distribution: &Distribution) -> String {
    if distribution.test {
        format!("{} (TEST KEYS)", distribution.name)
    } else {
        distribution.name.clone()
    }
}

fn introduce(distribution: &Distribution) {
    println!("Crustline node for {}", distribution.name);
    if distribution.test {
        println!("\n*** TEST VERSION, signed with test keys. Do not use it for a real server. ***");
    }
}

pub fn print_problems(report: &Report) {
    for (address, status) in &report.sources {
        if *status != SourceStatus::Current {
            println!("  {address}: {status}");
        }
    }
    for (channel, reason) in &report.rejected_channels {
        println!("  channel {channel} refused: {reason}");
    }
    for (path, reason) in &report.unusable_releases {
        println!("  release {path} not usable: {reason}");
    }
}

fn check_port(address: SocketAddr) -> Result<()> {
    TcpListener::bind(address).map(drop).with_context(|| {
        format!(
            "port {} is taken by another program; change `listen` in the settings and run this again",
            address.port()
        )
    })
}

pub fn block_on<T>(future: impl Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("the system can wait for the network")
        .block_on(future)
}
