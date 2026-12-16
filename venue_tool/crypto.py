"""AES(ECB) 与 RSA(PKCS1 v1.5) 加解密工具。

接口约定（由服务端决定）：
    * 请求：客户端随机生成 AES 密钥，用服务端公钥做 RSA 加密后放入 ``enkey`` 请求头，
      业务数据用该 AES 密钥做 ECB 加密后放入 ``data`` 字段。
    * 响应：``enKey`` 为 RSA 加密的 AES 密钥，``enData`` 为 AES(ECB) 加密的业务数据。
"""

from __future__ import annotations

import base64

from Crypto.Cipher import AES, PKCS1_v1_5
from Crypto.PublicKey import RSA
from Crypto.Util.Padding import pad, unpad

_RSA_FAIL_SENTINEL = b"error"


def aes_encrypt_ecb(plain_text: str, key: str) -> str:
    """使用 AES-ECB + PKCS7 填充加密，并返回 Base64 字符串。

    Args:
        plain_text: 明文。
        key: AES 密钥，UTF-8 编码后长度须为 16/24/32 字节。

    Returns:
        Base64 编码的密文。

    Raises:
        ValueError: 密钥长度不合法。
    """
    cipher = AES.new(key.encode("utf-8"), AES.MODE_ECB)
    padded = pad(plain_text.encode("utf-8"), AES.block_size, style="pkcs7")
    return base64.b64encode(cipher.encrypt(padded)).decode("utf-8")


def aes_decrypt_ecb(cipher_text: str, key: str) -> str:
    """解密 :func:`aes_encrypt_ecb` 产生的 Base64 密文。

    Args:
        cipher_text: Base64 编码的密文。
        key: AES 密钥。

    Returns:
        明文字符串。

    Raises:
        ValueError: 密钥长度不合法、密文格式错误或填充错误。
    """
    cipher = AES.new(key.encode("utf-8"), AES.MODE_ECB)
    decrypted = cipher.decrypt(base64.b64decode(cipher_text))
    return unpad(decrypted, AES.block_size, style="pkcs7").decode("utf-8")


def rsa_encrypt(plain_text: str, public_key_base64: str) -> str:
    """使用 RSA 公钥（PKCS1 v1.5）加密，并返回 Base64 字符串。

    Args:
        plain_text: 明文。
        public_key_base64: 不含 PEM 头尾的 Base64 公钥（X.509 SubjectPublicKeyInfo）。

    Returns:
        Base64 编码的密文。
    """
    pem = f"-----BEGIN PUBLIC KEY-----\n{public_key_base64}\n-----END PUBLIC KEY-----"
    cipher = PKCS1_v1_5.new(RSA.import_key(pem))
    return base64.b64encode(cipher.encrypt(plain_text.encode("utf-8"))).decode()


def rsa_decrypt(cipher_text_base64: str, private_key_base64: str) -> str:
    """使用 RSA 私钥（PKCS1 v1.5）解密 Base64 密文。

    Args:
        cipher_text_base64: Base64 编码的密文。
        private_key_base64: 不含 PEM 头尾的 Base64 私钥（PKCS#8）。

    Returns:
        明文字符串。

    Raises:
        ValueError: 解密失败（密钥不匹配或密文损坏）。
    """
    pem = f"-----BEGIN PRIVATE KEY-----\n{private_key_base64}\n-----END PRIVATE KEY-----"
    cipher = PKCS1_v1_5.new(RSA.import_key(pem))
    decrypted = cipher.decrypt(base64.b64decode(cipher_text_base64), _RSA_FAIL_SENTINEL)
    if decrypted == _RSA_FAIL_SENTINEL:
        raise ValueError("RSA 解密失败")
    return decrypted.decode("utf-8")
