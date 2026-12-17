"""读取并校验 ``config.yaml``。"""

from __future__ import annotations

from dataclasses import dataclass
from pathlib import Path
from typing import Any

import yaml

DEFAULT_CONFIG_PATH = Path(__file__).with_name("config.yaml")

_DEFAULT_FIELDS = (
    "硬地场1",
    "硬地场2",
    "硬地场3",
    "硬地场4",
    "硬地场5",
    "硬地场6",
    "硬地场7",
)


@dataclass(frozen=True)
class AppConfig:
    """自动下单的全部运行参数。

    Attributes:
        base_url: 下单接口地址前缀。
        st_id: 场馆 id。
        project_id: 项目 id。
        token: authorization 请求头（为空时启动后由用户输入）。
        rounds: 最大轮数。
        interval_min: 每轮每场地之间的最小间隔（秒）。
        interval_max: 每轮每场地之间的最大间隔（秒）。
        run_at: 下单开始时刻 ``HH:MM:SS``。
        days_ahead: 下单日期 = 运行当天 + ``days_ahead`` 天。
        start_time: 下单时段开始 ``HH:MM``。
        end_time: 下单时段结束 ``HH:MM``。
        fields: 下单场地（真实场地号，按 ``/list`` 的 fieldName 或 fieldId 完全匹配）。
        price: 时段无有效价时的兜底半小时单价（元）；0 表示免费分支。
    """

    base_url: str
    st_id: str
    project_id: str
    token: str
    rounds: int
    interval_min: float
    interval_max: float
    run_at: str
    days_ahead: int
    start_time: str
    end_time: str
    fields: tuple[str, ...]
    price: int


def _require_positive(value: Any, name: str) -> int:
    """校验为正整数并返回。"""
    number = int(value)
    if number < 1:
        raise ValueError(f"配置项 {name} 必须 ≥ 1，当前为 {number}")
    return number


def load_config(path: Path | str = DEFAULT_CONFIG_PATH) -> AppConfig:
    """从 YAML 文件加载配置。

    Args:
        path: 配置文件路径。

    Returns:
        解析后的配置对象。

    Raises:
        ValueError: 必填项缺失或取值非法。
    """
    config_path = Path(path)
    with config_path.open("r", encoding="utf-8") as fp:
        raw: dict[str, Any] = yaml.safe_load(fp) or {}

    fields = tuple(str(item) for item in raw.get("fields", _DEFAULT_FIELDS))
    if not fields:
        raise ValueError("配置项 fields 不能为空")

    interval_min = float(raw.get("interval_min", 0.1))
    interval_max = float(raw.get("interval_max", 0.1))
    if interval_min <= 0 or interval_max < interval_min:
        raise ValueError(
            f"下单间隔非法：interval_min={interval_min}, interval_max={interval_max}"
        )

    return AppConfig(
        base_url=str(raw["base_url"]).rstrip("/"),
        st_id=str(raw["st_id"]),
        project_id=str(raw["project_id"]),
        token=str(raw.get("token") or ""),
        rounds=_require_positive(raw.get("rounds", 100), "rounds"),
        interval_min=interval_min,
        interval_max=interval_max,
        run_at=str(raw.get("run_at", "11:59:55")),
        days_ahead=int(raw.get("days_ahead", 3)),
        start_time=str(raw.get("start_time", "20:00")),
        end_time=str(raw.get("end_time", "22:00")),
        fields=fields,
        price=int(raw.get("price", 30)),
    )
