"""client 模块单元测试。"""

from __future__ import annotations

import base64
import json

import pytest
from Crypto.PublicKey import RSA

import client
import crypto
from client import BookingStatus, Field, VenueClient
from slots import generate_random_string, get_half_hour_slots


def _client_public_b64() -> str:
    """由内置私钥推导出对应公钥（服务端用它加密响应里的 AES 密钥）。"""
    pem = f"-----BEGIN PRIVATE KEY-----\n{client.PRIVATE_KEY}\n-----END PRIVATE KEY-----"
    return base64.b64encode(RSA.import_key(pem).publickey().export_key("DER")).decode()


def _encrypted_body(payload: dict) -> dict:
    """按接口约定加密一段业务 JSON，得到 ``{enKey, enData}``。"""
    aes_key = generate_random_string(32)
    return {
        "enKey": crypto.rsa_encrypt(aes_key, _client_public_b64()),
        "enData": crypto.aes_encrypt_ecb(json.dumps(payload), aes_key),
    }


class _FakeResp:
    def __init__(self, status: int, body: dict | None = None, text: str = "") -> None:
        self.status_code = status
        self._body = body or {}
        self.text = text or json.dumps(body or {})

    def json(self) -> dict:
        return self._body


class _FakeSession:
    """记录请求并返回预设响应的假会话。"""

    def __init__(self, responder) -> None:
        self.headers: dict[str, str] = {}
        self.calls: list[dict] = []
        self._responder = responder

    def post(self, url, json=None, headers=None, timeout=None):  # noqa: A002
        self.calls.append({"url": url, "json": json, "headers": headers})
        return self._responder(url, json, headers)


def test_build_book_list_uuid_rowsindex_and_price() -> None:
    field = Field("100026001004001", "1号场", 0, {("20:00", "20:30"): 25})
    slots = get_half_hour_slots("20:00", "21:00")
    items = client.build_book_list(slots, field, fallback_price=0, batch_id="batch")

    assert base64.b64decode(items[0]["uuid"]).decode() == "100026001004001_20:00_20:30"
    assert items[0]["rowsIndex"] == 26 and items[0]["columnsIndex"] == 0
    assert items[0]["price"] == "25" and items[0]["rowspan"] == 1
    assert items[0]["fieldStatus"] == 1 and items[0]["selected"] is False
    assert items[1]["price"] == "0"  # timeList 无该行价格 -> 回退 fallback=0
    assert items[0]["batchId"] == items[1]["batchId"] == "batch"


def test_order_payload_paid_and_free() -> None:
    paid = client.build_order_payload("st", "1", "2026-12-21", [], 100)
    assert paid["cash"] == {"payid": "4", "amount": 100}
    assert paid["needCash"] == 100 and paid["totalAmount"] == 100
    assert "traceId" in paid and len(paid["traceId"]) == 32

    free = client.build_order_payload("st", "1", "2026-12-21", [], 0)
    assert "cash" not in free and "traceId" not in free
    assert free["totalAmount"] == 0 and free["cardList"] == []


def test_fetch_fields_parses_time_list() -> None:
    payload = {
        "fieldList": [
            {
                "fieldId": "100026001004001",
                "fieldName": "1号场",
                "timeList": [
                    {"startTime": "20:00", "endTime": "20:30", "price": "25"},
                    {"startTime": "20:30", "endTime": "21:00", "price": "25"},
                ],
            },
            {"fieldId": "100026001004002", "fieldName": "2号场"},
        ]
    }
    session = _FakeSession(lambda *_: _FakeResp(200, _encrypted_body(payload)))
    fields = VenueClient("tok", session=session).fetch_fields("2026-12-21")

    assert [f.field_id for f in fields] == ["100026001004001", "100026001004002"]
    assert fields[0].columns_index == 0 and fields[1].columns_index == 1
    assert fields[0].half_hour_price("20:00", "20:30", 0) == 25
    assert fields[1].half_hour_price("20:00", "20:30", 30) == 30  # 无价格回退
    assert fields[0].field_name == "1号场"


def test_fetch_fields_non_200_raises() -> None:
    session = _FakeSession(lambda *_: _FakeResp(500, text="boom"))
    with pytest.raises(client.ApiError):
        VenueClient("tok", session=session).fetch_fields("2026-12-21")


def test_submit_success_sends_encrypted_body() -> None:
    session = _FakeSession(
        lambda *_: _FakeResp(200, _encrypted_body({"orderId": "ok"}), text="encrypted")
    )
    field = Field("100026001004001", "1号场", 0)
    result = VenueClient("tok", session=session).submit(
        "2026-12-21", get_half_hour_slots("20:00", "21:00"), field, 25
    )

    assert result.status is BookingStatus.SUCCESS
    call = session.calls[0]
    assert call["url"].endswith("/submitPay")
    assert set(call["json"]) == {"data"}  # 业务数据已加密
    assert "enkey" in (call["headers"] or {})  # 带 AES 密钥请求头


def test_submit_already_booked_and_failed() -> None:
    booked = _FakeSession(lambda *_: _FakeResp(200, text="该时段已被预定"))
    result = VenueClient("tok", session=booked).submit(
        "2026-12-21", get_half_hour_slots("20:00", "20:30"), Field("1", "1号场", 0), 0
    )
    assert result.status is BookingStatus.ALREADY_BOOKED

    failed = _FakeSession(lambda *_: _FakeResp(500, text="boom"))
    result = VenueClient("tok", session=failed).submit(
        "2026-12-21", get_half_hour_slots("20:00", "20:30"), Field("1", "1号场", 0), 0
    )
    assert result.status is BookingStatus.FAILED
