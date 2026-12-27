//! 发布清单的 detached ECDSA P-256 / SHA-256 签名验证。

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use p256::ecdsa::signature::Verifier;
use p256::ecdsa::{Signature, VerifyingKey};
use p256::pkcs8::DecodePublicKey;

/// 发布签名验证入口。
pub struct UpdateSignature;

impl UpdateSignature {
    /// 校验 `payload` 原始字节上的 P-256 SHA-256 签名。
    ///
    /// 公钥是 SubjectPublicKeyInfo DER 的 Base64；签名是 IEEE P1363 固定字段拼接
    /// （32 字节 r || 32 字节 s）的 Base64。任何格式错误均按验证失败处理。
    pub fn verify(payload: &[u8], signature_base64: &str, public_key_base64: &str) -> bool {
        let Ok(public_key_bytes) = decode_base64(public_key_base64) else {
            return false;
        };
        let Ok(verifying_key) = VerifyingKey::from_public_key_der(&public_key_bytes) else {
            return false;
        };
        let Ok(signature_bytes) = decode_base64(signature_base64) else {
            return false;
        };
        let Ok(signature) = Signature::from_slice(&signature_bytes) else {
            return false;
        };
        verifying_key.verify(payload, &signature).is_ok()
    }
}

/// 模拟 .NET `Convert.FromBase64String` 忽略 ASCII 空白的行为。
fn decode_base64(value: &str) -> Result<Vec<u8>, base64::DecodeError> {
    let compact: String = value
        .chars()
        .filter(|character| !character.is_ascii_whitespace())
        .collect();
    STANDARD.decode(compact.as_bytes())
}
