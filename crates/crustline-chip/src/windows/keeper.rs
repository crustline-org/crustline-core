//! The pipe between the programs of a player and the keeper.

use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail, ensure};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::windows::named_pipe::NamedPipeServer;
use tokio::time::timeout;
use zeroize::Zeroizing;

use super::access::Access;
use super::person;
use crate::keeper::{MAX_BYTES, Vault, refusal};

const NAME: &str = r"\\.\pipe\crustline-player";
/// What a program needs to read and write, and no more. The usual right to
/// write would let it make another pipe of this name, and take the requests
/// of others there.
const READ_AND_WRITE: u32 = 0x0012_019B;
/// The pipe belongs to administrators. They and the system may do everything
/// with it. People who have signed in at this computer may read and write.
const PIPE: &str = "O:BAD:(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x12019B;;;IU)";
/// Only the system and administrators get in, and nothing is taken over from
/// the directory above.
const DIRECTORY: &str = "O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)";
/// For a program to send its request, and to take the answer.
const PATIENCE: Duration = Duration::from_secs(5);
/// `ERROR_FILE_NOT_FOUND`
const NOT_FOUND: i32 = 2;
/// `ERROR_PIPE_BUSY`
const BUSY: i32 = 231;

/// Where the service keeps the secrets. In the directory for programs, only
/// administrators can make directories, so nobody can have prepared this one.
pub fn directory() -> Result<PathBuf> {
    let programs = std::env::var_os("ProgramFiles")
        .context("Windows does not say where programs are installed")?;
    Ok(Path::new(&programs).join("Crustline players"))
}

/// Brings a request to the service of this computer.
pub fn ask(request: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    let mut pipe = open()?;
    person::check_service(&pipe)?;
    pipe.write_all(&frame(request)?)
        .context("the keeper does not listen")?;
    let mut len = [0; 4];
    let silent = "the keeper does not answer";
    pipe.read_exact(&mut len).context(silent)?;
    let mut answer = Zeroizing::new(vec![0; checked(len)?]);
    pipe.read_exact(&mut answer).context(silent)?;
    Ok(answer)
}

fn open() -> Result<File> {
    // The service takes one program at a time.
    for _ in 0..100 {
        match OpenOptions::new().access_mode(READ_AND_WRITE).open(NAME) {
            Ok(pipe) => return Ok(pipe),
            Err(error) if error.raw_os_error() == Some(BUSY) => {
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(error) if error.raw_os_error() == Some(NOT_FOUND) => {
                bail!("the Crustline service is not installed, or does not run")
            }
            Err(error) => return Err(error).context("cannot reach the keeper"),
        }
    }
    bail!("the keeper is busy")
}

/// Answers the programs of this computer for ever, with the secrets in
/// `directory`. Needs the rights of an administrator.
pub async fn serve(directory: &Path) -> Result<()> {
    Access::new(DIRECTORY)?.directory(directory)?;
    let vault = Vault::new(directory.into());
    let access = Access::new(PIPE)?;
    let mut pipe = access.pipe(NAME, true)?;
    loop {
        pipe.connect().await.context("cannot wait at the pipe")?;
        // The next program finds a pipe while this one is answered.
        let connected = std::mem::replace(&mut pipe, access.pipe(NAME, false)?);
        // A program that fails is no reason to stop.
        let _ = timeout(PATIENCE, answer(&vault, connected)).await;
    }
}

async fn answer(vault: &Vault, mut pipe: NamedPipeServer) -> Result<()> {
    let mut len = [0; 4];
    pipe.read_exact(&mut len).await?;
    let mut request = Zeroizing::new(vec![0; checked(len)?]);
    pipe.read_exact(&mut request).await?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis();
    let answer = match person::caller(&pipe) {
        Ok(caller) => vault.answer(&caller, &request, u64::try_from(now)?),
        Err(error) => refusal(&error),
    };
    pipe.write_all(&frame(&answer)?).await?;
    // The answer is lost if the pipe closes before the program has read it.
    // The program closes its end after that.
    while pipe.read(&mut [0; 64]).await? > 0 {}
    Ok(())
}

/// The message with its length before it.
fn frame(message: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    ensure!(message.len() <= MAX_BYTES, "the message is too long");
    let len = u32::try_from(message.len())?.to_be_bytes();
    Ok(Zeroizing::new([&len, message].concat()))
}

fn checked(len: [u8; 4]) -> Result<usize> {
    let len = usize::try_from(u32::from_be_bytes(len))?;
    ensure!(len <= MAX_BYTES, "the message is too long");
    Ok(len)
}
