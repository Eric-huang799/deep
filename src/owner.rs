//! Verify a detached Owner signature over the controller's exact proposal bytes.
//! Private material stays outside the Deep process. Windows CNG handles key
//! validation, SHA-256 and P-256 ECDSA verification.

use crate::{fault, Res};
use std::{
    ffi::c_void,
    ptr::{null, null_mut},
};

type Handle = *mut c_void;

#[link(name = "bcrypt")]
extern "system" {
    fn BCryptOpenAlgorithmProvider(
        alg: *mut Handle,
        name: *const u16,
        provider: *const u16,
        flags: u32,
    ) -> i32;
    fn BCryptCloseAlgorithmProvider(alg: Handle, flags: u32) -> i32;
    fn BCryptImportKeyPair(
        alg: Handle,
        wrapping_key: Handle,
        kind: *const u16,
        key: *mut Handle,
        blob: *const u8,
        len: u32,
        flags: u32,
    ) -> i32;
    fn BCryptDestroyKey(key: Handle) -> i32;
    fn BCryptHash(
        alg: Handle,
        secret: *const u8,
        secret_len: u32,
        input: *const u8,
        input_len: u32,
        digest: *mut u8,
        digest_len: u32,
    ) -> i32;
    fn BCryptVerifySignature(
        key: Handle,
        padding: *const c_void,
        digest: *const u8,
        digest_len: u32,
        signature: *const u8,
        signature_len: u32,
        flags: u32,
    ) -> i32;
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

struct Provider(Handle);

impl Provider {
    fn open(name: &str) -> Res<Self> {
        let mut handle = null_mut();
        // SAFETY: both the writable handle slot and the terminated name live
        // through this synchronous call. No raw handle leaves the module.
        let status =
            unsafe { BCryptOpenAlgorithmProvider(&mut handle, wide(name).as_ptr(), null(), 0) };
        if status != 0 || handle.is_null() {
            return Err(fault("E_OWNER", "cannot open the Windows CNG provider"));
        }
        Ok(Self(handle))
    }
}

impl Drop for Provider {
    fn drop(&mut self) {
        // SAFETY: this is the unique owner of a successfully opened provider.
        unsafe { BCryptCloseAlgorithmProvider(self.0, 0) };
    }
}

struct PublicKey {
    key: Handle,
    // Drop closes the key before this provider is released.
    _provider: Provider,
}

impl Drop for PublicKey {
    fn drop(&mut self) {
        // SAFETY: a successful import gives us one live key handle.
        unsafe { BCryptDestroyKey(self.key) };
    }
}

fn import(public: &[u8]) -> Res<PublicKey> {
    // ECS1 and cbKey = 32, followed by the two 32-byte coordinates.
    // Never allow a private key, a generic curve blob, or extra trailing data.
    if public.len() != 72 || !public.starts_with(b"ECS1\x20\x00\x00\x00") {
        return Err(fault("E_OWNER", "expected an ECDSA P-256 public key blob"));
    }
    let provider = Provider::open("ECDSA_P256")?;
    let mut key = null_mut();
    // SAFETY: the input and output slot stay alive through import. Passing
    // flags = 0 leaves CNG's key validation enabled.
    let status = unsafe {
        BCryptImportKeyPair(
            provider.0,
            null_mut(),
            wide("ECCPUBLICBLOB").as_ptr(),
            &mut key,
            public.as_ptr(),
            public.len() as u32,
            0,
        )
    };
    if status != 0 || key.is_null() {
        return Err(fault("E_OWNER", "invalid ECDSA P-256 public key"));
    }
    Ok(PublicKey {
        key,
        _provider: provider,
    })
}

pub(crate) fn validate_public(public: &[u8]) -> Res<()> {
    import(public).map(drop)
}

pub(crate) fn verify(public: &[u8], message: &[u8], signature: &[u8]) -> Res<()> {
    let public = import(public)?;
    if signature.len() != 64 {
        return Err(fault("E_SIGNATURE", "expected a 64-byte P1363 signature"));
    }
    let size = u32::try_from(message.len())
        .map_err(|_| fault("E_SIGNATURE", "proposal exceeds the CNG input limit"))?;
    let hash = Provider::open("SHA256")?;
    let mut digest = [0u8; 32];
    // SAFETY: the checked message length fits ULONG, the digest is writable,
    // and the CNG function returns before any backing slice can be dropped.
    let status = unsafe {
        BCryptHash(
            hash.0,
            null(),
            0,
            message.as_ptr(),
            size,
            digest.as_mut_ptr(),
            32,
        )
    };
    if status != 0 {
        return Err(fault("E_SIGNATURE", "failed to hash the proposal"));
    }
    // SAFETY: both buffers have exactly the indicated lengths. ECDSA requires
    // null padding info, no flags, and a precomputed message digest.
    let status = unsafe {
        BCryptVerifySignature(
            public.key,
            null(),
            digest.as_ptr(),
            32,
            signature.as_ptr(),
            64,
            0,
        )
    };
    if status != 0 {
        return Err(fault("E_SIGNATURE", "owner signature does not verify"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // Created with the shipped PowerShell 5.1 scripts. Only the public key
    // and the detached signature of this UTF-8 text are needed to replay it.
    const KEY: [u8; 72] = [
        0x45, 0x43, 0x53, 0x31, 0x20, 0x00, 0x00, 0x00, 0x57, 0x33, 0xf9, 0x38, 0x97, 0x87, 0x83,
        0x2d, 0x5d, 0x6a, 0xc4, 0xdb, 0xc9, 0xdb, 0xd9, 0xe7, 0xc1, 0xff, 0x45, 0x9f, 0x64, 0x59,
        0xe3, 0x51, 0x0b, 0x6e, 0x0b, 0x50, 0x8c, 0x57, 0x04, 0x3e, 0x13, 0x39, 0x25, 0x7f, 0x9f,
        0x0f, 0x94, 0xee, 0xda, 0x2d, 0x60, 0x94, 0xac, 0x12, 0x78, 0x59, 0x38, 0x78, 0x08, 0x8f,
        0xb9, 0xbf, 0x10, 0xcd, 0xfd, 0x9b, 0x48, 0xe2, 0x91, 0xd8, 0xe9, 0xc5,
    ];
    const SIGNATURE: [u8; 64] = [
        0x2a, 0xcb, 0x7d, 0x03, 0xe8, 0xe9, 0x14, 0xee, 0x42, 0xaf, 0xa5, 0xee, 0x1e, 0x31, 0x8a,
        0xe3, 0xfe, 0x54, 0x8f, 0xb0, 0x4b, 0xe0, 0xa4, 0x53, 0x01, 0xe2, 0x33, 0x24, 0xdc, 0xb5,
        0xe0, 0xb7, 0xbc, 0x69, 0x3e, 0x90, 0x59, 0x53, 0xf0, 0xb5, 0x77, 0x66, 0x6d, 0xad, 0x15,
        0x6d, 0x5a, 0xdd, 0xbf, 0x82, 0x50, 0x5d, 0x6c, 0xd0, 0x97, 0xfb, 0xfd, 0xf1, 0x18, 0x1d,
        0x3d, 0xde, 0x40, 0xe5,
    ];

    #[test]
    fn owner_signatures_bind_exact_bytes() {
        let message = "Deep demo 提案\r\n".as_bytes();
        validate_public(&KEY).unwrap();
        verify(&KEY, message, &SIGNATURE).unwrap();
        let changed = "Deep demo 提案\n".as_bytes();
        assert!(verify(&KEY, changed, &SIGNATURE)
            .unwrap_err()
            .contains("E_SIGNATURE"));
        let mut damaged = SIGNATURE;
        damaged[32] ^= 1;
        for signature in [&damaged[..], &SIGNATURE[..63], &[]] {
            assert!(verify(&KEY, message, signature)
                .unwrap_err()
                .contains("E_SIGNATURE"));
        }
    }

    #[test]
    fn invalid_owner_key_denied_at_enrollment() {
        let mut invalid = KEY;
        invalid[8..].fill(0);
        let mut wrong_format = KEY;
        wrong_format[3] = b'2';
        let mut trailing = KEY.to_vec();
        trailing.push(0);
        for key in [&invalid[..], &wrong_format[..], &KEY[..71], &trailing, &[]] {
            assert!(validate_public(key).unwrap_err().contains("E_OWNER"));
        }
    }
}
