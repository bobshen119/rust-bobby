"""场馆预订接口客户端（api3.dongxinwl.cn）。"""

from __future__ import annotations

import base64
import json
import uuid
from dataclasses import dataclass
from enum import Enum
from typing import Any

import requests

from . import crypto
from .slots import TimeSlot, generate_random_string

BASE_URL = "https://api3.dongxinwl.cn/api-app/book/field"
STORE_ID = "100026001004"
PROJECT_ID = "1"
PAY_ID_CASH = "4"
REQUEST_TIMEOUT = 10

# 服务端 RSA 公钥（加密 AES 密钥）与客户端 RSA 私钥（解密响应中的 AES 密钥），均来自原程序。
PUBLIC_KEY = (
    "MIGfMA0GCSqGSIb3DQEBAQUAA4GNADCBiQKBgQCoWvVlSpiVZK3QCU8symtVeBRWE8YOjw006Xgi3qYIGC0U"
    "GgUKOoZb9fs9SsF4xcDTwQcos0/HUI0iGq1u9xG2HDsKvJeVhZUwMNkJF8wngsExly1K1aLp3i4Zx0YunFuz"
    "SxVu4uHR6+PTjgOLX0pdhKGdiQeWe+aFgQkdBNP8LQIDAQAB"
)
PRIVATE_KEY = (
    "MIICdwIBADANBgkqhkiG9w0BAQEFAASCAmEwggJdAgEAAoGBANgzjkc6JtaA2DxiamsWKGH7YECTo+7FI3kB"
    "vWe46hzTCRsDLLVpif6MPtZy19EkfubEeqO5GQ7QEtfdHbwPjQNfujrwbtHomcuVqTmm4rdr5yE9wARsX017"
    "nKbvielddGgqyJhfVYUyTnW2MpAWIux1faid1geGNjc3oZVLs5zTAgMBAAECgYEAtuU+WnEOQ+3xf3u+DONM"
    "vD7cWSTMzIPHE2nuYd1jZ4j7rfdMjhc/HrBjxCSZABtAo1XZbcF7OjW5ixVKPzpkjcTcxJXQxxzoFw3nbScJ"
    "0s2/8D6UFmRrpKTPq0+bbMRhfIA/MIjNmU+nro/84D4RiUDGFbyIJLhMz/EWcUTicLECQQDzPhpoVMT2/X6d"
    "afRq5mfTpg0KHecUE6ckTCMZ29OUKruV63cGgv3W48Qo6tm1GoveCewzB4/nc4VKXAwFOperAkEA44piSE8c"
    "X1TGgxuO6yfu8ViKYn/jwxbhZHfoD7NNGbgfBfw5xOGI//BoICXJUzHtzHDzBDzx5jkz3UZWiVTHeQJAVnTW"
    "cgrfT2LepBjK9Uwbz1CQBe6G+c3adL5TI5fM5jciIbFlxvy8OKsQR/Lhmstqt2sTdzfS4FNhJwL8isc+rQJB"
    "AJPBX/LulFD/XuzyL0taohnM0ggGXiNoLzKrfmD7oLxryJF9aRIFFo6EUUlW4DYK/Q0950DARqCmUpyEuVry"
    "V5kCQGAZHQwVsJVMrK46Z7KKkGT3EM6IPFHi2Ghi2vFVpSzoZUsWxFlRK3/Tqqh0UREbVzZWaHVdOW+OKRyd"
    "QedybSA="
)

_USER_AGENT = (
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) "
    "Chrome/132.0.0.0 Safari/537.36 NetType/WIFI MicroMessenger/7.0.20.1781(0x6700143B) "
    "WindowsWechat(0x63090a13) UnifiedPCWindowsWechat(0xf254160e) XWEB/18055 Flue"
)


class ApiError(RuntimeError):
    """接口返回非 200 或响应无法解析。"""


class BookingStatus(Enum):
    """一次下单请求的结果。"""

    SUCCESS = "success"
    ALREADY_BOOKED = "already_booked"
    FAILED = "failed"


@dataclass(frozen=True)
class Field:
    """一块场地及其半小时价格。"""

    field_id: str
    field_name: str
    price: int


@dataclass(frozen=True)
class BookingResult:
    """下单结果。"""

    status: BookingStatus
    detail: str


def build_headers(token: str) -> dict[str, str]:
    """构造公共请求头。

    Args:
        token: 抓包得到的 Authorization 值（含或不含 ``Bearer `` 前缀均按原样发送）。

    Returns:
        请求头字典。
    """
    return {
        "authorization": token,
        "user-agent": _USER_AGENT,
        "accept": "application/json, text/plain, */*",
        "content-type": "application/json",
        "origin": "https://mp-sport.dongxinwl.cn",
        "sec-fetch-site": "same-site",
        "sec-fetch-mode": "cors",
        "sec-fetch-dest": "empty",
        "referer": "https://mp-sport.dongxinwl.cn/",
        "accept-encoding": "gzip, deflate, br",
        "accept-language": "zh-CN,zh;q=0.9",
        "priority": "u=1, i",
    }


def _decrypt_response(body: dict[str, Any]) -> Any:
    """解密响应体：RSA 解出 AES 密钥，再 AES 解出业务 JSON。"""
    aes_key = crypto.rsa_decrypt(body["enKey"], PRIVATE_KEY)
    return json.loads(crypto.aes_decrypt_ecb(body["enData"], aes_key))


