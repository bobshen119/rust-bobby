"""抢单流程（match_fields / run_booking）单元测试。"""

from __future__ import annotations

import time

from client import BookingResult, BookingStatus, Field
from config import AppConfig
from main import match_fields, run_booking
from slots import get_half_hour_slots


def _config(**overrides) -> AppConfig:
    base = dict(
        base_url="https://example.test/api-app/book/field",
        st_id="100026001004",
        project_id="1",
        token="t",
        rounds=3,
        interval_min=0.05,
        interval_max=0.05,
        run_at="11:59:55",
        days_ahead=3,
        start_time="20:00",
        end_time="22:00",
        fields=("1号场", "2号场"),
        price=0,
    )
    base.update(overrides)
    return AppConfig(**base)


class _FakeClient:
    """始终返回固定下单结果的假客户端。"""

    def __init__(self, status: BookingStatus) -> None:
        self._status = status
        self.calls = 0

    def submit(self, date, slots, field, price) -> BookingResult:
        self.calls += 1
        return BookingResult(self._status, "detail")


def test_match_fields_by_name_and_id() -> None:
    fields = [
        Field("100026001004001", "1号场", 0),
        Field("100026001004002", "2号场", 1),
        Field("100026001004008", "8号场", 2),
        Field("100026001004003", "三号球场", 3),
    ]
    matched = match_fields(fields, ("1号场", "2号场", "100026001004003"))
    assert [f.field_name for f in matched] == ["1号场", "2号场", "三号球场"]


def test_match_fields_accepts_bare_number() -> None:
    fields = [Field("x", "1号场", 0), Field("y", "2号场", 1)]
    assert [f.field_name for f in match_fields(fields, ("1",))] == ["1号场"]


def test_run_booking_stops_on_success() -> None:
    config = _config(rounds=5)
    fake = _FakeClient(BookingStatus.SUCCESS)
    ok = run_booking(
        fake,
        "2026-12-21",
        get_half_hour_slots("20:00", "22:00"),
        [Field("1", "1号场", 0)],
        config,
        sleep_func=time.sleep,
    )
    assert ok is True


def test_run_booking_returns_false_when_all_fail() -> None:
    config = _config(rounds=3)
    fake = _FakeClient(BookingStatus.FAILED)
    ok = run_booking(
        fake,
        "2026-12-21",
        get_half_hour_slots("20:00", "22:00"),
        [Field("1", "1号场", 0), Field("2", "2号场", 1)],
        config,
        sleep_func=lambda _seconds: None,
    )
    assert ok is False
