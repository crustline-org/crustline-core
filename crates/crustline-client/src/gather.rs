//! Asks several Hubs at the same time without depending on any of them.
//!
//! A Hub can be switched off, hang, or stop in the middle of an answer. The
//! others are not held up by that, and what a Hub has already delivered counts.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use anyhow::Error;
use crustline_core::record::SubjectId;
use tokio::task::JoinSet;
use tokio::time::{Instant, timeout_at};

use crate::hub::{Entry, HubClient};

#[derive(Clone)]
pub enum Question {
    /// All servers and projects, or those of one game.
    Servers(Option<String>),
    /// One server, without its project.
    Server(SubjectId),
    /// One server with how it looks while a player waits to come in.
    Visit(SubjectId),
}

/// What one Hub has delivered.
#[derive(Default)]
pub struct Answer {
    /// Not verified. Without `Outcome::Complete`, some may be missing.
    pub entries: Vec<Entry>,
    pub outcome: Outcome,
}

#[derive(Default)]
pub enum Outcome {
    Complete,
    Failed(Error),
    /// The Hub had not finished when the time was over.
    #[default]
    Unfinished,
}

/// Returns one answer for each Hub, in the same order.
///
/// Returns when all Hubs have finished, or after `patience` as soon as at least
/// one server is known.
pub async fn gather(hubs: Vec<HubClient>, question: &Question, patience: Duration) -> Vec<Answer> {
    let answers: Vec<_> = hubs.iter().map(|_| Arc::default()).collect();
    let mut tasks = JoinSet::new();
    for (hub, answer) in hubs.into_iter().zip(&answers) {
        tasks.spawn(ask(hub, question.clone(), Arc::clone(answer)));
    }
    let deadline = Instant::now() + patience;
    let is_enough = || {
        let mut known = answers.iter().map(has_servers);
        Instant::now() >= deadline && known.any(|known| known)
    };
    while !is_enough() {
        let next = tasks.join_next();
        // After the deadline, looks regularly whether something has arrived.
        let limit = deadline.max(Instant::now() + Duration::from_millis(50));
        if let Ok(None) = timeout_at(limit, next).await {
            break;
        }
    }
    drop(tasks);
    answers.iter().map(|answer| take(answer)).collect()
}

async fn ask(hub: HubClient, question: Question, answer: Arc<Mutex<Answer>>) {
    let deliver = |entries| change(&answer, |answer| answer.entries.extend(entries));
    let result = match question {
        Question::Servers(game) => servers_and_projects(&hub, game.as_deref(), deliver).await,
        Question::Server(id) => hub.server(id).await.map(|entry| deliver(vec![entry])),
        Question::Visit(id) => {
            let entry = hub.server_with_profile(id).await;
            entry.map(|entry| deliver(vec![entry]))
        }
    };
    let outcome = result.map_or_else(Outcome::Failed, |()| Outcome::Complete);
    change(&answer, |answer| answer.outcome = outcome);
}

async fn servers_and_projects(
    hub: &HubClient,
    game: Option<&str>,
    deliver: impl Fn(Vec<Entry>),
) -> Result<(), Error> {
    hub.servers(game, &deliver).await?;
    hub.projects(game, &deliver).await
}

fn has_servers(answer: &Arc<Mutex<Answer>>) -> bool {
    let is_server = |entry: &Entry| !entry.announcements.is_empty();
    change(answer, |answer| answer.entries.iter().any(is_server))
}

fn change<T>(answer: &Mutex<Answer>, action: impl FnOnce(&mut Answer) -> T) -> T {
    action(&mut answer.lock().unwrap_or_else(PoisonError::into_inner))
}

fn take(answer: &Mutex<Answer>) -> Answer {
    change(answer, std::mem::take)
}
