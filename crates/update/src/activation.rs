//! Signed activation codes (JetBrains-style license certificates),
//! bound to one device code.
//!
//! The publisher (private repository) signs a small payload — product, edition/tier,
//! licensee, license id, device binding, issue/expiry — with the main
//! signing key; the client verifies it offline against the embedded
//! main public key (or the rotated key a recovery rotation
//! installed). It is not a random string the server looks up: the
//! code itself carries the license terms and the signature, so
//! tampering, another product, or another machine fails verification
//! with no network involved. The only online part is revocation: the
//! admin app (private repository) registers the code's metadata
//! (never the code) with the
//! Cloudflare backend, and the license heartbeat answers whether that
//! `license_id` was revoked.

use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};

use crate::manifest::normalize_device_code;

const DOMAIN: &[u8] = b"eirvan-activation-v1\n";
#[cfg(test)]
const PREFIX: &str = "EIRVAN1-";
const BASE32: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Activation {
    /// Device code this activation is bound to (as generated).
    pub device_code: String,
    pub issued_at_ms: u64,
    /// `None` = never expires.
    pub expires_at_ms: Option<u64>,
    /// Edition/tier label from the admin app (e.g. `pro`; may be
    /// empty on codes generated before tiers existed).
    #[serde(default)]
    pub tier: String,
    /// Product the license is for. Empty on legacy codes, which are
    /// accepted as this product; new codes always carry `eirvan`.
    #[serde(default)]
    pub product: String,
    /// Who the license was issued to (name/note from the admin app).
    #[serde(default)]
    pub licensee: String,
    /// Unique id of this license, registered with the backend for
    /// listing/revocation. Empty on legacy codes (not revocable).
    #[serde(default)]
    pub license_id: String,
}

/// Product id new activation codes are issued for.
pub const ACTIVATION_PRODUCT: &str = "eirvan";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActivationError {
    Malformed,
    BadSignature,
    WrongDevice,
    WrongProduct,
    Expired,
    NoKey,
}

impl std::fmt::Display for ActivationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let message = match self {
            Self::Malformed => "激活码格式不对",
            Self::BadSignature => "激活码签名无效",
            Self::WrongDevice => "激活码不是这台设备的（设备码不匹配）",
            Self::WrongProduct => "激活码不是 EIRVAN 的（产品不匹配）",
            Self::Expired => "激活码已过期",
            Self::NoKey => "尚未配置签名公钥，无法校验激活码",
        };
        f.write_str(message)
    }
}

impl std::error::Error for ActivationError {}

#[cfg(test)]
fn encode_base32(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 8 / 5 + 1);
    let mut buffer = 0u32;
    let mut bits = 0u32;
    for &byte in bytes {
        buffer = (buffer << 8) | u32::from(byte);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(BASE32[((buffer >> bits) & 31) as usize] as char);
        }
    }
    if bits > 0 {
        out.push(BASE32[((buffer << (5 - bits)) & 31) as usize] as char);
    }
    out
}

fn decode_base32(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() * 5 / 8);
    let mut buffer = 0u32;
    let mut bits = 0u32;
    for ch in text.chars() {
        // Crockford aliases people type by hand.
        let ch = match ch {
            'O' => '0',
            'I' | 'L' => '1',
            other => other,
        };
        let value = BASE32.iter().position(|&c| c as char == ch)? as u32;
        buffer = (buffer << 5) | value;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
        }
    }
    Some(out)
}

