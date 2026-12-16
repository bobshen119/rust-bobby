//! AES(ECB) 与 RSA(PKCS1 v1.5) 加解密工具，行为与 Python 版 `venue_tool.crypto` 一致。

use aes::cipher::{BlockDecryptMut, BlockEncryptMut, KeyInit, block_padding::Pkcs7};
use aes::{Aes128, Aes192, Aes256};
use anyhow::{Context, Result, anyhow};
use base64::{Engine, engine::general_purpose::STANDARD};
use rsa::pkcs8::{DecodePrivateKey, DecodePublicKey};
use rsa::{Pkcs1v15Encrypt, RsaPrivateKey, RsaPublicKey};

type EcbEnc<C> = ecb::Encryptor<C>;
type EcbDec<C> = ecb::Decryptor<C>;

/// AES-ECB + PKCS7 加密，返回 Base64。密钥 UTF-8 字节长度须为 16/24/32。
pub fn aes_encrypt_ecb(plain_text: &str, key: &str) -> Result<String> {
    let key = key.as_bytes();
    let data = plain_text.as_bytes();
    let out = match key.len() {
        16 => EcbEnc::<Aes128>::new_from_slice(key)?.encrypt_padded_vec_mut::<Pkcs7>(data),
        24 => EcbEnc::<Aes192>::new_from_slice(key)?.encrypt_padded_vec_mut::<Pkcs7>(data),
        32 => EcbEnc::<Aes256>::new_from_slice(key)?.encrypt_padded_vec_mut::<Pkcs7>(data),
        n => return Err(anyhow!("AES 密钥长度必须为 16/24/32，实际 {n}")),
    };
    Ok(STANDARD.encode(out))
}

/// 解密 [`aes_encrypt_ecb`] 产生的 Base64 密文。
pub fn aes_decrypt_ecb(cipher_text: &str, key: &str) -> Result<String> {
    let key = key.as_bytes();
    let data = STANDARD.decode(cipher_text.trim()).context("AES 密文不是合法 Base64")?;
    let bad_pad = |_| anyhow!("AES 解密失败（密钥错误或填充错误）");
    let out = match key.len() {
        16 => EcbDec::<Aes128>::new_from_slice(key)?
            .decrypt_padded_vec_mut::<Pkcs7>(&data)
            .map_err(bad_pad)?,
        24 => EcbDec::<Aes192>::new_from_slice(key)?
            .decrypt_padded_vec_mut::<Pkcs7>(&data)
            .map_err(bad_pad)?,
        32 => EcbDec::<Aes256>::new_from_slice(key)?
            .decrypt_padded_vec_mut::<Pkcs7>(&data)
            .map_err(bad_pad)?,
        n => return Err(anyhow!("AES 密钥长度必须为 16/24/32，实际 {n}")),
    };
    String::from_utf8(out).context("AES 解密结果不是合法 UTF-8")
}

/// RSA 公钥（X.509 SPKI，Base64，无 PEM 头尾）+ PKCS1 v1.5 加密，返回 Base64。
pub fn rsa_encrypt(plain_text: &str, public_key_base64: &str) -> Result<String> {
    let der = STANDARD.decode(public_key_base64).context("公钥不是合法 Base64")?;
    let key = RsaPublicKey::from_public_key_der(&der).context("公钥解析失败")?;
    let enc = key
        .encrypt(&mut rand::thread_rng(), Pkcs1v15Encrypt, plain_text.as_bytes())
        .context("RSA 加密失败")?;
    Ok(STANDARD.encode(enc))
}

/// RSA 私钥（PKCS#8，Base64，无 PEM 头尾）+ PKCS1 v1.5 解密 Base64 密文。
pub fn rsa_decrypt(cipher_text_base64: &str, private_key_base64: &str) -> Result<String> {
    let der = STANDARD.decode(private_key_base64).context("私钥不是合法 Base64")?;
    let key = RsaPrivateKey::from_pkcs8_der(&der).context("私钥解析失败")?;
    let data = STANDARD.decode(cipher_text_base64.trim()).context("RSA 密文不是合法 Base64")?;
    let plain = key.decrypt(Pkcs1v15Encrypt, &data).map_err(|_| anyhow!("RSA 解密失败"))?;
    String::from_utf8(plain).context("RSA 解密结果不是合法 UTF-8")
}

#[cfg(test)]
mod tests {
    use super::*;
    use rsa::pkcs8::{EncodePrivateKey, EncodePublicKey};

    /// 内置的客户端私钥（与 client.rs 中一致），用于确认可被解析。
    const BUILTIN_PRIVATE_KEY: &str = crate::client::PRIVATE_KEY;

    #[test]
    fn aes_往返() {
        let key = "ABCDEFGHJKMNPQRSTWXYZabcdefhijkm";
        let enc = aes_encrypt_ecb("你好 world {\"a\":1}", key).unwrap();
        assert_eq!(aes_decrypt_ecb(&enc, key).unwrap(), "你好 world {\"a\":1}");
    }

    #[test]
    fn aes_已知向量() {
        // 与 pycryptodome 的 AES-128-ECB + PKCS7 结果一致
        let enc = aes_encrypt_ecb("hello", "0123456789abcdef").unwrap();
        assert_eq!(enc, "Z0x+8454yr2c7JwSWCOmOQ==");
        assert_eq!(aes_decrypt_ecb(&enc, "0123456789abcdef").unwrap(), "hello");
    }

    #[test]
    fn aes_密钥长度非法() {
        assert!(aes_encrypt_ecb("x", "short").is_err());
        assert!(aes_decrypt_ecb("AAAA", "short").is_err());
    }

    #[test]
    fn aes_错误密钥解密失败() {
        let enc = aes_encrypt_ecb("secret message", "0123456789abcdef").unwrap();
        let res = aes_decrypt_ecb(&enc, "fedcba9876543210");
        assert!(res.is_err() || res.unwrap() != "secret message");
    }

    #[test]
    fn rsa_往返() {
        let private = RsaPrivateKey::new(&mut rand::thread_rng(), 1024).unwrap();
        let pub_b64 = STANDARD.encode(private.to_public_key().to_public_key_der().unwrap().as_bytes());
        let priv_b64 = STANDARD.encode(private.to_pkcs8_der().unwrap().as_bytes());
        let enc = rsa_encrypt("ABCDEFGHJKMNPQRSTWXYZabcdefhijkm", &pub_b64).unwrap();
        assert_eq!(rsa_decrypt(&enc, &priv_b64).unwrap(), "ABCDEFGHJKMNPQRSTWXYZabcdefhijkm");
    }

    #[test]
    fn rsa_内置密钥可解析() {
        assert!(rsa_encrypt("x", crate::client::PUBLIC_KEY).is_ok());
        // 内置私钥可解析（解密乱码密文会失败，但不是解析失败）
        let err = rsa_decrypt("AAAA", BUILTIN_PRIVATE_KEY).unwrap_err().to_string();
        assert!(err.contains("RSA 解密失败"), "{err}");
    }

    #[test]
    fn rsa_错误密钥解密失败() {
        let a = RsaPrivateKey::new(&mut rand::thread_rng(), 1024).unwrap();
        let b = RsaPrivateKey::new(&mut rand::thread_rng(), 1024).unwrap();
        let pub_a = STANDARD.encode(a.to_public_key().to_public_key_der().unwrap().as_bytes());
        let priv_b = STANDARD.encode(b.to_pkcs8_der().unwrap().as_bytes());
        let enc = rsa_encrypt("hello", &pub_a).unwrap();
        assert!(rsa_decrypt(&enc, &priv_b).is_err());
    }
}