def build_book_list(
    slots: list[TimeSlot], field: Field, columns_index: int, batch_id: str
) -> list[dict[str, Any]]:
    """把时段列表转换成接口要求的 ``bookList``。

    Args:
        slots: 半小时时段。
        field: 目标场地。
        columns_index: 场地在页面中的列索引。
        batch_id: 本次下单批次号。

    Returns:
        ``bookList`` 条目列表。
    """
    items: list[dict[str, Any]] = []
    for slot in slots:
        raw_uuid = f"{field.field_id}_{slot['startTime']}_{slot['endTime']}"
        items.append(
            {
                "rowspan": 1,
                "startTime": slot["startTime"],
                "endTime": slot["endTime"],
                "price": str(field.price),
                "fieldStatus": 1,
                "uuid": base64.b64encode(raw_uuid.encode()).decode(),
                "fieldId": field.field_id,
                "fieldName": field.field_name,
                "selected": False,
                "rowsIndex": slot["rowsIndex"],
                "columnsIndex": columns_index,
                "batchId": batch_id,
            }
        )
    return items


def build_order_payload(
    date: str, book_list: list[dict[str, Any]], total_price: int
) -> dict[str, Any]:
    """构造下单业务数据（加密前）。

    总价为 0 时走免支付分支，否则走现金支付分支。

    Args:
        date: 预订日期 ``YYYY-MM-DD``。
        book_list: :func:`build_book_list` 的结果。
        total_price: 总价。

    Returns:
        业务数据字典。
    """
    payload: dict[str, Any] = {
        "stId": STORE_ID,
        "projectId": PROJECT_ID,
        "bookDate": date,
        "bookList": book_list,
    }
    if total_price != 0:
        payload.update(
            traceId=generate_random_string(),
            originalAmount=total_price,
            roleDiscountAmount=0,
            cardDiscountAmount=0,
            couponDiscountAmount=0,
            totalAmount=total_price,
            needCash=total_price,
            cardList=[],
            cash={"payid": PAY_ID_CASH, "amount": total_price},
        )
    else:
        payload.update(
            originalAmount=0,
            roleDiscountAmount=0,
            cardDiscountAmount=0,
            couponDiscountAmount=0,
            totalAmount=0,
            needCash=0,
            cardList=[],
        )
    return payload


class VenueClient:
    """场馆预订客户端，线程安全（每次请求使用独立的请求头副本）。"""

    def __init__(self, token: str, session: requests.Session | None = None) -> None:
        self._session = session or requests.Session()
        self._session.headers.update(build_headers(token))

    def fetch_fields(self, date: str) -> list[Field]:
        """查询指定日期的场地列表。

        Args:
            date: 日期 ``YYYY-MM-DD``。

        Returns:
            场地列表（价格暂为 0，由调用方设置）。

        Raises:
            ApiError: 接口返回非 200，或响应缺少加密字段。
        """
        resp = self._session.post(
            f"{BASE_URL}/list",
            json={"stId": STORE_ID, "scheduleDate": date, "projectId": PROJECT_ID},
            timeout=REQUEST_TIMEOUT,
        )
        if resp.status_code != 200:
            raise ApiError(f"参数错误 {resp.text}")
        try:
            data = _decrypt_response(resp.json())
        except (KeyError, ValueError) as exc:
            raise ApiError(f"响应解析失败: {resp.text}") from exc
        return [
            Field(str(item["fieldId"]), str(item["fieldName"]), 0)
            for item in data["fieldList"]
        ]

    def submit(
        self,
        date: str,
        slots: list[TimeSlot],
        field: Field,
        columns_index: int,
    ) -> BookingResult:
        """对单个场地提交订单。

        Args:
            date: 预订日期。
            slots: 要预订的半小时时段。
            field: 目标场地（含半小时价格）。
            columns_index: 场地列索引。

        Returns:
            下单结果；网络异常或解析失败时返回 FAILED。
        """
        aes_key = generate_random_string()
        headers = {"enkey": crypto.rsa_encrypt(aes_key, PUBLIC_KEY)}
        book_list = build_book_list(slots, field, columns_index, str(uuid.uuid4()))
        payload = build_order_payload(date, book_list, field.price * len(slots))
        body = {
            "data": crypto.aes_encrypt_ecb(
                json.dumps(payload, separators=(",", ":")), aes_key
            )
        }

        try:
            resp = self._session.post(
                f"{BASE_URL}/submitPay",
                json=body,
                headers=headers,
                timeout=REQUEST_TIMEOUT,
            )
        except requests.RequestException as exc:
            return BookingResult(BookingStatus.FAILED, f"网络错误: {exc}")

        if resp.status_code != 200:
            return BookingResult(BookingStatus.FAILED, resp.text)
        if "已被预定" in resp.text:
            return BookingResult(BookingStatus.ALREADY_BOOKED, resp.text)
        try:
            result = _decrypt_response(resp.json())
        except (KeyError, ValueError):
            return BookingResult(BookingStatus.FAILED, resp.text)
        return BookingResult(BookingStatus.SUCCESS, json.dumps(result, ensure_ascii=False))
