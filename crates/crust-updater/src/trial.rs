//! Replaces a running version, and goes back if the new one does not work.
//!
//! ```text
//! unpacked -> stopping -> watching -> done, the old version stays on disk
//!                            |
//!                            +-----> returning -> the old version runs again
//! ```
//!
//! Every step is written to `state/update.journal` before it is taken, so that
//! [`Updater::resume`] can finish or undo it after a power failure. In between,
//! the service starts whichever version is active.

use std::path::Path;
use std::time::Duration;

use semver::Version;
use serde::{Deserialize, Serialize};

use crate::error::Error;
use crate::files::remove;
use crate::install::Installation;
use crate::updater::Updater;

const JOURNAL: &str = "update.journal";
/// How often a new version may fail before the old one returns.
const ATTEMPTS: u32 = 3;
/// How long a start may take.
const PATIENCE: Duration = Duration::from_secs(30);
/// How long the owner may keep the service stopped until the trial is put off.
const IDLE: Duration = Duration::from_secs(60);
/// Between two checks. Shorter than the pause before a failed service starts
/// again, so that no failure goes unseen.
const STEP: Duration = Duration::from_secs(2);

/// The service that runs the active version.
pub trait Service {
    fn stop(&mut self) -> Result<(), String>;
    fn start(&mut self) -> Result<(), String>;
    /// Whether somebody has stopped it on purpose. False while it only waits to
    /// be started again after a failure.
    fn is_stopped(&mut self) -> Result<bool, String>;
    /// Whether it does its work, or what is wrong.
    fn check(&mut self) -> Result<(), String>;
    /// Time that has passed since some moment.
    fn clock(&self) -> Duration;
    fn wait(&mut self, time: Duration);
}

/// How long to watch a new version.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Watch {
    /// Until it works for the first time. [`Updater::resume`] has to do the rest.
    UntilItWorks,
    /// Until it has worked for this long.
    For(Duration),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The new version works. The trial goes on if it was watched only until then.
    Works { from: Version, to: Version },
    /// The previous version is active again.
    WentBack {
        from: Version,
        to: Version,
        reason: String,
    },
    /// The change was interrupted before the switch and has been called off.
    CalledOff { to: Version },
    /// The service is stopped, so there is nothing to watch for now.
    Waiting { to: Version },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Journal {
    from: Version,
    to: Version,
    stage: Stage,
    /// Failures of the new version so far.
    #[serde(default)]
    failures: u32,
    /// Whether the last one to watch left on purpose.
    #[serde(default)]
    handed_over: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Stage {
    Stopping,
    Watching,
    Returning { reason: String },
}

impl Installation<'_> {
    fn journal(&self) -> Result<Option<Journal>, Error> {
        self.read(JOURNAL)
    }

    fn save(&self, journal: &Journal) -> Result<(), Error> {
        Ok(self.write(JOURNAL, journal)?)
    }

    fn close(&self) -> Result<(), Error> {
        Ok(remove(&self.state(JOURNAL))?)
    }
}

/// The version that is on trial, if there is one. Needs only to read.
pub fn on_trial(root: &Path) -> Result<Option<Version>, Error> {
    let journal = Installation { root }.journal()?;
    Ok(journal.map(|journal| journal.to))
}

impl Updater {
    /// Switches the service to an unpacked version and watches it.
    pub fn replace(
        &self,
        to: &Version,
        service: &mut impl Service,
        watch: Watch,
    ) -> Result<Outcome, Error> {
        let installation = self.installation();
        if let Some(journal) = installation.journal()? {
            return Err(Error::OnTrial(journal.to));
        }
        let from = installation.active()?.ok_or(Error::NoPrevious)?;
        let mut journal = Journal {
            from,
            to: to.clone(),
            stage: Stage::Stopping,
            failures: 0,
            handed_over: false,
        };
        installation.save(&journal)?;
        if let Err(reason) = service.stop() {
            installation.close()?;
            let _ = service.start();
            return Err(Error::Service(reason));
        }
        if let Err(error) = installation.activate(to) {
            // The old version is still the active one, and must not stay stopped.
            let _ = service.start();
            installation.close()?;
            return Err(error);
        }
        self.start(&mut journal, service)?;
        self.watch(journal, service, watch)
    }

