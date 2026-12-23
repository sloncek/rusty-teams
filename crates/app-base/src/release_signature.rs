use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use ring::signature::{ED25519, UnparsedPublicKey};

pub const SIGNATURE_SUFFIX: &str = ".sig";
pub const TAG_SIGNATURE_SUFFIX: &str = ".tag.sig";
const PUBLIC_KEY_BYTES: usize = 32;

static PUBLIC_KEYS: OnceLock<Vec<[u8; PUBLIC_KEY_BYTES]>> = OnceLock::new();

/// Takes comma-separated keys so a reserve key can sign when the main key is lost.
/// A malformed key still makes signatures required, so every update is refused instead of accepted.
pub fn set_public_keys(encoded: &str) -> Result<(), String> {
    let decoded = decode_public_keys(encoded);
    let _ = PUBLIC_KEYS.set(
        decoded
            .clone()
            .unwrap_or_else(|_| vec![[0; PUBLIC_KEY_BYTES]]),
    );
    decoded.map(|_| ())
}

pub fn required() -> bool {
    PUBLIC_KEYS.get().is_some()
}

fn decode_public_keys(encoded: &str) -> Result<Vec<[u8; PUBLIC_KEY_BYTES]>, String> {
    encoded.split(',').map(decode_public_key).collect()
}

fn decode_public_key(encoded: &str) -> Result<[u8; PUBLIC_KEY_BYTES], String> {
    STANDARD
        .decode(encoded.trim())
        .map_err(|error| error.to_string())?
        .try_into()
        .map_err(|_| "release public key is not 32 bytes".to_owned())
}

pub fn signature_path(file: &Path) -> PathBuf {
    sidecar_path(file, SIGNATURE_SUFFIX)
}

pub fn tag_signature_path(file: &Path) -> PathBuf {
    sidecar_path(file, TAG_SIGNATURE_SUFFIX)
}

fn sidecar_path(file: &Path, suffix: &str) -> PathBuf {
    let mut name = file.file_name().unwrap_or_default().to_owned();
    name.push(suffix);
    file.with_file_name(name)
}

pub fn verify(bytes: &[u8], signature: &str) -> Result<(), String> {
    match PUBLIC_KEYS.get() {
        Some(keys) => verify_with_any(keys, bytes, signature),
        None => Err("this build has no release verification key; use the release page".to_owned()),
    }
}

fn verify_with_any(
    keys: &[[u8; PUBLIC_KEY_BYTES]],
    bytes: &[u8],
    signature: &str,
) -> Result<(), String> {
    keys.iter()
        .map(|key| verify_with(key, bytes, signature))
        .find(Result::is_ok)
        .unwrap_or_else(|| Err("update signature does not match".to_owned()))
}

fn verify_with(key: &[u8], bytes: &[u8], signature: &str) -> Result<(), String> {
    let signature = STANDARD
        .decode(signature.trim())
        .map_err(|_| "update signature is not base64".to_owned())?;
    UnparsedPublicKey::new(&ED25519, key)
        .verify(bytes, &signature)
        .map_err(|_| "update signature does not match".to_owned())
}

// Keep this message identical to the one signed by .github/workflows/build.yml.
pub(crate) fn tag_message(tag: &str, bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};

    format!(
        "rusty-teams update {tag} sha256:{:x}\n",
        Sha256::digest(bytes)
    )
}

pub fn verify_tag(tag: &str, bytes: &[u8], signature: &str) -> Result<(), String> {
    verify(tag_message(tag, bytes).as_bytes(), signature)
        .map_err(|_| "update signature does not match its version".to_owned())
}

/// Staged executables must still match both signatures, including on startup.
pub fn verify_file(file: &Path, tag: &str) -> Result<(), String> {
    verified_bytes(file, tag).map(drop)
}

pub(crate) fn verified_bytes(file: &Path, tag: &str) -> Result<Vec<u8>, String> {
    match PUBLIC_KEYS.get() {
        Some(keys) => verified_bytes_with_keys(file, tag, keys),
        None => Err("this build has no release verification key".to_owned()),
    }
}

