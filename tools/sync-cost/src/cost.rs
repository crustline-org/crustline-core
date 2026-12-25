//! What single events cost between two Hubs.

use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{Result, ensure};
use crustline_hub::client::HttpPeer;

use crate::NETWORK;
use crate::hub::{RunningHub, list};
use crate::proxy::{Link, bytes};
use crate::server::Server;

const SERVERS: usize = 10_000;
/// Servers announce themselves every 5 minutes and Hubs read every minute, so
/// a fifth of the announcements is new each time.
const RENEWED: usize = SERVERS / 5;
const INTERVAL: Duration = Duration::from_secs(1);

pub async fn run(program: &Path) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut servers = (0..SERVERS).map(Server::new).collect::<Vec<_>>();

    let a = RunningHub::start(program, &dir.path().join("a.db"), &[], INTERVAL).await?;
    let start = Instant::now();
    let mut records = Vec::new();
    for server in &mut servers {
        records.extend([server.inception(), server.delegation(), server.announce()?]);
    }
    println!(
        "signed {} records in {:.1?}",
        records.len(),
        start.elapsed()
    );
    let size = records.iter().map(|record| record.wire().len());
    println!("all records: {}", bytes(size.sum::<usize>() as u64));
    let start = Instant::now();
    a.publish(&records).await?;
    println!(
        "published them to the first Hub in {:.1?}\n",
        start.elapsed()
    );

    let link = Link::start(Duration::ZERO).await?;
    link.lead_to(&a.address);
    let neighbours = [link.address.clone()];
    println!("| Event | Time | Received | Sent |\n|---|---|---|---|");

    let b_path = dir.path().join("b.db");
    let start = Instant::now();
    let b = RunningHub::start(program, &b_path, &neighbours, INTERVAL).await?;
    let mut expected = 2 * SERVERS as u64;
    b.wait_for(expected).await?;
    report(&link, "First comparison, everything is missing", start);

    settle(&link).await;
    let start = Instant::now();
    tokio::time::sleep(Duration::from_secs(10)).await;
    report(&link, "Ten readings without changes", start);

    let mut renewed = Vec::new();
    for server in &mut servers[..RENEWED] {
        renewed.push(server.announce()?);
    }
    let start = Instant::now();
    a.publish(&renewed).await?;
    expected += RENEWED as u64;
    b.wait_for(expected).await?;
    report(
        &link,
        "One minute of new announcements, with publishing",
        start,
    );

    settle(&link).await;
    let start = Instant::now();
    let through_proxy = HttpPeer::new(link.address.parse()?, NETWORK);
    let in_a = list(&through_proxy).await?;
    report(&link, "List of all headers, nothing is missing", start);
    ensure!(in_a.len() == 2 * SERVERS, "a header is missing");
    ensure!(in_a == list(&b.peer).await?, "the Hubs differ");

    // The process was killed, so the second Hub does not trust its cursors.
    drop(b);
    tokio::time::sleep(Duration::from_millis(200)).await;
    settle(&link).await;
    let mut renewed = Vec::new();
    for server in &mut servers[RENEWED..2 * RENEWED] {
        renewed.push(server.announce()?);
    }
    a.publish(&renewed).await?;
    let start = Instant::now();
    let b = RunningHub::start(program, &b_path, &neighbours, INTERVAL).await?;
    expected += RENEWED as u64;
    b.wait_for(expected).await?;
    report(&link, "Return after a crash, a minute missed", start);
    ensure!(
        list(&a.peer).await? == list(&b.peer).await?,
        "the Hubs differ after the return"
    );
    println!("\nBoth Hubs hold the same {} records.", in_a.len());
    Ok(())
}

/// Prints a row and starts again from zero.
fn report(link: &Link, event: &str, start: Instant) {
    let traffic = link.take_traffic();
    println!(
        "| {event} | {:.1} s | {} | {} |",
        start.elapsed().as_secs_f64(),
        bytes(traffic.received),
        bytes(traffic.sent),
    );
}

/// Lets a reading that is under way come to its end and forgets it.
async fn settle(link: &Link) {
    tokio::time::sleep(Duration::from_millis(500)).await;
    link.take_traffic();
}
