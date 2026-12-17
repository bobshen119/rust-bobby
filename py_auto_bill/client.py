"""场馆预订接口客户端（api3.dongxinwl.cn）。

对外提供两个接口：

* ``POST /list``：查询指定日期的场地列表（请求明文、响应加密）。
* ``POST /submitPay``：提交订单（请求业务数据 AES 加密、响应加密）。
"""

from __future__ import annotations

import base64
import json
import uuid
from dataclasses import dataclass, field
from enum import Enum
from typing import Any, Mapping

import requests

import crypto
from slots import TimeSlot, generate_random_string

DEFAULT_BASE_URL = "https://api3.dongxinwl.cn/api-app/book/field"
DEFAULT_ST_ID = "100026001004"
DEFAULT_PROJECT_ID = "1"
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
    """接口返回异常或响应无法解析。"""


class BookingStatus(Enum):
    """一次下单请求的结果。"""

    SUCCESS = "success"
    ALREADY_BOOKED = "already_booked"
    FAILED = "failed"


@dataclass(frozen=True)
class Field:
    """一块场地及其可订时段价格。

    Attributes:
        field_id: 场地 id。
        field_name: 场地名称，如 ``1号场``。
        columns_index: 该场地在 ``/list`` 返回列表中的下标（0 起）。
        prices: ``(startTime, endTime) -> 半小时单价``，来自 ``/list`` 的 ``timeList``。
    """

    field_id: str
    field_name: str
    columns_index: int
    prices: Mapping[tuple[str, str], int] = field(default_factory=dict)

    def half_hour_price(self, start_time: str, end_time: str, fallback: int) -> int:
        """返回该时段的半小时单价；无有效价时回退 ``fallback``。

        Args:
            start_time: 时段开始时间 ``HH:MM``。
            end_time: 时段结束时间 ``HH:MM``。
            fallback: 兜底单价（来自 config.yaml）。

        Returns:
            半小时单价（元）。
        """
        price = self.prices.get((start_time, end_time), 0)
        return price if price else fallback


@dataclass(frozen=True)
class BookingResult:
    """下单结果。"""

    status: BookingStatus
    detail: str


