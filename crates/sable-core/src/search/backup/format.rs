use aes::cipher::consts::U12;
use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hkdf::Hkdf;
use matrix_sdk::ruma::{OwnedDeviceId, UserId};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::protocol::{RpcCode, RpcError};

const FORMAT: &str = "sable-search-backup";
const VERSION: u32 = 1;
const KEY_PREFIX: &str = "SABLE-";
const MAX_HEADER: usize = 4096;
pub(super) const MAX_LINE: usize = 900_000;
const MAX_PAYLOAD: usize = 4 * 1024 * 1024;

pub(super) type DigestBytes = [u8; 32];
pub(super) type RecoveryKey = Zeroizing<[u8; 32]>;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Header {
    format: String,
    version: u32,
    pub(super) backup_id: String,
    pub(super) source_device_id: OwnedDeviceId,
    account: String,
}

impl Header {
    pub(super) fn new(user: &UserId, device: OwnedDeviceId) -> Result<Self, RpcError> {
        let backup_id = random_id()?;
        Ok(Self {
            format: FORMAT.to_owned(),
            version: VERSION,
            account: account_for(user, &backup_id),
            backup_id,
            source_device_id: device,
        })
    }

    pub(super) fn parse(line: &str, user: &UserId) -> Result<Self, RpcError> {
        if line.len() > MAX_HEADER {
            return Err(RpcCode::InvalidBackup.into());
        }
        let header: Self = serde_json::from_str(line).map_err(|_| RpcCode::InvalidBackup)?;
        if header.format != FORMAT
            || header.version != VERSION
            || !valid_id(&header.backup_id)
            || header.source_device_id.as_str().is_empty()
        {
            return Err(RpcCode::InvalidBackup.into());
        }
        if header.account != account_for(user, &header.backup_id) {
            return Err(RpcCode::SearchBackupWrongAccount.into());
        }
        Ok(header)
    }
}

fn account_for(user: &UserId, id: &str) -> String {
    let mut digest = Sha256::new();
    digest.update(b"sable-search-backup account v1\0");
    digest.update(id.as_bytes());
    digest.update(user.as_bytes());
    URL_SAFE_NO_PAD.encode(digest.finalize())
}

pub(super) fn digest(bytes: &[u8]) -> DigestBytes {
    Sha256::digest(bytes).into()
}

pub(super) fn random_id() -> Result<String, RpcError> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(|_| RpcCode::Unavailable)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

pub(super) fn valid_id(string: &str) -> bool {
    string.len() == 22
        && URL_SAFE_NO_PAD
            .decode(string)
            .is_ok_and(|bytes| bytes.len() == 16)
}

pub(super) fn new_key() -> Result<RecoveryKey, RpcError> {
    let mut key = Zeroizing::new([0; 32]);
    getrandom::fill(key.as_mut()).map_err(|_| RpcCode::Unavailable)?;
    Ok(key)
}

pub(super) fn print_key(key: &RecoveryKey) -> String {
    format!("{KEY_PREFIX}{}", URL_SAFE_NO_PAD.encode(key.as_ref()))
}

pub(super) fn parse_key(text: &str) -> Option<RecoveryKey> {
    let encoded = text.trim().strip_prefix(KEY_PREFIX)?;
    if encoded.len() != 43 {
        return None;
    }
    let mut key = Zeroizing::new([0; 32]);
    let bytes = Zeroizing::new(URL_SAFE_NO_PAD.decode(encoded).ok()?);
    if bytes.len() != key.len() {
        return None;
    }
    key.copy_from_slice(&bytes);
    Some(key)
}

pub(super) struct Cipher {
    header_hash: DigestBytes,
    key: RecoveryKey,
}

impl Cipher {
    pub(super) fn new(header_hash: DigestBytes, key: &RecoveryKey) -> Result<Self, RpcError> {
        let mut derived = Zeroizing::new([0; 32]);
        Hkdf::<Sha256>::new(Some(&header_hash), key.as_ref())
            .expand(b"sable-search-backup aes-256-gcm v1", derived.as_mut())
            .map_err(|_| RpcCode::Unavailable)?;
        Ok(Self {
            header_hash,
            key: derived,
        })
    }

    fn params(&self, index: u64) -> (Nonce<U12>, [u8; 40]) {
        let sequence = index.to_be_bytes();
        let mut nonce = Nonce::default();
        nonce.split_at_mut(4).1.copy_from_slice(&sequence);
        let mut aad = [0; 40];
        aad[..32].copy_from_slice(&self.header_hash);
        aad[32..].copy_from_slice(&sequence);
        (nonce, aad)
    }

    pub(super) fn seal(&self, index: u64, value: &impl Serialize) -> Result<String, RpcError> {
        let plain = Zeroizing::new(serde_json::to_vec(value).map_err(|_| RpcCode::Unavailable)?);
        if plain.len() > MAX_PAYLOAD {
            return Err(RpcCode::Unavailable.into());
        }
        let compressed = Zeroizing::new(miniz_oxide::deflate::compress_to_vec_zlib(&plain, 3));
        let (nonce, aad) = self.params(index);
        let cipher = Aes256Gcm::new((&*self.key).into());
        let bytes = cipher
            .encrypt(
                &nonce,
                Payload {
                    msg: &compressed,
                    aad: &aad,
                },
            )
            .map_err(|_| RpcCode::Unavailable)?;
        let line = URL_SAFE_NO_PAD.encode(bytes);
        if line.len() > MAX_LINE {
            return Err(RpcCode::Unavailable.into());
        }
        Ok(line)
    }

    pub(super) fn open<T: serde::de::DeserializeOwned>(
        &self,
        index: u64,
        line: &str,
    ) -> Result<T, RpcError> {
        if line.len() > MAX_LINE {
            return Err(RpcCode::InvalidBackup.into());
        }
        let bytes = URL_SAFE_NO_PAD
            .decode(line)
            .map_err(|_| RpcCode::InvalidBackup)?;
        let (nonce, aad) = self.params(index);
        let cipher = Aes256Gcm::new((&*self.key).into());
        let compressed = Zeroizing::new(
            cipher
                .decrypt(
                    &nonce,
                    Payload {
                        msg: &bytes,
                        aad: &aad,
                    },
                )
                .map_err(|_| RpcCode::InvalidBackup)?,
        );
        let plain = Zeroizing::new(
            miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(&compressed, MAX_PAYLOAD)
                .map_err(|_| RpcCode::InvalidBackup)?,
        );
        serde_json::from_slice(&plain).map_err(|_| RpcCode::InvalidBackup.into())
    }
}
