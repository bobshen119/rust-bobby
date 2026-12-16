"""venue_tool 单元测试。"""

from __future__ import annotations

import base64
import json
import json as _json
from datetime import datetime, timedelta

import pytest
from Crypto.Cipher import PKCS1_v1_5
from Crypto.PublicKey import RSA

from venue_tool import client, crypto
from venue_tool.cli import match_fields
from venue_tool.slots import generate_random_string, get_half_hour_slots, wait_until


def test_aes_ecb_roundtrip() -> None:
    key = generate_random_string(32)
    text = '{"msg":"你好"}'
    assert crypto.aes_decrypt_ecb(crypto.aes_encrypt_ecb(text, key), key) == text


def _public_b64(key: RSA.RsaKey) -> str:
    """导出不含 PEM 头尾的 Base64 公钥（X.509 DER）。"""
    return base64.b64encode(key.publickey().export_key("DER")).decode()


def _client_public_b64() -> str:
    """由内置私钥推导出对应公钥（服务端用它加密响应里的 AES 密钥）。"""
    pem = f"-----BEGIN PRIVATE KEY-----\n{client.PRIVATE_KEY}\n-----END PRIVATE KEY-----"
    return _public_b64(RSA.import_key(pem))


def test_rsa_roundtrip_with_embedded_private_key() -> None:
    """内置私钥可解开用其对应公钥加密的密文（对应响应解密）。"""
    secret = generate_random_string(32)
    enc = crypto.rsa_encrypt(secret, _client_public_b64())
    assert crypto.rsa_decrypt(enc, client.PRIVATE_KEY) == secret


def test_embedded_public_key_is_loadable() -> None:
    """内置服务端公钥可被正常加载并用于加密（对应请求 enkey）。"""
    assert crypto.rsa_encrypt(generate_random_string(32), client.PUBLIC_KEY)


def test_rsa_decrypt_bad_ciphertext_raises() -> None:
    other = RSA.generate(1024)
    enc = base64.b64encode(
        PKCS1_v1_5.new(other.publickey()).encrypt(b"x")
    ).decode()
    with pytest.raises(ValueError):
        crypto.rsa_decrypt(enc, client.PRIVATE_KEY)


def test_random_string_charset_and_length() -> None:
    s = generate_random_string(32)
    assert len(s) == 32
    assert set(s) <= set("ABCDEFGHJKMNPQRSTWXYZabcdefhijkmnprstwxyz2345678")


def test_half_hour_slots_with_row_index() -> None:
    assert get_half_hour_slots("16:00", "17:00") == [
        {"startTime": "16:00", "endTime": "16:30", "rowsIndex": 18},
        {"startTime": "16:30", "endTime": "17:00", "rowsIndex": 19},
    ]


def test_half_hour_slots_partial_last_slot_and_empty() -> None:
    slots = get_half_hour_slots("07:00", "07:45")
    assert [s["endTime"] for s in slots] == ["07:30", "07:45"]
    assert get_half_hour_slots("17:00", "16:00") == []


def test_wait_until_rolls_to_tomorrow_and_stops() -> None:
    clock = {"now": datetime(2026, 1, 1, 13, 0, 0)}

    def fake_sleep(seconds: float) -> None:
        clock["now"] += timedelta(seconds=seconds)

    wait_until("12:00:00", now_func=lambda: clock["now"], sleep_func=fake_sleep)
    assert clock["now"] >= datetime(2026, 1, 2, 12, 0, 0)


def test_match_fields_sets_price() -> None:
    fields = [
        client.Field("1", "硬地场5", 0),
        client.Field("2", "硬地场3", 0),
        client.Field("3", "草地场1", 0),
    ]
    got = match_fields(fields, "硬地场5|硬地场3", 25)
    assert [(f.field_name, f.price) for f in got] == [("硬地场5", 25), ("硬地场3", 25)]


