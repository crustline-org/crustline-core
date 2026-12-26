//! Many players at the same time.

use std::net::{Ipv4Addr, SocketAddr};
use std::time::{Duration, Instant};

use anyhow::Result;
use tokio::io::AsyncReadExt;
use tokio::net::{TcpStream, UdpSocket};
use tokio::task::JoinSet;
use tokio::time::{MissedTickBehavior, interval_at, timeout};

use crate::game::HEAD;

/// How long the last answers may take.
const FAREWELL: Duration = Duration::from_millis(700);

#[derive(Clone, Copy)]
pub struct Load {
    players: u32,
    /// Packets per second of each player. Each of them is answered.
    rate: u32,
    size: usize,
    answer: u32,
}

impl Load {
    pub const fn new(players: u32, rate: u32, size: usize, answer: u32) -> Self {
        Self {
            players,
            rate,
            size,
            answer,
        }
    }
}

#[derive(Default)]
pub struct Outcome {
    pub sent: usize,
    /// In milliseconds, from a packet to its answer. Sorted.
    pub times: Vec<f32>,
}

impl Outcome {
    pub fn quantile(&self, quantile: f64) -> f32 {
        let index = (self.times.len() as f64 * quantile) as usize;
        self.times.get(index).copied().unwrap_or(f32::NAN)
    }
}

pub async fn play(address: SocketAddr, load: Load, time: Duration) -> Result<Outcome> {
    let mut players = JoinSet::new();
    let start = Instant::now() + Duration::from_millis(100);
    for number in 0..load.players {
        players.spawn(play_one(address, load, time, start, number));
    }
    let mut outcome = Outcome::default();
    while let Some(one) = players.join_next().await {
        let one = one??;
        outcome.sent += one.sent;
        outcome.times.extend(one.times);
    }
    outcome.times.sort_by(f32::total_cmp);
    Ok(outcome)
}

async fn play_one(
    address: SocketAddr,
    load: Load,
    time: Duration,
    start: Instant,
    number: u32,
) -> Result<Outcome> {
    // An address of its own, as real players have.
    let [_, _, high, low] = number.to_be_bytes();
    let socket = UdpSocket::bind((Ipv4Addr::new(127, 1, high, low), 0)).await?;
    socket.connect(address).await?;
    let period = Duration::from_secs(1) / load.rate;
    // Not all at the same moment.
    let start = start + period * number / load.players;
    let mut outcome = Outcome::default();
    let send = async {
        let mut clock = interval_at(start.into(), period);
        clock.set_missed_tick_behavior(MissedTickBehavior::Burst);
        let mut packet = vec![0; load.size.max(HEAD)];
        packet[8..HEAD].copy_from_slice(&load.answer.to_le_bytes());
        let count = (time.as_secs_f64() * f64::from(load.rate)) as usize;
        for _ in 0..count {
            clock.tick().await;
            let now = start.elapsed().as_nanos() as u64;
            packet[..8].copy_from_slice(&now.to_le_bytes());
            socket.send(&packet).await?;
        }
        tokio::time::sleep(FAREWELL).await;
        Ok::<_, anyhow::Error>(count)
    };
    let receive = async {
        let mut buffer = vec![0; 2048];
        loop {
            let length = socket.recv(&mut buffer).await?;
            if length >= HEAD {
                let sent = u64::from_le_bytes(buffer[..8].try_into()?);
                let now = start.elapsed().as_nanos() as u64;
                outcome.times.push(now.saturating_sub(sent) as f32 / 1e6);
            }
        }
        #[allow(unreachable_code)]
        Ok::<_, anyhow::Error>(())
    };
    let sent = tokio::select! {
        sent = send => sent?,
        result = receive => return result.map(|()| Outcome::default()),
    };
    outcome.sent = sent;
    Ok(outcome)
}

/// Reads as much as possible over TCP.
pub async fn download(address: SocketAddr, time: Duration) -> Result<(u64, Duration)> {
    let mut stream = TcpStream::connect(address).await?;
    let mut buffer = vec![0; 256 * 1024];
    let (mut total, start) = (0, Instant::now());
    while start.elapsed() < time {
        total += timeout(Duration::from_secs(5), stream.read(&mut buffer)).await?? as u64;
    }
    Ok((total, start.elapsed()))
}
