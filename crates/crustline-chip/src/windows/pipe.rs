//! The pipe between the programs of this computer and the service.

use std::fs::OpenOptions;
use std::future::Future;
use std::io::{Read, Write};
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::windows::named_pipe::NamedPipeServer;
use tokio::time::timeout;

use super::access::Access;
use super::tbs;
use crate::activation::{self, Activator, MAX_BYTES};
use crate::tpm::{Key, Tpm};

const NAME: &str = r"\\.\pipe\crustline-chip";
/// The system and administrators may do everything with the pipe. People who
/// have signed in at this computer may read and write.
const ACCESS: &str = "D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;IU)";
/// For a program to send its request, and to take the answer.
const PATIENCE: Duration = Duration::from_secs(5);
/// `ERROR_FILE_NOT_FOUND`
const NOT_FOUND: i32 = 2;
/// `ERROR_PIPE_BUSY`
const BUSY: i32 = 231;

/// The service, as a program of this computer reaches it.
pub struct Service;

impl Activator for Service {
    fn activate(&self, key: &Key, id_object: &[u8], encrypted_secret: &[u8]) -> Result<Vec<u8>> {
        let request = activation::request(key, id_object, encrypted_secret)?;
        let mut pipe = open()?;
        pipe.write_all(&request)
            .context("the service for the device check does not listen")?;
        let mut answer = Vec::new();
        let mut buffer = [0; 1024];
        while activation::len(&answer, 1).is_none_or(|len| answer.len() < len) {
            let len = pipe
                .read(&mut buffer)
                .context("the service for the device check does not answer")?;
            ensure!(
                len > 0 && answer.len() + len <= MAX_BYTES,
                "the service for the device check gave a broken answer"
            );
            answer.extend(&buffer[..len]);
        }
        activation::secret(&answer)
    }
}

fn open() -> Result<std::fs::File> {
    // The service takes one program at a time.
    for _ in 0..100 {
        match OpenOptions::new().read(true).write(true).open(NAME) {
            Ok(pipe) => return Ok(pipe),
            Err(error) if error.raw_os_error() == Some(BUSY) => {
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(error) if error.raw_os_error() == Some(NOT_FOUND) => bail!(
                "the Crustline service for the device check is not installed, or does not run"
            ),
            Err(error) => {
                return Err(error).context("cannot reach the service for the device check");
            }
        }
    }
    bail!("the service for the device check is busy")
}

/// Answers the programs of this computer until `stop` ends.
pub async fn serve(stop: impl Future<Output = ()>) -> Result<()> {
    let access = Access::new(ACCESS)?;
    let mut pipe = access.pipe(NAME, true)?;
    tokio::pin!(stop);
    loop {
        tokio::select! {
            () = &mut stop => return Ok(()),
            connected = pipe.connect() => connected.context("cannot wait at the pipe")?,
        }
        // The next program finds a pipe while this one is answered.
        let connected = std::mem::replace(&mut pipe, access.pipe(NAME, false)?);
        // A program that fails is no reason to stop.
        let _ = timeout(PATIENCE, answer(connected)).await;
    }
}

async fn answer(mut pipe: NamedPipeServer) -> Result<()> {
    let mut request = Vec::new();
    let mut buffer = [0; 1024];
    while activation::len(&request, 4).is_none_or(|len| request.len() < len) {
        let len = pipe.read(&mut buffer).await?;
        ensure!(len > 0 && request.len() + len <= MAX_BYTES);
        request.extend(&buffer[..len]);
    }
    // A connection for each request: the chip is then as it was before.
    let answer = match tbs::Connection::open() {
        Ok(connection) => activation::answer(&mut Tpm::new(connection), &request),
        Err(error) => activation::refusal(&error),
    };
    pipe.write_all(&answer).await?;
    // The answer is lost if the pipe closes before the program has read it.
    // The program closes its end after that.
    while pipe.read(&mut buffer).await? > 0 {}
    Ok(())
}
