"""自动下单入口：读取 ``config.yaml``，到点并发抢订，成功即停。

用法::

    uv run python main.py
"""

from __future__ import annotations

import random
import threading
import time
from datetime import datetime, timedelta

from client import ApiError, BookingStatus, Field, VenueClient
from config import AppConfig, load_config
from slots import TimeSlot, get_half_hour_slots, wait_until


def match_fields(fields: list[Field], identifiers: tuple[str, ...]) -> list[Field]:
    """按真实场地号筛选场地。

    每一项按 ``fieldName`` 完全匹配，匹配不到再按 ``fieldId`` 完全匹配；
    若某项是纯数字（如 ``"1"``），同时接受 ``"1号场"`` 这种名称写法。

    Args:
        fields: ``/list`` 返回的全部场地。
        identifiers: 目标场地号（名称或 id），如 ``("1号场", "2号场")``。

    Returns:
        匹配到的场地，顺序与 ``fields`` 一致。
    """
    wanted: set[str] = set()
    for ident in identifiers:
        wanted.add(ident)
        if ident.isdigit():
            wanted.add(f"{ident}号场")
    return [item for item in fields if item.field_name in wanted or item.field_id in wanted]


def resolve_token(config_token: str) -> str:
    """返回 token：配置为空时提示用户输入。

    Args:
        config_token: 配置文件里的 token。

    Returns:
        去除首尾空白后的 token。
    """
    if config_token.strip():
        return config_token.strip()
    return input("请输入 authorization(token): ").strip()


def run_booking(
    client: VenueClient,
    date: str,
    slots: list[TimeSlot],
    fields: list[Field],
    config: AppConfig,
    sleep_func=time.sleep,
) -> bool:
    """并发循环下单，直到成功或轮数用尽。

    每轮依次给每个场地开一个守护线程下单，场地之间随机间隔；任一线程成功即结束。

    Args:
        client: 已初始化 token 的客户端。
        date: 下单日期 ``YYYY-MM-DD``。
        slots: 半小时时段。
        fields: 目标场地。
        config: 运行参数。
        sleep_func: 睡眠函数，便于测试注入。

    Returns:
        是否至少成功一次。
    """
    success = threading.Event()

    def worker(field: Field) -> None:
        result = client.submit(date, slots, field, config.price)
        if result.status is BookingStatus.SUCCESS:
            print(f"预定成功 [{field.field_name}] {result.detail}")
            success.set()
        elif result.status is BookingStatus.ALREADY_BOOKED:
            print(f"已被预定 [{field.field_name}] {result.detail}")
        else:
            print(f"请求出错 [{field.field_name}]: {result.detail}")

    for round_index in range(1, config.rounds + 1):
        for field in fields:
            threading.Thread(target=worker, args=(field,), daemon=True).start()
            sleep_func(random.uniform(config.interval_min, config.interval_max))
            if success.is_set():
                return True
        print(f"[第 {round_index}/{config.rounds} 轮] 未成功，继续下一轮")
    return success.is_set()


def main() -> int:
    """程序入口，返回进程退出码（0 成功、1 配置/取场地失败、2 抢单失败）。"""
    config = load_config()
    token = resolve_token(config.token)
    if not token:
        print("未提供 token，退出。")
        return 1

    date = (datetime.now() + timedelta(days=config.days_ahead)).strftime("%Y-%m-%d")
    slots = get_half_hour_slots(config.start_time, config.end_time)
    if not slots:
        print(f"下单时段非法：{config.start_time}-{config.end_time}")
        return 1

    client = VenueClient(token, config.base_url, config.st_id, config.project_id)
    try:
        all_fields = client.fetch_fields(date)
    except ApiError as exc:
        print(exc)
        return 1

    fields = match_fields(all_fields, config.fields)
    if not fields:
        print(f"未匹配到场地：{config.fields}")
        return 1

    print(f"下单日期: {date}")
    print(f"下单时段: {config.start_time}-{config.end_time}（{len(slots)} 个半小时）")
    print(f"下单场地: {', '.join(f.field_name for f in fields)}")
    print(f"最大轮数: {config.rounds}，间隔: {config.interval_min}-{config.interval_max} 秒")

    wait_until(config.run_at)
    if run_booking(client, date, slots, fields, config):
        print("下单成功，程序结束。")
        return 0
    print(f"已完成全部 {config.rounds} 轮，仍未预定成功。")
    return 2


if __name__ == "__main__":
    raise SystemExit(main())
