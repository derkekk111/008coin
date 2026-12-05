//! SHA-256 and Ed25519 keys. The public key hex is the account.

use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use rand::rngs::OsRng;
use rand::RngCore;
use sha2::{Digest, Sha256};

use crate::Result;

/// Hex-encoded SHA-256 of `bytes`.
///
/// ```
/// assert_eq!(
///     coin::crypto::sha256_hex(b""),
///     "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
/// );
/// ```
pub fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// 32 random bytes from the OS, as hex. Good for salts and session tokens.
pub fn random_hex() -> String {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    hex::encode(bytes)
}

/// Make a fresh Ed25519 key pair. Returns `(private_hex, public_hex)`.
pub fn generate_keypair() -> (String, String) {
    let signing = SigningKey::generate(&mut OsRng);
    let private = hex::encode(signing.to_bytes());
    let public = hex::encode(signing.verifying_key().to_bytes());
    (private, public)
}

/// Derive the public key hex from a private key hex.
pub fn public_from_private(private_hex: &str) -> Result<String> {
    let bytes = decode_32(private_hex, "private key")?;
    let signing = SigningKey::from_bytes(&bytes);
    Ok(hex::encode(signing.verifying_key().to_bytes()))
}

/// True when `value` is a valid 32-byte Ed25519 public key in lowercase hex.
pub fn is_pubkey(value: &str) -> bool {
    decode_32(value, "public key")
        .ok()
        .and_then(|bytes| VerifyingKey::from_bytes(&bytes).ok())
        .is_some()
}

/// Sign `message` with the private key and return the signature as hex.
pub fn sign(private_hex: &str, message: &[u8]) -> Result<String> {
    let bytes = decode_32(private_hex, "private key")?;
    let signing = SigningKey::from_bytes(&bytes);
    Ok(hex::encode(signing.sign(message).to_bytes()))
}

/// True when `signature_hex` is a valid Ed25519 signature of `message` by `public_hex`.
pub fn verify(public_hex: &str, message: &[u8], signature_hex: &str) -> bool {
    let Ok(public_bytes) = decode_32(public_hex, "public key") else {
        return false;
    };
    let Ok(signature_bytes) = decode_len(signature_hex, 64) else {
        return false;
    };
    let Ok(public) = VerifyingKey::from_bytes(&public_bytes) else {
        return false;
    };
    let Ok(signature) = Signature::from_slice(&signature_bytes) else {
        return false;
    };
    public.verify(message, &signature).is_ok()
}

/// A header hash is valid when its top `bits` bits are zero.
///
/// ```
/// use coin::crypto::under_target;
/// assert!(under_target(
///     "0000abcd00000000000000000000000000000000000000000000000000000000",
///     16
/// ));
/// assert!(!under_target(
///     "0001abcd00000000000000000000000000000000000000000000000000000000",
///     16
/// ));
/// ```
pub fn under_target(hash_hex: &str, bits: u32) -> bool {
    let Ok(bytes) = decode_len(hash_hex, 32) else {
        return false;
    };
    let full = (bits / 8) as usize;
    let rem = bits % 8;
    if bytes.iter().take(full).any(|byte| *byte != 0) {
        return false;
    }
    if rem == 0 {
        return true;
    }
    bytes[full] >> (8 - rem) == 0
}

fn decode_32(value: &str, label: &str) -> Result<[u8; 32]> {
    let bytes = decode_len(value, 32)?;
    bytes
        .try_into()
        .map_err(|_| crate::Error::from(format!("bad {label}")))
}

fn decode_len(value: &str, len: usize) -> Result<Vec<u8>> {
    if value.len() != len * 2 || value.chars().any(|c| c.is_ascii_uppercase()) {
        return Err(crate::Error::from("bad hex"));
    }
    hex::decode(value).map_err(|_| crate::Error::from("bad hex"))
}
