//! 读取 `py_auto_bill/config.yaml`。
//!
//! 「自动抢单」页（[`crate::auto::AutoTab`]）的默认参数与场地列表都来自这份配置，
//! 保证图形界面的默认值与 Python 版脚本完全一致。

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::Deserialize;

/// 默认场地号，与 `py_auto_bill/config.py` 的 `_DEFAULT_FIELDS` 一致。
pub const DEFAULT_FIELDS: [&str; 7] =
    ["硬地场1", "硬地场2", "硬地场3", "硬地场4", "硬地场5", "硬地场6", "硬地场7"];

/// `py_auto_bill` 的运行参数。
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(default)]
pub struct PyConfig {
    pub base_url: String,
    /// 场馆 id（Python 版叫 `st_id`）。
    pub st_id: String,
    pub project_id: String,
    /// authorization 请求头；界面启动时预填，可在界面中修改。
    pub token: String,
    pub rounds: u32,
    pub interval_min: f64,
    pub interval_max: f64,
    /// 下单时刻 `HH:MM:SS`。
    pub run_at: String,
    /// 下单日期 = 运行当天 + `days_ahead` 天。
    pub days_ahead: i64,
    pub start_time: String,
    pub end_time: String,
    /// 下单场地，按 `/list` 的 `fieldName` 或 `fieldId` 完全匹配。
    pub fields: Vec<String>,
    /// 时段无有效价时的兜底半小时单价（元）。
    pub price: i64,
}

impl Default for PyConfig {
    fn default() -> Self {
        Self {
            base_url: "https://api3.dongxinwl.cn/api-app/book/field".into(),
            st_id: "100026001004".into(),
            project_id: "1".into(),
            token: String::new(),
            rounds: 100,
            interval_min: 0.1,
            interval_max: 0.1,
            run_at: "11:59:55".into(),
            days_ahead: 3,
            start_time: "20:00".into(),
            end_time: "22:00".into(),
            fields: DEFAULT_FIELDS.iter().map(|s| (*s).to_string()).collect(),
            price: 30,
        }
    }
}

impl PyConfig {
    /// 从 YAML 文本解析，缺失字段使用默认值；`fields` 为空时回退默认场地。
    pub fn from_yaml(text: &str) -> Result<Self> {
        let mut config: Self =
            serde_yaml::from_str(text).context("py_auto_bill/config.yaml 格式错误")?;
        config.base_url = config.base_url.trim_end_matches('/').to_string();
        if config.fields.is_empty() {
            config.fields = Self::default().fields;
        }
        Ok(config)
    }

    /// 从文件加载。
    pub fn load(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("无法读取配置文件 {}", path.display()))?;
        Self::from_yaml(&text)
    }

    /// 查找 `py_auto_bill/config.yaml`：当前目录、其父目录、可执行文件所在目录及其上层
    /// 若干级（覆盖 `cargo run` 与直接双击可执行文件两种情况）。
    /// 都找不到时返回默认配置和 `None`。
    pub fn discover() -> Result<(Self, Option<PathBuf>)> {
        for root in candidate_roots() {
            let path = root.join("py_auto_bill").join("config.yaml");
            if path.is_file() {
                return Ok((Self::load(&path)?, Some(path)));
            }
        }
        Ok((Self::default(), None))
    }
}

/// 候选查找目录，按优先级排列且去重。
fn candidate_roots() -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    let mut push = |path: PathBuf| {
        if !roots.contains(&path) {
            roots.push(path);
        }
    };
    if let Ok(cwd) = std::env::current_dir() {
        push(cwd.clone());
        if let Some(parent) = cwd.parent() {
            push(parent.to_path_buf());
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        let mut dir = exe.parent().map(Path::to_path_buf);
        for _ in 0..4 {
            let Some(current) = dir else { break };
            push(current.clone());
            dir = current.parent().map(Path::to_path_buf);
        }
    }
    roots
}

#[cfg(test)]
mod tests {
    use super::*;

    fn default_fields() -> Vec<String> {
        DEFAULT_FIELDS.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn 仓库自带配置可解析() {
        // 这份配置会被日常调整（场地数量、价格等），这里只校验能解析、关键字段可用。
        let config = PyConfig::from_yaml(include_str!("../../py_auto_bill/config.yaml")).unwrap();
        assert!(config.base_url.starts_with("http"));
        assert!(!config.st_id.trim().is_empty());
        assert!(!config.project_id.trim().is_empty());
        assert!(config.rounds > 0);
        assert!(config.interval_min <= config.interval_max);
        assert!(!config.fields.is_empty());
        assert!(config.fields.iter().all(|f| !f.trim().is_empty()));
    }

    #[test]
    fn 缺省字段使用默认值() {
        let config = PyConfig::from_yaml("{}").unwrap();
        assert_eq!(config.rounds, 100);
        assert_eq!(config.interval_min, 0.1);
        assert_eq!(config.price, 30);
        assert_eq!(config.run_at, "11:59:55");
        assert_eq!(config.fields, default_fields());
    }

    #[test]
    fn 结尾斜杠被去掉() {
        let config = PyConfig::from_yaml("base_url: \"https://a/b/\"\n").unwrap();
        assert_eq!(config.base_url, "https://a/b");
    }

    #[test]
    fn 空场地回退默认() {
        let config = PyConfig::from_yaml("fields: []\n").unwrap();
        assert_eq!(config.fields, default_fields());
    }
}
