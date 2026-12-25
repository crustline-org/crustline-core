//! A long line: delays packets, and loses some of them.

use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use clap::Args;
use crustline_net::random;
use tokio::net::UdpSocket;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::time::{Instant, sleep_until};

#[derive(Args, Clone, Copy, Debug)]
pub struct Quality {
    /// Milliseconds in each direction.
    pub delay: u64,
    /// Percent of the packets in each direction.
    pub loss: f64,
}

impl Quality {
    pub const fn new(delay: u64, loss: f64) -> Self {
        Self { delay, loss }
    }
}

type Packet = (Instant, Vec<u8>);

pub async fn run(target: SocketAddr, quality: Quality) -> Result<()> {
    let near = crustline_relay::udp_socket((Ipv4Addr::LOCALHOST, 0).into())?;
    let near = Arc::new(UdpSocket::from_std(near)?);
    println!("{}", near.local_addr()?);
    let mut lines: HashMap<SocketAddr, UnboundedSender<Packet>> = HashMap::new();
    let mut buffer = vec![0; 65_535];
    let mut dice = Dice::new(quality.loss)?;
    let delay = Duration::from_millis(quality.delay);
    loop {
        let (length, from) = near.recv_from(&mut buffer).await?;
        if dice.is_lost() {
            continue;
        }
        let packet = (Instant::now() + delay, buffer[..length].to_vec());
        if let Some(line) = lines.get(&from) {
            let _ = line.send(packet);
        } else {
            let far = crustline_relay::udp_socket((Ipv4Addr::LOCALHOST, 0).into())?;
            let far = Arc::new(UdpSocket::from_std(far)?);
            far.connect(target).await?;
            let (sender, packets) = unbounded_channel();
            tokio::spawn(deliver(packets, far.clone(), None));
            let _ = sender.send(packet);
            lines.insert(from, sender);
            let (sender, packets) = unbounded_channel();
            tokio::spawn(deliver(packets, near.clone(), Some(from)));
            let dice = Dice::new(quality.loss)?;
            tokio::spawn(collect(far, sender, dice, delay));
        }
    }
}

async fn collect(
    socket: Arc<UdpSocket>,
    sender: UnboundedSender<Packet>,
    mut dice: Dice,
    delay: Duration,
) {
    let mut buffer = vec![0; 65_535];
    loop {
        if let Ok(length) = socket.recv(&mut buffer).await
            && !dice.is_lost()
        {
            let _ = sender.send((Instant::now() + delay, buffer[..length].to_vec()));
        }
    }
}

async fn deliver(
    mut packets: UnboundedReceiver<Packet>,
    socket: Arc<UdpSocket>,
    to: Option<SocketAddr>,
) {
    while let Some((due, packet)) = packets.recv().await {
        if due > Instant::now() {
            sleep_until(due).await;
        }
        let _ = match to {
            Some(to) => socket.send_to(&packet, to).await,
            None => socket.send(&packet).await,
        };
    }
}

/// Random numbers that are good enough to lose packets (xorshift).
struct Dice {
    state: u64,
    loss: f64,
}

impl Dice {
    fn new(percent: f64) -> Result<Self> {
        Ok(Self {
            state: u64::from_le_bytes(random()?) | 1,
            loss: percent / 100.0,
        })
    }

    fn is_lost(&mut self) -> bool {
        self.state ^= self.state << 13;
        self.state ^= self.state >> 7;
        self.state ^= self.state << 17;
        (self.state as f64 / u64::MAX as f64) < self.loss
    }
}
