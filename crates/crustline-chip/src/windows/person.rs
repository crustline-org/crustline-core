//! Who is at the other end of a pipe.

#![allow(unsafe_code)]

use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};

use anyhow::{Context, Result, ensure};
use tokio::net::windows::named_pipe::NamedPipeServer;
use windows_sys::Win32::Foundation::{ERROR_SUCCESS, LocalFree};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, GetSecurityInfo, SE_KERNEL_OBJECT,
};
use windows_sys::Win32::Security::{
    CheckTokenMembership, CreateWellKnownSid, GetTokenInformation, IsWellKnownSid,
    OWNER_SECURITY_INFORMATION, PSID, RevertToSelf, SECURITY_MAX_SID_SIZE, TOKEN_QUERY, TOKEN_USER,
    TokenUser, WinBuiltinAdministratorsSid, WinLocalSystemSid,
};
use windows_sys::Win32::System::Pipes::ImpersonateNamedPipeClient;
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentThread, OpenProcessToken, OpenThreadToken,
};

use crate::keeper::Caller;

/// The person who runs the program at the other end. Something has to have
/// been read from the pipe before.
pub fn caller(pipe: &NamedPipeServer) -> Result<Caller> {
    let token = token(pipe.as_raw_handle()).context("Windows does not say who asks")?;
    Ok(Caller {
        person: person(&token)?,
        is_administrator: is_administrator(&token)?,
    })
}

/// The person who runs this program, as [`caller`] names them.
pub fn this() -> Result<String> {
    let mut token = std::ptr::null_mut();
    // SAFETY: the handle of this process is always valid, and the token is
    // written to a value that lives during the call.
    check(unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &raw mut token) })
        .context("Windows does not say who runs this program")?;
    // SAFETY: the token was just opened, and nobody else closes it.
    person(&unsafe { OwnedHandle::from_raw_handle(token) })
}

fn token(pipe: RawHandle) -> io::Result<OwnedHandle> {
    let mut token = std::ptr::null_mut();
    // SAFETY: the pipe is open. Nothing between the first and the last call
    // can panic or give this thread to other work, so only the opening of the
    // token is done in the name of the other program.
    let opened = unsafe {
        check(ImpersonateNamedPipeClient(pipe))?;
        let opened = check(OpenThreadToken(
            GetCurrentThread(),
            TOKEN_QUERY,
            1,
            &raw mut token,
        ));
        if RevertToSelf() == 0 {
            // The service must not go on in the name of somebody else.
            std::process::abort();
        }
        opened
    };
    opened?;
    // SAFETY: the token was just opened, and nobody else closes it.
    Ok(unsafe { OwnedHandle::from_raw_handle(token) })
}

fn person(token: &OwnedHandle) -> Result<String> {
    // Of the numbers the structure is made of, so that it is aligned.
    let mut user = [0_u64; 32];
    let mut len = 0;
    // SAFETY: the length is that of the buffer, which holds a `TOKEN_USER`
    // after a success. The identifier it points to is in the same buffer.
    // The text ends with a zero and is freed once.
    unsafe {
        check(GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            user.as_mut_ptr().cast(),
            size_of_val(&user) as u32,
            &raw mut len,
        ))?;
        let sid = (*user.as_ptr().cast::<TOKEN_USER>()).User.Sid;
        let mut text = std::ptr::null_mut();
        check(ConvertSidToStringSidW(sid, &raw mut text))?;
        let len = (0..).take_while(|&index| *text.add(index) != 0).count();
        let person = String::from_utf16(std::slice::from_raw_parts(text, len));
        LocalFree(text.cast());
        Ok(person?)
    }
}

/// Whether the program has the rights of an administrator now. Without "Run
/// as administrator" this is false for administrators as well.
fn is_administrator(token: &OwnedHandle) -> Result<bool> {
    let mut administrators = [0_u32; SECURITY_MAX_SID_SIZE as usize / 4];
    let mut len = size_of_val(&administrators) as u32;
    let sid: PSID = administrators.as_mut_ptr().cast();
    let mut is_member = 0;
    // SAFETY: the buffer has the length that an identifier can have at most,
    // and all pointers are to values that live during the calls.
    unsafe {
        check(CreateWellKnownSid(
            WinBuiltinAdministratorsSid,
            std::ptr::null_mut(),
            sid,
            &raw mut len,
        ))?;
        check(CheckTokenMembership(
            token.as_raw_handle(),
            sid,
            &raw mut is_member,
        ))?;
    }
    Ok(is_member != 0)
}

/// Checks that the pipe was made by the system or an administrator, and not
/// by a program that pretends to be the service.
pub fn check_service(pipe: &std::fs::File) -> Result<()> {
    let mut owner: PSID = std::ptr::null_mut();
    let mut descriptor = std::ptr::null_mut();
    // SAFETY: the pipe is open. The owner points into the descriptor, which is
    // freed once, after the last use of the owner.
    let is_service = unsafe {
        let result = GetSecurityInfo(
            pipe.as_raw_handle(),
            SE_KERNEL_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &raw mut owner,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &raw mut descriptor,
        );
        ensure!(
            result == ERROR_SUCCESS,
            "Windows does not say whose the pipe of the keeper is"
        );
        let kinds = [WinLocalSystemSid, WinBuiltinAdministratorsSid];
        let is_service = kinds.iter().any(|kind| IsWellKnownSid(owner, *kind) != 0);
        LocalFree(descriptor);
        is_service
    };
    ensure!(is_service, "another program pretends to be the keeper");
    Ok(())
}

fn check(result: i32) -> io::Result<()> {
    if result == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}
