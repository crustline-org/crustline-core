//! The way to the chip: the TPM Base Services of Windows.

#![allow(unsafe_code)]

use std::ffi::c_void;

use anyhow::{Result, bail};
use windows_sys::Win32::System::TpmBaseServices::{
    TBS_COMMAND_LOCALITY_ZERO, TBS_COMMAND_PRIORITY_NORMAL, TBS_CONTEXT_PARAMS,
    TBS_CONTEXT_PARAMS2, TBS_CONTEXT_PARAMS2_0, TBS_CONTEXT_VERSION_TWO, Tbsi_Context_Create,
    Tbsip_Context_Close, Tbsip_Submit_Command,
};

use crate::tpm::{Error, Transport};

/// `TBS_E_TPM_NOT_FOUND`
const NO_CHIP: u32 = 0x8028_400F;
/// Asks for a TPM 2.0 chip only.
const VERSION_2_ONLY: u32 = 0b100;
/// No response of the device check is nearly as long.
const MAX_RESPONSE: usize = 4096;

/// A connection to the chip. What it loads into the chip is taken out when
/// it ends.
pub struct Connection(*mut c_void);

// SAFETY: Windows allows the use of a context from any thread, and
// `Transport` takes `&mut self`, so there is one use at a time.
unsafe impl Send for Connection {}

impl Connection {
    pub fn open() -> Result<Self> {
        let parameters = TBS_CONTEXT_PARAMS2 {
            version: TBS_CONTEXT_VERSION_TWO,
            Anonymous: TBS_CONTEXT_PARAMS2_0 {
                asUINT32: VERSION_2_ONLY,
            },
        };
        let mut context = std::ptr::null_mut();
        // SAFETY: both pointers are to values that live during the call. The
        // function takes the second version of the parameters, as its
        // version field says, through a pointer to the first.
        let status = unsafe {
            Tbsi_Context_Create(
                (&raw const parameters).cast::<TBS_CONTEXT_PARAMS>(),
                &raw mut context,
            )
        };
        match status {
            0 => Ok(Self(context)),
            NO_CHIP => bail!("this computer has no TPM 2.0 chip, or it is turned off"),
            code => bail!("Windows does not give access to the TPM chip (code {code:#010x})"),
        }
    }
}

impl Transport for Connection {
    fn submit(&mut self, command: &[u8]) -> Result<Vec<u8>, Error> {
        let mut response = vec![0; MAX_RESPONSE];
        let mut len = MAX_RESPONSE as u32;
        let command_len = u32::try_from(command.len())
            .map_err(|_| Error::Transport("the command is too long".into()))?;
        // SAFETY: the context is open, the buffers are as long as the
        // lengths say, and they live during the call.
        let status = unsafe {
            Tbsip_Submit_Command(
                self.0,
                TBS_COMMAND_LOCALITY_ZERO,
                TBS_COMMAND_PRIORITY_NORMAL,
                command.as_ptr(),
                command_len,
                response.as_mut_ptr(),
                &raw mut len,
            )
        };
        if status != 0 {
            return Err(Error::Transport(format!("code {status:#010x}")));
        }
        response.truncate(len as usize);
        Ok(response)
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        // SAFETY: the context is open, and nothing uses it after this.
        unsafe { Tbsip_Context_Close(self.0) };
    }
}
