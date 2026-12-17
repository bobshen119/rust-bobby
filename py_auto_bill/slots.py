"""时间与随机串相关工具：半小时时段切分、随机串生成、等待到指定时刻。"""

from __future__ import annotations

import random
import time
from collections.abc import Callable
from datetime import datetime, timedelta
from typing import TypedDict

# 去掉易混淆字符（I/L/O/U/V、g/l/o/q/u/v/1/0/9 等）的字符集
_RANDOM_CHARSET = "ABCDEFGHJKMNPQRSTWXYZabcdefhijkmnprstwxyz2345678"
_SLOT_MINUTES = 30
_BASE_HOUR = 7


class TimeSlot(TypedDict):
    """半小时时段。"""

    startTime: str
    endTime: str
    rowsIndex: int


def generate_random_string(length: int = 32) -> str:
    """生成指定长度的随机字符串（用作 AES 密钥 / traceId）。

    Args:
        length: 字符串长度，AES 密钥须为 16/24/32。

    Returns:
        随机字符串。
    """
    return "".join(random.choice(_RANDOM_CHARSET) for _ in range(length))


def get_half_hour_slots(
    start_time: str, end_time: str, base_hour: int = _BASE_HOUR
) -> list[TimeSlot]:
    """把 ``[start_time, end_time)`` 切分成半小时时段，并计算每段行索引。

    行索引 = 该时段开始时间距 ``base_hour:00`` 的半小时数，对应页面表格的行号。

    Args:
        start_time: 开始时间，格式 ``HH:MM``。
        end_time: 结束时间，格式 ``HH:MM``。
        base_hour: 场地表格第一行对应的整点小时。

    Returns:
        时段列表；开始时间不早于结束时间时返回空列表。

    Raises:
        ValueError: 时间格式错误。
    """
    start = datetime.strptime(start_time, "%H:%M")
    end = datetime.strptime(end_time, "%H:%M")
    base = datetime.strptime(f"{base_hour:02d}:00", "%H:%M")

    slots: list[TimeSlot] = []
    current = start
    while current < end:
        next_time = min(current + timedelta(minutes=_SLOT_MINUTES), end)
        minutes = int((current - base).total_seconds() // 60)
        slots.append(
            {
                "startTime": current.strftime("%H:%M"),
                "endTime": next_time.strftime("%H:%M"),
                "rowsIndex": minutes // _SLOT_MINUTES,
            }
        )
        current = next_time
    return slots


def wait_until(
    target_time: str,
    *,
    now_func: Callable[[], datetime] = datetime.now,
    sleep_func: Callable[[float], None] = time.sleep,
) -> None:
    """阻塞等待到今天（已过则为明天）的指定时刻。

    Args:
        target_time: 目标时间，格式 ``HH:MM:SS``。
        now_func: 获取当前时间的函数，便于测试注入。
        sleep_func: 睡眠函数，便于测试注入。

    Raises:
        ValueError: 时间格式错误。
    """
    hour, minute, second = (int(part) for part in target_time.split(":"))
    now = now_func()
    target = datetime(now.year, now.month, now.day, hour, minute, second)
    if target < now:
        target += timedelta(days=1)

    print(f"当前时间: {now:%H:%M:%S}")
    print(f"等待直到: {target:%Y-%m-%d %H:%M:%S}")

    while True:
        remaining = (target - now_func()).total_seconds()
        if remaining <= 0:
            break
        # 远离目标时每分钟醒一次并打印；临近目标时用更小精度逼近
        sleep_seconds = min(60.0, max(0.01, remaining))
        if sleep_seconds >= 1:
            print(f"剩余等待时间: {remaining:.1f} 秒 ({remaining / 60:.2f} 分钟)")
        sleep_func(sleep_seconds)
    print("已到达指定时间，开始执行任务...")
