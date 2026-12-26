//! Moves the bytes of a TCP connection through the tunnel.

use std::time::Duration;

use anyhow::Result;
use quinn::{RecvStream, SendStream, VarInt};
use socket2::{SockRef, TcpKeepalive};
use tokio::io::{copy_bidirectional_with_sizes, join};
use tokio::net::TcpStream;

const BUFFER: usize = 64 * 1024;
/// When to ask whether the other side of a silent connection is still there.
const SILENCE: Duration = Duration::from_secs(60);

/// Ends when both sides have finished, or one of them has failed.
pub async fn carry(mut tcp: TcpStream, send: SendStream, receive: RecvStream) -> Result<()> {
    tcp.set_nodelay(true)?;
    let keep_alive = TcpKeepalive::new().with_time(SILENCE);
    SockRef::from(&tcp).set_tcp_keepalive(&keep_alive)?;
    let mut stream = join(receive, send);
    let result = copy_bidirectional_with_sizes(&mut tcp, &mut stream, BUFFER, BUFFER).await;
    if result.is_err() {
        // Otherwise it would look like a proper end.
        let _ = stream.writer_mut().reset(VarInt::from_u32(1));
    }
    result?;
    Ok(())
}
