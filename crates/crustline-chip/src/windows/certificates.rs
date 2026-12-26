//! The certificates that the manufacturer gave the chip, as Windows keeps
//! them.

#![allow(unsafe_code)]

use std::ffi::c_void;

use anyhow::{Result, bail, ensure};
use windows_sys::Win32::Security::Cryptography::{
    CertCloseStore, CertEnumCertificatesInStore, NCRYPT_SILENT_FLAG, NCryptFreeObject,
    NCryptGetProperty, NCryptOpenStorageProvider,
};

use super::wide;

const PROVIDER: &str = "Microsoft Platform Crypto Provider";
/// The certificate of the RSA endorsement key: as Windows has it, or else
/// as the chip itself stores it.
const OF_KEY: [&str; 2] = ["PCP_RSA_EKCERT", "PCP_RSA_EKNVCERT"];
const BETWEEN_KEY_AND_ROOT: &str = "PCP_INTERMEDIATE_CA_EKCERT";
/// A server takes no more.
const MAX_BETWEEN: usize = 8;

/// The certificate of the endorsement key, then those between it and the
/// root of the manufacturer, as far as Windows has them.
pub fn of_endorsement_key() -> Result<Vec<Vec<u8>>> {
    let provider = Provider::open()?;
    let mut certificates = Vec::new();
    for property in OF_KEY {
        certificates = provider.certificates(property).unwrap_or_default();
        if !certificates.is_empty() {
            break;
        }
    }
    ensure!(
        !certificates.is_empty(),
        "the TPM chip of this computer has no certificate of its manufacturer"
    );
    certificates.truncate(1);
    let between = provider.certificates(BETWEEN_KEY_AND_ROOT);
    certificates.extend(between.unwrap_or_default().into_iter().take(MAX_BETWEEN));
    Ok(certificates)
}

struct Provider(usize);

impl Provider {
    fn open() -> Result<Self> {
        let mut provider = 0;
        let name = wide(PROVIDER);
        // SAFETY: the pointers are to a value and to a text with an end
        // that live during the call.
        let status = unsafe { NCryptOpenStorageProvider(&raw mut provider, name.as_ptr(), 0) };
        ensure!(
            status == 0,
            "Windows does not give access to the TPM chip (code {status:#010x})"
        );
        Ok(Self(provider))
    }

    /// `None` if the provider has no such property.
    fn property(&self, name: &str) -> Option<Vec<u8>> {
        let name = wide(name);
        let mut len = 0;
        // SAFETY: the provider is open, the name has an end, and without a
        // buffer the function only writes the length.
        let status = unsafe {
            NCryptGetProperty(
                self.0,
                name.as_ptr(),
                std::ptr::null_mut(),
                0,
                &raw mut len,
                NCRYPT_SILENT_FLAG,
            )
        };
        if status != 0 {
            return None;
        }
        let mut value = vec![0; len as usize];
        // SAFETY: as above, and the buffer is as long as the length says.
        let status = unsafe {
            NCryptGetProperty(
                self.0,
                name.as_ptr(),
                value.as_mut_ptr(),
                len,
                &raw mut len,
                NCRYPT_SILENT_FLAG,
            )
        };
        value.truncate(len as usize);
        (status == 0).then_some(value)
    }

    /// The certificates in a property, in DER form.
    fn certificates(&self, property: &str) -> Result<Vec<Vec<u8>>> {
        let Some(value) = self.property(property) else {
            bail!("Windows has no {property}");
        };
        // The value is either one certificate, or a store of them.
        let Ok(store) = <[u8; size_of::<usize>()]>::try_from(value.as_slice()) else {
            return Ok(vec![value]);
        };
        let store = usize::from_ne_bytes(store) as *mut c_void;
        if store.is_null() {
            return Ok(Vec::new());
        }
        let mut certificates = Vec::new();
        let mut certificate = std::ptr::null();
        loop {
            // SAFETY: the store is open, since Windows has just returned it
            // to this call alone. The function frees the certificate before.
            certificate = unsafe { CertEnumCertificatesInStore(store, certificate) };
            // SAFETY: Windows returns null or a certificate that stays until
            // the next call.
            let Some(context) = (unsafe { certificate.as_ref() }) else {
                break;
            };
            // SAFETY: the certificate says where its bytes are and how many.
            let der = unsafe {
                std::slice::from_raw_parts(context.pbCertEncoded, context.cbCertEncoded as usize)
            };
            certificates.push(der.to_vec());
        }
        // SAFETY: the store is open and not used after this.
        unsafe { CertCloseStore(store, 0) };
        Ok(certificates)
    }
}

impl Drop for Provider {
    fn drop(&mut self) {
        // SAFETY: the provider is open and not used after this.
        unsafe { NCryptFreeObject(self.0) };
    }
}