def build_headers(token: str) -> dict[str, str]:
    """构造公共请求头。

    Args:
        token: 抓包得到的 authorization 值（含或不含 ``Bearer `` 前缀均按原样发送）。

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


def _decrypt_response(body: Mapping[str, Any]) -> Any:
    """解密响应体：RSA 解出 AES 密钥，再 AES 解出业务 JSON。"""
    aes_key = crypto.rsa_decrypt(str(body["enKey"]), PRIVATE_KEY)
    return json.loads(crypto.aes_decrypt_ecb(str(body["enData"]), aes_key))


def build_book_list(
    slots: list[TimeSlot],
    field: Field,
    fallback_price: int,
    batch_id: str,
) -> list[dict[str, Any]]:
    """把时段列表转换成接口要求的 ``bookList``。

    Args:
        slots: 半小时时段。
        field: 目标场地。
        fallback_price: 时段无有效价时的兜底半小时单价。
        batch_id: 本次下单批次号，同一次提交内所有时段共用。

    Returns:
        ``bookList`` 条目列表。
    """
    items: list[dict[str, Any]] = []
    for slot in slots:
        price = field.half_hour_price(slot["startTime"], slot["endTime"], fallback_price)
        raw_uuid = f"{field.field_id}_{slot['startTime']}_{slot['endTime']}"
        items.append(
            {
                "rowspan": 1,
                "startTime": slot["startTime"],
                "endTime": slot["endTime"],
                "price": str(price),
                "fieldStatus": 1,
                "uuid": base64.b64encode(raw_uuid.encode()).decode(),
                "fieldId": field.field_id,
                "fieldName": field.field_name,
                "selected": False,
                "rowsIndex": slot["rowsIndex"],
                "columnsIndex": field.columns_index,
                "batchId": batch_id,
            }
        )
    return items


def build_order_payload(
    st_id: str,
    project_id: str,
    date: str,
    book_list: list[dict[str, Any]],
    total_price: int,
) -> dict[str, Any]:
    """构造下单业务数据（AES 加密前）。

    总价为 0 时走免支付分支，否则走现金支付分支。

    Args:
        st_id: 场馆 id。
        project_id: 项目 id。
        date: 预订日期 ``YYYY-MM-DD``。
        book_list: :func:`build_book_list` 的结果。
        total_price: 总价（元）。

    Returns:
        业务数据字典。
    """
    payload: dict[str, Any] = {
        "stId": st_id,
        "projectId": project_id,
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
    """场馆预订客户端（每次请求使用独立的请求头副本，可多线程复用）。"""

    def __init__(
        self,
        token: str,
        base_url: str = DEFAULT_BASE_URL,
        st_id: str = DEFAULT_ST_ID,
        project_id: str = DEFAULT_PROJECT_ID,
        session: requests.Session | None = None,
    ) -> None:
        """初始化客户端。

        Args:
            token: authorization 请求头。
            base_url: 下单接口地址前缀。
            st_id: 场馆 id。
            project_id: 项目 id。
            session: 可注入的 requests 会话（便于测试）。
        """
        self._base_url = base_url.rstrip("/")
        self._st_id = st_id
        self._project_id = project_id
        self._session = session or requests.Session()
        # 直连接口：忽略系统/环境代理，避免部分机器上的本地代理用自签证书导致 TLS 校验失败。
        self._session.trust_env = False
        self._session.headers.update(build_headers(token))

    def fetch_fields(self, date: str) -> list[Field]:
        """查询指定日期的场地列表。

        Args:
            date: 日期 ``YYYY-MM-DD``。

        Returns:
            场地列表（含各自时段价格）。

        Raises:
            ApiError: 接口返回非 200，或响应缺少加密字段。
        """
        resp = self._session.post(
            f"{self._base_url}/list",
            json={"stId": self._st_id, "scheduleDate": date, "projectId": self._project_id},
            timeout=REQUEST_TIMEOUT,
        )
        if resp.status_code != 200:
            raise ApiError(f"获取场地列表失败({resp.status_code}): {resp.text}")
        try:
            data = _decrypt_response(resp.json())
        except (KeyError, ValueError) as exc:
            raise ApiError(f"场地列表响应解析失败: {resp.text}") from exc

        fields: list[Field] = []
        for index, item in enumerate(data["fieldList"]):
            prices: dict[tuple[str, str], int] = {}
            for slot in item.get("timeList") or []:
                try:
                    prices[(str(slot["startTime"]), str(slot["endTime"]))] = int(slot["price"])
                except (KeyError, TypeError, ValueError):
                    continue
            fields.append(
                Field(str(item["fieldId"]), str(item["fieldName"]), index, prices)
            )
        return fields

    def submit(
        self,
        date: str,
        slots: list[TimeSlot],
        field: Field,
        fallback_price: int,
    ) -> BookingResult:
        """对单个场地提交订单。

        Args:
            date: 预订日期 ``YYYY-MM-DD``。
            slots: 要预订的半小时时段。
            field: 目标场地。
            fallback_price: 时段无有效价时的兜底半小时单价。

        Returns:
            下单结果；网络异常或解析失败时返回 ``FAILED``。
        """
        aes_key = generate_random_string()
        headers = {"enkey": crypto.rsa_encrypt(aes_key, PUBLIC_KEY)}
        book_list = build_book_list(slots, field, fallback_price, str(uuid.uuid4()))
        total_price = sum(int(item["price"]) for item in book_list)
        payload = build_order_payload(
            self._st_id, self._project_id, date, book_list, total_price
        )
        body = {
            "data": crypto.aes_encrypt_ecb(
                json.dumps(payload, separators=(",", ":")), aes_key
            )
        }

        try:
            resp = self._session.post(
                f"{self._base_url}/submitPay",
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
        return BookingResult(
            BookingStatus.SUCCESS, json.dumps(result, ensure_ascii=False)
        )