/// Verifies `code` for this device against a hex public key.
/// Whitespace, dashes and case in the pasted code are ignored.
pub fn verify_activation_code(
    code: &str,
    public_key_hex: &str,
    device_code: &str,
    now_ms: u64,
) -> Result<Activation, ActivationError> {
    let mut key_bytes = [0; 32];
    hex::decode_to_slice(public_key_hex.trim(), &mut key_bytes)
        .map_err(|_| ActivationError::NoKey)?;
    let key = VerifyingKey::from_bytes(&key_bytes).map_err(|_| ActivationError::NoKey)?;
    let cleaned: String = code
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_uppercase())
        .collect();
    let body = cleaned
        .strip_prefix("EIRVAN1")
        .ok_or(ActivationError::Malformed)?;
    let blob = decode_base32(body).ok_or(ActivationError::Malformed)?;
    if blob.len() < 2 + 64 {
        return Err(ActivationError::Malformed);
    }
    let payload_len = u16::from_le_bytes([blob[0], blob[1]]) as usize;
    if blob.len() != 2 + payload_len + 64 {
        return Err(ActivationError::Malformed);
    }
    let payload = &blob[2..2 + payload_len];
    let mut signature = [0; 64];
    signature.copy_from_slice(&blob[2 + payload_len..]);
    key.verify_strict(
        &[DOMAIN, payload].concat(),
        &Signature::from_bytes(&signature),
    )
    .map_err(|_| ActivationError::BadSignature)?;
    let activation: Activation =
        serde_json::from_slice(payload).map_err(|_| ActivationError::Malformed)?;
    if !activation.product.is_empty() && activation.product != ACTIVATION_PRODUCT {
        return Err(ActivationError::WrongProduct);
    }
    // Empty device_code = batch code sold unbound (card-shop
    // stock): valid on the first device that uses it, and the
    // backend claims it for that device on heartbeat, so the
    // same code on a second machine reads as revoked there.
    if !activation.device_code.trim().is_empty()
        && normalize_device_code(&activation.device_code) != normalize_device_code(device_code)
    {
        return Err(ActivationError::WrongDevice);
    }
    if activation
        .expires_at_ms
        .is_some_and(|expires| now_ms >= expires)
    {
        return Err(ActivationError::Expired);
    }
    Ok(activation)
}

#[cfg(test)]
mod tests {
    use ed25519_dalek::{Signer as _, SigningKey};

    use super::*;

    /// Test-only issuance mirroring the private publisher's format,
    /// so verification is exercised against real signed codes.
    fn make_code(activation: &Activation, key: &SigningKey) -> String {
        let payload = serde_json::to_vec(activation).unwrap_or_default();
        let signature = key.sign(&[DOMAIN, &payload].concat()).to_bytes();
        let mut blob = Vec::with_capacity(2 + payload.len() + signature.len());
        blob.extend_from_slice(&(payload.len() as u16).to_le_bytes());
        blob.extend_from_slice(&payload);
        blob.extend_from_slice(&signature);
        let encoded = encode_base32(&blob);
        let grouped: Vec<&str> = encoded
            .as_bytes()
            .chunks(4)
            .map(|chunk| std::str::from_utf8(chunk).unwrap_or_default())
            .collect();
        format!("{PREFIX}{}", grouped.join("-"))
    }

    fn activation(expires: Option<u64>) -> Activation {
        Activation {
            device_code: "E-AAAA-BBBB-CCCC-DDDD".into(),
            issued_at_ms: 100,
            expires_at_ms: expires,
            tier: "pro".into(),
            product: ACTIVATION_PRODUCT.into(),
            licensee: "Tester".into(),
            license_id: "lic-test-1".into(),
        }
    }

    #[test]
    fn unbound_batch_code_verifies_on_any_device() {
        let key = SigningKey::from_bytes(&[9; 32]);
        let public = hex::encode(key.verifying_key().to_bytes());
        let mut act = activation(None);
        act.device_code = String::new();
        let code = make_code(&act, &key);
        assert!(verify_activation_code(&code, &public, "E-XXXX-YYYY", 50).is_ok());
        assert!(verify_activation_code(&code, &public, "E-AAAA-BBBB-CCCC-DDDD", 50).is_ok());
    }

