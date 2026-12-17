"""slots 模块单元测试。"""

from __future__ import annotations

from datetime import datetime, timedelta

from slots import generate_random_string, get_half_hour_slots, wait_until


def test_random_string_charset_and_length() -> None:
    value = generate_random_string(32)
    assert len(value) == 32
    assert set(value) <= set("ABCDEFGHJKMNPQRSTWXYZabcdefhijkmnprstwxyz2345678")


def test_half_hour_slots_with_row_index() -> None:
    assert get_half_hour_slots("16:00", "17:00") == [
        {"startTime": "16:00", "endTime": "16:30", "rowsIndex": 18},
        {"startTime": "16:30", "endTime": "17:00", "rowsIndex": 19},
    ]


def test_half_hour_slots_evening_window_row_index() -> None:
    slots = get_half_hour_slots("20:00", "22:00")
    assert [s["rowsIndex"] for s in slots] == [26, 27, 28, 29]
    assert slots[0]["startTime"] == "20:00"
    assert slots[-1]["endTime"] == "22:00"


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