pub(crate) fn verified_bytes_with_keys(
    file: &Path,
    tag: &str,
    keys: &[[u8; PUBLIC_KEY_BYTES]],
) -> Result<Vec<u8>, String> {
    use crate::updater::read_staged_file;

    let signature = read_staged_file(&signature_path(file))
        .map_err(|error| format!("read staged update signature: {error}"))?;
    let tag_signature = read_staged_file(&tag_signature_path(file))
        .map_err(|error| format!("read staged update version signature: {error}"))?;
    let signature = std::str::from_utf8(&signature).map_err(|error| error.to_string())?;
    let tag_signature = std::str::from_utf8(&tag_signature).map_err(|error| error.to_string())?;
    let bytes = read_staged_file(file).map_err(|error| error.to_string())?;
    verify_with_any(keys, &bytes, signature)?;
    verify_with_any(keys, tag_message(tag, &bytes).as_bytes(), tag_signature)
        .map_err(|_| "staged update signature does not match its version".to_owned())?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use ring::rand::SystemRandom;
    use ring::signature::{Ed25519KeyPair, KeyPair};

    use super::*;

    fn key_pair() -> Ed25519KeyPair {
        let document = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
        Ed25519KeyPair::from_pkcs8(document.as_ref()).unwrap()
    }

    #[test]
    fn a_build_without_keys_refuses_downloads_and_local_staging() {
        assert!(!required());
        assert!(verify(b"MZ release", "").is_err());
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("teams");
        std::fs::write(&file, b"MZ release").unwrap();
        std::fs::write(signature_path(&file), "").unwrap();
        assert!(verify_file(&file, "v1.2.0").is_err());
        assert!(verified_bytes_with_keys(&file, "v1.2.0", &[[1; 32]]).is_err());
        std::fs::remove_file(signature_path(&file)).unwrap();
        assert!(verified_bytes_with_keys(&file, "v1.2.0", &[[1; 32]]).is_err());
        assert!(!crate::updater::self_update_allowed());
    }

    #[test]
    fn only_the_signed_bytes_pass() {
        let pair = key_pair();
        let signature = STANDARD.encode(pair.sign(b"MZ release").as_ref());
        let key = pair.public_key().as_ref();
        assert!(verify_with(key, b"MZ release", &signature).is_ok());
        assert!(verify_with(key, b"MZ tampered", &signature).is_err());
        assert!(verify_with(key, b"MZ release", "not base64!").is_err());
        let other = key_pair();
        assert!(verify_with(other.public_key().as_ref(), b"MZ release", &signature).is_err());
    }

    #[test]
    fn the_version_signature_matches_only_its_release() {
        let pair = key_pair();
        let input = b"MZ release";
        let signed_tag = "v1.2.0";
        let signature = STANDARD.encode(
            pair.sign(tag_message(signed_tag, input).as_bytes())
                .as_ref(),
        );
        let key = pair.public_key().as_ref();
        assert!(verify_with(key, tag_message(signed_tag, input).as_bytes(), &signature).is_ok());
        assert!(verify_with(key, tag_message("v1.2.1", input).as_bytes(), &signature).is_err());
        assert!(
            verify_with(
                key,
                tag_message(signed_tag, b"MZ updated").as_bytes(),
                &signature
            )
            .is_err()
        );
        assert_eq!(
            tag_message(signed_tag, b""),
            "rusty-teams update v1.2.0 sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855\n"
        );
    }

    #[test]
    fn a_signature_made_like_the_release_workflow_verifies() {
        let key = decode_public_key("yalY2CAZWdF0tWpAnyX4vGRTjbZpXZSUDMzGVNQz8fc=").unwrap();
        let signature = "uoIDo7LK8GE9BI8Wi76aAOMlaB65W9OLhwLgVAsxloOpzCWkpNmRKc3gX1RdFVpwNaH+s+Da4fK5jyzpUNzJAQ==";
        assert!(verify_with(&key, b"MZ release", signature).is_ok());
        assert!(verify_with(&key, b"MZ release!", signature).is_err());
    }

    #[test]
    fn a_public_key_must_be_32_bytes() {
        let pair = key_pair();
        assert!(decode_public_key(&STANDARD.encode(pair.public_key().as_ref())).is_ok());
        assert!(decode_public_key(&STANDARD.encode([1_u8; 31])).is_err());
        assert!(decode_public_key("%%%").is_err());
    }

    #[test]
    fn the_reserve_key_signs_when_the_main_key_is_lost() {
        let main = key_pair();
        let reserve = key_pair();
        let encoded = format!(
            "{}, {}",
            STANDARD.encode(main.public_key().as_ref()),
            STANDARD.encode(reserve.public_key().as_ref())
        );
        let keys = decode_public_keys(&encoded).unwrap();
        let by_reserve = STANDARD.encode(reserve.sign(b"MZ release").as_ref());
        assert!(verify_with_any(&keys, b"MZ release", &by_reserve).is_ok());
        let stranger = STANDARD.encode(key_pair().sign(b"MZ release").as_ref());
        assert!(verify_with_any(&keys, b"MZ release", &stranger).is_err());
        assert!(decode_public_keys(&format!("{encoded},%%%")).is_err());
    }

    #[test]
    fn the_signature_sits_beside_the_file() {
        assert_eq!(
            signature_path(Path::new("update/teams.exe")),
            PathBuf::from("update/teams.exe.sig")
        );
    }
}