def test_build_book_list_uuid_matches_original_format() -> None:
    field = client.Field("F1", "硬地场5", 25)
    slots = get_half_hour_slots("16:00", "16:30")
    item = client.build_book_list(slots, field, 2, "batch")[0]
    assert base64.b64decode(item["uuid"]).decode() == "F1_16:00_16:30"
    assert item["price"] == "25" and item["columnsIndex"] == 2 and item["rowspan"] == 1


def test_order_payload_paid_and_free() -> None:
    paid = client.build_order_payload("2026-01-01", [], 50)
    assert paid["cash"] == {"payid": "4", "amount": 50}
    assert paid["needCash"] == 50 and "traceId" in paid
    free = client.build_order_payload("2026-01-01", [], 0)
    assert "cash" not in free and free["totalAmount"] == 0


class _FakeResp:
    def __init__(self, status: int, body: dict | None = None, text: str = "") -> None:
        self.status_code = status
        self._body = body or {}
        self.text = text or json.dumps(body or {})

    def json(self) -> dict:
        return self._body


class _FakeSession:
    """模拟服务端：用服务端私钥解开请求，再按同一 AES 密钥加密响应。"""

    def __init__(self, behaviour: str, server_key: RSA.RsaKey) -> None:
        self.headers: dict[str, str] = {}
        self.behaviour = behaviour
        self.server_key = server_key
        self.last_payload: dict | None = None

    def post(self, url: str, json: dict, timeout: int, headers: dict | None = None) -> _FakeResp:
        if self.behaviour == "booked":
            return _FakeResp(200, text='{"msg":"已被预定"}')
        if self.behaviour == "http_error":
            return _FakeResp(500, text="boom")
        if url.endswith("/list"):
            data = {"fieldList": [{"fieldId": "9", "fieldName": "硬地场5"}]}
            return _FakeResp(200, self._encrypt(data, client.generate_random_string()))
        aes_key = (
            PKCS1_v1_5.new(self.server_key)
            .decrypt(base64.b64decode(headers["enkey"]), b"error")
            .decode()
        )
        self.last_payload = _json.loads(
            crypto.aes_decrypt_ecb(json["data"], aes_key)
        )
        return _FakeResp(200, self._encrypt({"orderId": "X1"}, aes_key))

    @staticmethod
    def _encrypt(data: dict, aes_key: str) -> dict:
        return {
            "enKey": crypto.rsa_encrypt(aes_key, _client_public_b64()),
            "enData": crypto.aes_encrypt_ecb(_json.dumps(data), aes_key),
        }


@pytest.fixture()
def make_session(monkeypatch: pytest.MonkeyPatch):
    """生成临时服务端密钥对，并让客户端使用其公钥。"""
    server_key = RSA.generate(1024)
    monkeypatch.setattr(client, "PUBLIC_KEY", _public_b64(server_key))
    return lambda behaviour: _FakeSession(behaviour, server_key)


def test_fetch_fields_decrypts_response(make_session) -> None:
    c = client.VenueClient("tok", session=make_session("ok"))  # type: ignore[arg-type]
    assert c.fetch_fields("2026-01-01") == [client.Field("9", "硬地场5", 0)]


def test_submit_success_sends_decryptable_payload(make_session) -> None:
    session = make_session("ok")
    c = client.VenueClient("tok", session=session)  # type: ignore[arg-type]
    slots = get_half_hour_slots("16:00", "17:00")
    res = c.submit("2026-01-01", slots, client.Field("9", "硬地场5", 25), 0)
    assert res.status is client.BookingStatus.SUCCESS
    assert session.last_payload["totalAmount"] == 50
    assert len(session.last_payload["bookList"]) == 2


@pytest.mark.parametrize(
    ("behaviour", "status"),
    [("booked", client.BookingStatus.ALREADY_BOOKED), ("http_error", client.BookingStatus.FAILED)],
)
def test_submit_failure_modes(make_session, behaviour: str, status: client.BookingStatus) -> None:
    c = client.VenueClient("tok", session=make_session(behaviour))  # type: ignore[arg-type]
    res = c.submit("2026-01-01", get_half_hour_slots("16:00", "16:30"), client.Field("9", "x", 0), 0)
    assert res.status is status
