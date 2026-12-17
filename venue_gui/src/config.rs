//! 配置加载：读取 `config.yaml`。

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::Deserialize;

/// 预订默认值。
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(default)]
pub struct BookingConfig {
    pub days_ahead: i64,
    pub run_at: String,
    pub rounds: u32,
    pub interval_seconds: f64,
    pub start_time: String,
    pub end_time: String,
    pub price: i64,
    pub base_hour: u32,
    /// 定场表格的时间轴起点（HH:MM），应为整点或半点。
    pub business_start: String,
    /// 定场表格的时间轴终点（HH:MM，不含）。
    pub business_end: String,
}

impl Default for BookingConfig {
    fn default() -> Self {
        Self {
            days_ahead: 3,
            run_at: String::new(),
            rounds: 100,
            interval_seconds: 0.5,
            start_time: "16:00".into(),
            end_time: "17:00".into(),
            price: 0,
            base_hour: 7,
            business_start: "07:00".into(),
            business_end: "22:00".into(),
        }
    }
}

/// 应用配置。
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(default)]
pub struct Config {
    pub base_url: String,
    pub store_id: String,
    pub project_id: String,
    pub pay_id: String,
    pub request_timeout_seconds: u64,
    pub booking: BookingConfig,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            base_url: "https://api3.dongxinwl.cn/api-app/book/field".into(),
            store_id: "100026001004".into(),
            project_id: "1".into(),
            pay_id: "4".into(),
            request_timeout_seconds: 10,
            booking: BookingConfig::default(),
        }
    }
}

impl Config {
    /// 从 YAML 文本解析配置，缺失字段使用默认值。
    pub fn from_yaml(text: &str) -> Result<Self> {
        serde_yaml::from_str(text).context("config.yaml 格式错误")
    }

    /// 从文件加载。
    pub fn load(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("无法读取配置文件 {}", path.display()))?;
        Self::from_yaml(&text)
    }

    /// 按顺序查找 `config.yaml`：当前目录、可执行文件所在目录。
    /// 都找不到时返回默认配置和 `None`。
    pub fn discover() -> Result<(Self, Option<PathBuf>)> {
        let mut candidates = vec![PathBuf::from("config.yaml")];
        if let Ok(exe) = std::env::current_exe()
            && let Some(dir) = exe.parent()
        {
            candidates.push(dir.join("config.yaml"));
        }
        for path in candidates {
            if path.is_file() {
                return Ok((Self::load(&path)?, Some(path)));
            }
        }
        Ok((Self::default(), None))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 空文件使用默认值() {
        let cfg = Config::from_yaml("{}").unwrap();
        assert_eq!(cfg.store_id, "100026001004");
        assert_eq!(cfg.booking.rounds, 100);
    }

    #[test]
    fn 部分字段覆盖默认值() {
        let cfg = Config::from_yaml("store_id: \"999\"\nbooking:\n  price: 25\n").unwrap();
        assert_eq!(cfg.store_id, "999");
        assert_eq!(cfg.booking.price, 25);
        assert_eq!(cfg.booking.run_at, "");
    }

    #[test]
    fn 仓库自带配置可解析() {
        let cfg = Config::from_yaml(include_str!("../config.yaml")).unwrap();
        assert_eq!(cfg.store_id, "100026001004");
        assert_eq!(cfg.pay_id, "4");
        assert_eq!(cfg.booking.days_ahead, 3);
        assert_eq!(cfg.booking.business_start, "07:00");
        assert_eq!(cfg.booking.business_end, "22:00");
    }

    #[test]
    fn 营业时间可覆盖() {
        let cfg = Config::from_yaml("booking:\n  business_start: \"08:00\"\n  business_end: \"21:30\"\n").unwrap();
        assert_eq!(cfg.booking.business_start, "08:00");
        assert_eq!(cfg.booking.business_end, "21:30");
    }

    #[test]
    fn 非法类型报错() {
        assert!(Config::from_yaml("request_timeout_seconds: abc").is_err());
    }
}
