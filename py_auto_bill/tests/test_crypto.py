"""crypto 模块单元测试。"""

from __future__ import annotations

import base64

import pytest
from Crypto.Cipher import PKCS1_v1_5
from Crypto.PublicKey import RSA

import client
import crypto
from slots import generate_random_string


def _public_b64(key: RSA.RsaKey) -> str:
    """导出不含 PEM 头尾的 Base64 公钥（X.509 DER）。"""
    return base64.b64encode(key.publickey().export_key("DER")).decode()


def _client_public_b64() -> str:
    """由内置私钥推导出对应公钥（服务端用它加密响应里的 AES 密钥）。"""
    pem = f"-----BEGIN PRIVATE KEY-----\n{client.PRIVATE_KEY}\n-----END PRIVATE KEY-----"
    return _public_b64(RSA.import_key(pem))


def test_aes_ecb_roundtrip() -> None:
    key = generate_random_string(32)
    text = '{"msg":"你好"}'
    assert crypto.aes_decrypt_ecb(crypto.aes_encrypt_ecb(text, key), key) == text


def test_rsa_roundtrip_with_embedded_private_key() -> None:
    secret = generate_random_string(32)
    enc = crypto.rsa_encrypt(secret, _client_public_b64())
    assert crypto.rsa_decrypt(enc, client.PRIVATE_KEY) == secret


def test_embedded_public_key_is_loadable() -> None:
    assert crypto.rsa_encrypt(generate_random_string(32), client.PUBLIC_KEY)


def test_rsa_decrypt_bad_ciphertext_raises() -> None:
    other = RSA.generate(1024)
    enc = base64.b64encode(PKCS1_v1_5.new(other.publickey()).encrypt(b"x")).decode()
    with pytest.raises(ValueError):
        crypto.rsa_decrypt(enc, client.PRIVATE_KEY)
