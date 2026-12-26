//! A game that answers every packet with one of the size that it asks for.

use std::net::Ipv4Addr;

use anyhow::Result;
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, UdpSocket};

/// The number of the packet and the size of the answer.
pub const HEAD: usize = 12;

pub async fn run() -> Result<()> {
    let tcp = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
    let address = tcp.local_addr()?;
    let udp = crustline_relay::udp_socket(address)?;
    let udp = UdpSocket::from_std(udp)?;
    println!("{address}");
    tokio::spawn(async move {
        loop {
            if let Ok((mut stream, _)) = tcp.accept().await {
                tokio::spawn(async move {
                    let data = vec![7; 64 * 1024];
                    while stream.write_all(&data).await.is_ok() {}
                });
            }
        }
    });
    let mut buffer = vec![0; 65_535];
    loop {
        let (length, player) = udp.recv_from(&mut buffer).await?;
        if length >= HEAD {
            let size = u32::from_le_bytes(buffer[8..HEAD].try_into()?) as usize;
            udp.send_to(&buffer[..size.clamp(HEAD, 65_000)], player)
                .await?;
        }
    }
}