    #[test]
    fn code_round_trips_and_binds_to_device() {
        let key = SigningKey::from_bytes(&[9; 32]);
        let public = hex::encode(key.verifying_key().to_bytes());
        let code = make_code(&activation(None), &key);
        assert!(code.starts_with("EIRVAN1-"), "{code}");
        let ok = verify_activation_code(&code, &public, "E-AAAA-BBBB-CCCC-DDDD", 200).unwrap();
        assert_eq!(ok.tier, "pro");
        assert_eq!(ok.product, "eirvan");
        assert_eq!(ok.licensee, "Tester");
        assert_eq!(ok.license_id, "lic-test-1");
        // Pasted without dashes / lowercase still verifies.
        let messy = code.replace('-', " ").to_lowercase();
        assert!(verify_activation_code(&messy, &public, "EAAAABBBBCCCCDDDD", 200).is_ok());
        // Another device, another key, tampering: all rejected.
        assert_eq!(
            verify_activation_code(&code, &public, "E-XXXX-YYYY-ZZZZ-WWWW", 200),
            Err(ActivationError::WrongDevice)
        );
        let other = SigningKey::from_bytes(&[8; 32]);
        let other_public = hex::encode(other.verifying_key().to_bytes());
        assert_eq!(
            verify_activation_code(&code, &other_public, "E-AAAA-BBBB-CCCC-DDDD", 200),
            Err(ActivationError::BadSignature)
        );
        let mut tampered = code.clone();
        tampered.replace_range(20..21, "0");
        if tampered == code {
            tampered.replace_range(20..21, "1");
        }
        assert!(verify_activation_code(&tampered, &public, "E-AAAA-BBBB-CCCC-DDDD", 200).is_err());
        assert_eq!(
            verify_activation_code("hello", &public, "E-AAAA-BBBB-CCCC-DDDD", 200),
            Err(ActivationError::Malformed)
        );
        assert_eq!(
            verify_activation_code(&code, "", "E-AAAA-BBBB-CCCC-DDDD", 200),
            Err(ActivationError::NoKey)
        );
    }

    #[test]
    fn legacy_code_without_product_still_verifies_and_wrong_product_fails() {
        let key = SigningKey::from_bytes(&[9; 32]);
        let public = hex::encode(key.verifying_key().to_bytes());
        // Payload shape from before product/licensee/license_id.
        let legacy = serde_json::json!({
            "device_code": "E-AAAA-BBBB-CCCC-DDDD",
            "issued_at_ms": 100,
            "expires_at_ms": null,
            "tier": "pro",
        });
        let payload = serde_json::to_vec(&legacy).unwrap();
        let signature = key.sign(&[DOMAIN, &payload].concat()).to_bytes();
        let mut blob = Vec::new();
        blob.extend_from_slice(&(payload.len() as u16).to_le_bytes());
        blob.extend_from_slice(&payload);
        blob.extend_from_slice(&signature);
        let code = format!("{PREFIX}{}", encode_base32(&blob));
        let ok = verify_activation_code(&code, &public, "E-AAAA-BBBB-CCCC-DDDD", 200).unwrap();
        assert!(ok.product.is_empty() && ok.license_id.is_empty());
        let mut other = activation(None);
        other.product = "other-app".into();
        let code = make_code(&other, &key);
        assert_eq!(
            verify_activation_code(&code, &public, "E-AAAA-BBBB-CCCC-DDDD", 200),
            Err(ActivationError::WrongProduct)
        );
    }

    #[test]
    fn expiry_is_enforced() {
        let key = SigningKey::from_bytes(&[9; 32]);
        let public = hex::encode(key.verifying_key().to_bytes());
        let code = make_code(&activation(Some(1_000)), &key);
        assert!(verify_activation_code(&code, &public, "E-AAAA-BBBB-CCCC-DDDD", 999).is_ok());
        assert_eq!(
            verify_activation_code(&code, &public, "E-AAAA-BBBB-CCCC-DDDD", 1_000),
            Err(ActivationError::Expired)
        );
    }
}
