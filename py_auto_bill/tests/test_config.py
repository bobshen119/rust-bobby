"""config 模块单元测试。"""

from __future__ import annotations

from pathlib import Path

import pytest
import yaml

from config import load_config

CONFIG_PATH = Path(__file__).resolve().parent.parent / "config.yaml"


def test_load_project_config_defaults() -> None:
    config = load_config(CONFIG_PATH)

    assert config.base_url == "https://api3.dongxinwl.cn/api-app/book/field"
    assert config.st_id == "100026001004"
    assert config.rounds == 100
    assert config.interval_min == 0.2 and config.interval_max == 0.4
    assert config.run_at == "11:59:55"
    assert config.days_ahead == 3
    assert (config.start_time, config.end_time) == ("20:00", "22:00")
    assert config.fields == (
        "硬地场1",
        "硬地场2",
        "硬地场3",
        "硬地场4",
        "硬地场5",
        "硬地场6",
        "硬地场7",
    )
    assert config.price == 30


def _write(tmp_path: Path, data: dict) -> Path:
    target = tmp_path / "config.yaml"
    target.write_text(yaml.safe_dump(data), encoding="utf-8")
    return target


def _base() -> dict:
    return {
        "base_url": "https://api3.dongxinwl.cn/api-app/book/field",
        "st_id": "100026001004",
        "project_id": "1",
    }


def test_load_config_invalid_interval_raises(tmp_path: Path) -> None:
    data = _base() | {"interval_min": 0.8, "interval_max": 0.2}
    with pytest.raises(ValueError):
        load_config(_write(tmp_path, data))


def test_load_config_rounds_must_be_positive(tmp_path: Path) -> None:
    data = _base() | {"rounds": 0}
    with pytest.raises(ValueError):
        load_config(_write(tmp_path, data))


def test_load_config_empty_fields_raises(tmp_path: Path) -> None:
    data = _base() | {"fields": []}
    with pytest.raises(ValueError):
        load_config(_write(tmp_path, data))