    /// Continues a change that was handed over or interrupted. `None` if there is
    /// none.
    pub fn resume(
        &self,
        service: &mut impl Service,
        watch: Watch,
    ) -> Result<Option<Outcome>, Error> {
        let installation = self.installation();
        let Some(mut journal) = installation.journal()? else {
            return Ok(None);
        };
        match &journal.stage {
            Stage::Stopping if installation.active()?.as_ref() != Some(&journal.to) => {
                service.start().map_err(Error::Service)?;
                installation.close()?;
                return Ok(Some(Outcome::CalledOff { to: journal.to }));
            }
            Stage::Stopping => self.start(&mut journal, service)?,
            Stage::Watching => {
                if service.is_stopped().map_err(Error::Service)? {
                    return Ok(Some(Outcome::Waiting { to: journal.to }));
                }
                // The new version may be what makes the machine fail.
                if !std::mem::take(&mut journal.handed_over) {
                    journal.failures += 1;
                }
                installation.save(&journal)?;
            }
            Stage::Returning { reason } => {
                let reason = reason.clone();
                return self.go_back(journal, service, reason).map(Some);
            }
        }
        self.watch(journal, service, watch).map(Some)
    }

    /// Returns to the version before the present one, because the owner wants to.
    pub fn undo(&self, service: &mut impl Service, reason: &str) -> Result<Outcome, Error> {
        let installation = self.installation();
        let journal = match installation.journal()? {
            Some(journal) if matches!(journal.stage, Stage::Stopping) => {
                return Err(Error::OnTrial(journal.to));
            }
            Some(journal) => journal,
            None => {
                let to = installation.active()?.ok_or(Error::NoPrevious)?;
                let from = installation.previous()?.ok_or(Error::NoPrevious)?;
                // After a return, the record before is that of the failed version.
                if from >= to {
                    return Err(Error::NoPrevious);
                }
                Journal {
                    from,
                    to,
                    stage: Stage::Watching,
                    failures: 0,
                    handed_over: false,
                }
            }
        };
        self.go_back(journal, service, reason.to_owned())
    }

    /// Starts the new version and says so in the journal, in this order: a
    /// service that is stopped during the trial was stopped by the owner.
    fn start(&self, journal: &mut Journal, service: &mut impl Service) -> Result<(), Error> {
        // The trial shows whether it has started.
        let _ = service.start();
        journal.stage = Stage::Watching;
        self.installation().save(journal)
    }

    fn watch(
        &self,
        mut journal: Journal,
        service: &mut impl Service,
        watch: Watch,
    ) -> Result<Outcome, Error> {
        let installation = self.installation();
        // Since when it works without a break, or since when it does not.
        let mut works_since = None;
        let mut fails_since = service.clock();
        let mut failed_checks = 0;
        let mut stopped_since = None;
        let mut reason = "it was interrupted again and again".to_owned();
        while journal.failures < ATTEMPTS {
            let now = service.clock();
            if service.is_stopped().map_err(Error::Service)? {
                if now - *stopped_since.get_or_insert(now) >= IDLE {
                    journal.handed_over = true;
                    installation.save(&journal)?;
                    return Ok(Outcome::Waiting { to: journal.to });
                }
                // Neither for nor against the version.
                works_since = None;
                fails_since = now;
                failed_checks = 0;
                service.wait(STEP);
                continue;
            }
            stopped_since = None;
            match service.check() {
                Ok(()) => {
                    fails_since = service.clock();
                    failed_checks = 0;
                    let works_for = now.saturating_sub(*works_since.get_or_insert(now));
                    match watch {
                        Watch::UntilItWorks => {
                            journal.handed_over = true;
                            installation.save(&journal)?;
                            return Ok(Outcome::Works {
                                from: journal.from,
                                to: journal.to,
                            });
                        }
                        Watch::For(time) if works_for >= time => return self.finish(journal),
                        Watch::For(_) => {}
                    }
                }
                Err(problem) => {
                    reason = problem;
                    failed_checks += 1;
                    let fails_for = service.clock() - fails_since;
                    // One failed check can also be a restart with new settings.
                    let has_ended = works_since.is_some() && failed_checks > 1;
                    if has_ended || fails_for >= PATIENCE {
                        journal.failures += 1;
                        if has_ended || journal.failures == ATTEMPTS {
                            installation.save(&journal)?;
                        } else {
                            // It may hang, and then nobody else restarts it.
                            journal.stage = Stage::Stopping;
                            installation.save(&journal)?;
                            let _ = service.stop();
                            self.start(&mut journal, service)?;
                        }
                        works_since = None;
                        fails_since = service.clock();
                        failed_checks = 0;
                    }
                }
            }
            service.wait(STEP);
        }
        self.go_back(journal, service, reason)
    }

