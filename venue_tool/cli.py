"""命令行入口：到点并发抢订场馆。

用法::

    python -m venue_tool                 # 交互式输入
    python -m venue_tool --token ... --start 16:00 --end 17:00 --place 硬地场5 --price 25
"""

from __future__ import annotations

import argparse
import random
import threading
import time
from dataclasses import replace
from datetime import datetime, timedelta

from .client import BookingStatus, Field, VenueClient
from .slots import TimeSlot, get_half_hour_slots, wait_until

DEFAULT_DAYS_AHEAD = 3
DEFAULT_RUN_AT = "12:00:00"
DEFAULT_ROUNDS = 100
START_INTERVAL_SECONDS = 2.0


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    """解析命令行参数；缺失的必填项稍后交互式询问。"""
    parser = argparse.ArgumentParser(description="场馆预订抢单工具")
    parser.add_argument("--token", help="抓包得到的 authorization 请求头")
    parser.add_argument("--start", help="开始时间，如 16:00（英文冒号）")
    parser.add_argument("--end", help="结束时间，如 17:00")
    parser.add_argument("--place", help="场地名称关键字，多个用 | 分隔，如 硬地场5|硬地场3")
    parser.add_argument("--price", type=int, help="场地半小时价格，如 0、25、30")
    parser.add_argument(
        "--days-ahead", type=int, default=DEFAULT_DAYS_AHEAD, help="预订几天后的场地（默认 3）"
    )
    parser.add_argument("--run-at", default=DEFAULT_RUN_AT, help="开抢时刻 HH:MM:SS（默认 12:00:00）")
    parser.add_argument("--rounds", type=int, default=DEFAULT_ROUNDS, help="最多重试轮数（默认 100）")
    return parser.parse_args(argv)


def match_fields(fields: list[Field], place_keywords: str, price: int) -> list[Field]:
    """按名称关键字筛选场地并设置价格。

    原程序使用 ``名称 in 输入串`` 判断，因此输入 ``硬地场5|硬地场3`` 会命中名称恰为
    ``硬地场5`` 或 ``硬地场3`` 的场地。此处保持该语义。

    Args:
        fields: 全部场地。
        place_keywords: 用户输入的场地名称串。
        price: 半小时价格。

    Returns:
        匹配到的场地（已设置价格）。
    """
    return [replace(f, price=price) for f in fields if f.field_name in place_keywords]


def run_booking(
    client: VenueClient,
    date: str,
    slots: list[TimeSlot],
    fields: list[Field],
    rounds: int,
    interval: float = START_INTERVAL_SECONDS,
) -> bool:
    """并发循环下单，直到成功或轮数用尽。

    每个场地每轮开一个守护线程，线程之间间隔 ``interval`` 秒；任一线程成功即结束。

    Returns:
        是否至少有一次成功。
    """
    success = threading.Event()

    def worker(field: Field, column: int) -> None:
        result = client.submit(date, slots, field, column)
        match result.status:
            case BookingStatus.SUCCESS:
                print("预定成功", result.detail)
                success.set()
            case BookingStatus.ALREADY_BOOKED:
                print(result.detail)
            case BookingStatus.FAILED:
                print("请求出错:", result.detail)

    for _ in range(rounds):
        for column, field in enumerate(fields):
            threading.Thread(target=worker, args=(field, column), daemon=True).start()
            time.sleep(interval)
            if success.is_set():
                return True
    return success.is_set()


def _ask(value: str | None, prompt: str) -> str:
    return value if value else input(prompt).strip()


def main(argv: list[str] | None = None) -> int:
    """程序入口，返回进程退出码。"""
    args = parse_args(argv)
    token = _ask(args.token, "请输入authorization: ")
    start = _ask(args.start, "请输入开始时间(例如: 16:00 注意是英文冒号): ")
    end = _ask(args.end, "请输入结束时间(例如 17:00): ")
    place = _ask(args.place, "请输入场地名称(例如: 硬地场5|硬地场3): ")
    price = args.price if args.price is not None else int(
        input("请输入场地半小时价格(例如： 0或25或30): ")
    )

    date = str((datetime.today() + timedelta(days=args.days_ahead)).date())
    slots = get_half_hour_slots(start, end)
    if not slots:
        print("开始时间必须早于结束时间")
        return 1

    client = VenueClient(token)
    try:
        all_fields = client.fetch_fields(date)
    except Exception as exc:  # noqa: BLE001 - 顶层边界，统一提示后退出
        print(exc)
        return 1

    fields = match_fields(all_fields, place, price)
    if not fields:
        print("没有匹配的场地:", place)
        return 1
    random.shuffle(fields)
    print(fields)
    print(f"价格:{price}")

    wait_until(args.run_at)
    ok = run_booking(client, date, slots, fields, args.rounds)
    return 0 if ok else 2


if __name__ == "__main__":
    raise SystemExit(main())