    fn finish(&self, journal: Journal) -> Result<Outcome, Error> {
        let installation = self.installation();
        installation.set_unfit(&journal.to, None)?;
        installation.close()?;
        installation.remove_old_releases()?;
        Ok(Outcome::Works {
            from: journal.from,
            to: journal.to,
        })
    }

    /// Everything here can be repeated after an interruption.
    fn go_back(
        &self,
        mut journal: Journal,
        service: &mut impl Service,
        reason: String,
    ) -> Result<Outcome, Error> {
        let installation = self.installation();
        journal.stage = Stage::Returning {
            reason: reason.clone(),
        };
        installation.save(&journal)?;
        service.stop().map_err(Error::Service)?;
        if installation.active()?.as_ref() != Some(&journal.from) {
            installation.activate(&journal.from)?;
        }
        installation.set_unfit(&journal.to, Some(&reason))?;
        service.start().map_err(Error::Service)?;
        installation.close()?;
        Ok(Outcome::WentBack {
            from: journal.from,
            to: journal.to,
            reason,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::panic::{AssertUnwindSafe, catch_unwind};

    use tempfile::TempDir;

    use super::*;
    use crate::crash;

    const TRIAL: Duration = Duration::from_secs(600);

    /// How the new version behaves. The old one always works.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum New {
        Works,
        DoesNotStart,
        /// Ends this many seconds after each start.
        EndsAfter(u64),
        BringsTheMachineDown,
    }

    struct Machine {
        directory: TempDir,
        new: New,
        clock: Duration,
        /// The version of the process and when it started.
        process: Option<(Version, Duration)>,
        is_stopped: bool,
        starts: u32,
        disk_is_full_while_stopped: bool,
    }

    fn version(major: u64) -> Version {
        Version::new(major, 0, 0)
    }

    impl Machine {
        /// Runs version 1 and has version 2 unpacked.
        fn new(new: New) -> Self {
            let directory = tempfile::tempdir().unwrap();
            // Only the first root itself is needed.
            let trust = directory.path().join("trust");
            fs_err::create_dir_all(&trust).unwrap();
            fs_err::write(trust.join("first-root.json"), "{}").unwrap();
            for major in 0..=2 {
                let release = directory.path().join(format!("releases/{major}.0.0"));
                fs_err::create_dir_all(release).unwrap();
            }
            let mut machine = Self {
                directory,
                new,
                clock: Duration::ZERO,
                process: None,
                is_stopped: false,
                starts: 0,
                disk_is_full_while_stopped: false,
            };
            machine.installation().activate(&version(1)).unwrap();
            machine.start().unwrap();
            machine
        }

        fn installation(&self) -> Installation<'_> {
            let root = self.directory.path();
            Installation { root }
        }

        fn updater(&self) -> Updater {
            Updater::open(self.directory.path(), Vec::new()).unwrap()
        }

        fn active(&self) -> Version {
            self.installation().active().unwrap().unwrap()
        }

        fn running(&self) -> Option<Version> {
            self.process.as_ref().map(|(version, _)| version.clone())
        }

        fn replace(&mut self, watch: Watch) -> Outcome {
            self.updater().replace(&version(2), self, watch).unwrap()
        }

        fn resume(&mut self) -> Option<Outcome> {
            self.updater().resume(self, Watch::For(TRIAL)).unwrap()
        }

        /// The system starts the service with whatever is active.
        fn boot(&mut self) {
            self.process = None;
            self.is_stopped = false;
            self.start().unwrap();
        }
    }

    impl Service for Machine {
        fn stop(&mut self) -> Result<(), String> {
            crash::point();
            self.process = None;
            self.is_stopped = true;
            crash::refuse_writes(self.disk_is_full_while_stopped);
            crash::point();
            Ok(())
        }

        fn start(&mut self) -> Result<(), String> {
            crash::point();
            self.is_stopped = false;
            crash::refuse_writes(false);
            if self.process.is_none() {
                self.starts += 1;
                self.process = Some((self.active(), self.clock));
            }
            crash::point();
            Ok(())
        }

        fn is_stopped(&mut self) -> Result<bool, String> {
            Ok(self.is_stopped)
        }

        fn check(&mut self) -> Result<(), String> {
            let (running, since) = self.process.clone().ok_or("nothing runs")?;
            let works_for = match self.new {
                _ if running == version(1) => return Ok(()),
                New::Works | New::BringsTheMachineDown => return Ok(()),
                New::DoesNotStart => 0,
                New::EndsAfter(seconds) => seconds,
            };
            let age = (self.clock - since).as_secs();
            // The system starts it again 5 seconds after its end.
            if age >= works_for + 5 {
                self.process = Some((running, self.clock));
            }
            if age < works_for {
                Ok(())
            } else {
                Err("no answer".into())
            }
        }

        fn clock(&self) -> Duration {
            self.clock
        }

        fn wait(&mut self, time: Duration) {
            self.clock += time;
            if self.new == New::BringsTheMachineDown && self.running() == Some(version(2)) {
                crash::after(0);
                crash::point();
            }
        }
    }

    fn works() -> Outcome {
        Outcome::Works {
            from: version(1),
            to: version(2),
        }
    }

    #[test]
    fn a_version_that_works_stays() {
        let mut machine = Machine::new(New::Works);
        assert_eq!(machine.replace(Watch::For(TRIAL)), works());
        assert!(machine.clock >= TRIAL);
        assert_eq!(machine.running(), Some(version(2)));
        assert_eq!(on_trial(machine.directory.path()).unwrap(), None);
        // The one before stays, and only that one.
        let releases = machine.directory.path().join("releases");
        assert!(releases.join("1.0.0").exists());
        assert!(!releases.join("0.0.0").exists());
    }

    #[test]
    fn a_version_that_fails_is_replaced_by_the_one_before() {
        for new in [New::DoesNotStart, New::EndsAfter(3), New::EndsAfter(120)] {
            let mut machine = Machine::new(new);
            let outcome = machine.replace(Watch::For(TRIAL));
            let Outcome::WentBack { reason, .. } = outcome else {
                panic!("{new:?}: {outcome:?}");
            };
            assert_eq!(reason, "no answer");
            assert_eq!(machine.running(), Some(version(1)), "{new:?}");
            let unfit = machine.installation().unfit().unwrap();
            assert_eq!(unfit.get(&version(2)), Some(&reason));
            assert_eq!(on_trial(machine.directory.path()).unwrap(), None);
        }
    }

    #[test]
    fn the_players_do_not_wait_long_for_the_old_version() {
        let mut machine = Machine::new(New::DoesNotStart);
        machine.replace(Watch::For(TRIAL));
        assert!(machine.clock < Duration::from_secs(120));
    }

    #[test]
    fn somebody_else_can_watch_the_rest() {
        let mut machine = Machine::new(New::EndsAfter(120));
        assert_eq!(machine.replace(Watch::UntilItWorks), works());
        assert_eq!(machine.clock, Duration::ZERO);
        let root = machine.directory.path();
        assert_eq!(on_trial(root).unwrap(), Some(version(2)));
        let refused = machine.updater().replace(
            &version(2),
            &mut Machine::new(New::Works),
            Watch::UntilItWorks,
        );
        assert!(matches!(refused, Err(Error::OnTrial(_))));
        let outcome = machine.resume().unwrap();
        assert!(matches!(outcome, Outcome::WentBack { .. }), "{outcome:?}");
        assert_eq!(machine.resume(), None);
    }

    #[test]
    fn a_service_that_the_owner_stops_is_not_a_failure() {
        let mut machine = Machine::new(New::Works);
        machine.replace(Watch::UntilItWorks);
        machine.stop().unwrap();
        for _ in 0..10 {
            let outcome = machine.resume().unwrap();
            assert_eq!(outcome, Outcome::Waiting { to: version(2) });
        }
        machine.start().unwrap();
        assert_eq!(machine.resume(), Some(works()));
    }

    #[test]
    fn a_version_that_always_brings_the_machine_down_is_given_up() {
        let mut machine = Machine::new(New::BringsTheMachineDown);
        machine.replace(Watch::UntilItWorks);
        let mut boots = 0;
        while catch_unwind(AssertUnwindSafe(|| machine.resume())).is_err() {
            crash::never();
            machine.boot();
            boots += 1;
        }
        assert_eq!(boots, 3);
        assert_eq!(machine.running(), Some(version(1)));
    }

    #[test]
    fn the_owner_can_go_back_once() {
        let mut machine = Machine::new(New::Works);
        machine.replace(Watch::For(TRIAL));
        let updater = machine.updater();
        let outcome = updater.undo(&mut machine, "the owner").unwrap();
        assert!(matches!(outcome, Outcome::WentBack { .. }));
        assert_eq!(machine.running(), Some(version(1)));
        let again = updater.undo(&mut machine, "the owner");
        assert!(matches!(again, Err(Error::NoPrevious)), "{again:?}");
    }

    /// Scenarios U-5 and U-6 of the plan: an interruption at every single step,
    /// also while the first one is being repaired.
    #[test]
    fn after_any_interruption_a_working_version_runs() {
        thread_local!(static STEPS: Cell<u32> = const { Cell::new(0) });
        // The interruptions are panics, which would fill the output.
        std::panic::set_hook(Box::new(|info| {
            if info
                .payload()
                .downcast_ref::<crash::Interruption>()
                .is_none()
            {
                eprintln!("{info}");
            }
        }));
        for new in [New::Works, New::DoesNotStart, New::EndsAfter(60)] {
            for is_power_failure in [true, false] {
                for steps in 0.. {
                    let mut machine = Machine::new(new);
                    crash::after(steps);
                    let run = AssertUnwindSafe(|| machine.replace(Watch::For(TRIAL)));
                    let is_done = catch_unwind(run).is_ok();
                    crash::never();
                    if !is_done {
                        if is_power_failure {
                            machine.boot();
                        }
                        crash::after(steps % 7);
                        let _ = catch_unwind(AssertUnwindSafe(|| machine.resume()));
                        crash::never();
                        if is_power_failure {
                            machine.boot();
                        }
                        machine.resume();
                    }
                    let place = format!("{new:?}, {steps} steps, power: {is_power_failure}");
                    let active = machine.active();
                    assert_eq!(machine.running(), Some(active.clone()), "{place}");
                    assert_eq!(on_trial(machine.directory.path()).unwrap(), None, "{place}");
                    assert!(new == New::Works || active == version(1), "{place}");
                    let release = format!("releases/{active}");
                    assert!(machine.directory.path().join(release).exists(), "{place}");
                    if is_done {
                        STEPS.with(|total| total.set(total.get() + steps));
                        break;
                    }
                }
            }
        }
        // Otherwise, the interruptions have not happened.
        assert!(STEPS.with(Cell::get) > 60, "{}", STEPS.with(Cell::get));
    }

    #[test]
    fn if_the_switch_fails_the_old_version_starts_again() {
        let mut machine = Machine::new(New::Works);
        let updater = machine.updater();
        machine.disk_is_full_while_stopped = true;
        let result = updater.replace(&version(2), &mut machine, Watch::UntilItWorks);
        assert!(matches!(result, Err(Error::Io(_))), "{result:?}");
        assert_eq!(machine.starts, 2);
        assert_eq!(machine.running(), Some(version(1)));
        assert_eq!(on_trial(machine.directory.path()).unwrap(), None);
    }

    #[test]
    fn a_first_installation_has_nothing_to_go_back_to() {
        let machine = Machine::new(New::Works);
        fs_err::remove_dir_all(machine.directory.path().join("state")).unwrap();
        let mut service = Machine::new(New::Works);
        let updater = machine.updater();
        let result = updater.replace(&version(2), &mut service, Watch::UntilItWorks);
        assert!(matches!(result, Err(Error::NoPrevious)));
        assert_eq!(service.running(), Some(version(1)));
    }
}
