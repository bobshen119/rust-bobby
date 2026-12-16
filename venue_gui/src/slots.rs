//! 时间相关工具：半小时时段切分、随机串生成。

use anyhow::{Result, anyhow};
use chrono::NaiveTime;
use rand::Rng;

/// 去掉了易混淆字符的字符集（与 Python 版一致）。
const RANDOM_CHARSET: &[u8] = b"ABCDEFGHJKMNPQRSTWXYZabcdefhijkmnprstwxyz2345678";
const SLOT_MINUTES: i64 = 30;

/// 半小时时段。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimeSlot {
    pub start_time: String,
    pub end_time: String,
    pub rows_index: i64,
}

/// 生成指定长度的随机字符串（AES 密钥 / traceId）。
pub fn generate_random_string(length: usize) -> String {
    let mut rng = rand::thread_rng();
    (0..length)
        .map(|_| RANDOM_CHARSET[rng.gen_range(0..RANDOM_CHARSET.len())] as char)
        .collect()
}

fn parse_hhmm(text: &str) -> Result<i64> {
    let time = NaiveTime::parse_from_str(text.trim(), "%H:%M")
        .map_err(|_| anyhow!("时间格式错误：{text}（应为 HH:MM）"))?;
    Ok(i64::from(chrono::Timelike::hour(&time)) * 60 + i64::from(chrono::Timelike::minute(&time)))
}

fn format_minutes(total: i64) -> String {
    format!("{:02}:{:02}", total / 60, total % 60)
}

/// 把 `[start, end)` 切成半小时时段，并计算行索引。
///
/// 行索引 = 时段开始距 `base_hour:00` 的半小时数；最后一段可不足 30 分钟；
/// 开始不早于结束时返回空。
pub fn get_half_hour_slots(start: &str, end: &str, base_hour: u32) -> Result<Vec<TimeSlot>> {
    let start = parse_hhmm(start)?;
    let end = parse_hhmm(end)?;
    let base = i64::from(base_hour) * 60;

    let mut slots = Vec::new();
    let mut current = start;
    while current < end {
        let next = (current + SLOT_MINUTES).min(end);
        slots.push(TimeSlot {
            start_time: format_minutes(current),
            end_time: format_minutes(next),
            rows_index: (current - base).div_euclid(SLOT_MINUTES),
        });
        current = next;
    }
    Ok(slots)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 随机串长度与字符集() {
        let s = generate_random_string(32);
        assert_eq!(s.len(), 32);
        assert!(s.bytes().all(|b| RANDOM_CHARSET.contains(&b)));
        assert_ne!(s, generate_random_string(32));
    }

    #[test]
    fn 一小时切成两段() {
        let slots = get_half_hour_slots("16:00", "17:00", 7).unwrap();
        assert_eq!(slots.len(), 2);
        assert_eq!(slots[0].start_time, "16:00");
        assert_eq!(slots[0].end_time, "16:30");
        assert_eq!(slots[0].rows_index, 18);
        assert_eq!(slots[1].start_time, "16:30");
        assert_eq!(slots[1].end_time, "17:00");
        assert_eq!(slots[1].rows_index, 19);
    }

    #[test]
    fn 最后一段可不足半小时() {
        let slots = get_half_hour_slots("07:00", "07:45", 7).unwrap();
        assert_eq!(slots.len(), 2);
        assert_eq!(slots[1].end_time, "07:45");
        assert_eq!(slots[0].rows_index, 0);
        assert_eq!(slots[1].rows_index, 1);
    }

    #[test]
    fn 开始不早于结束返回空() {
        assert!(get_half_hour_slots("17:00", "17:00", 7).unwrap().is_empty());
        assert!(get_half_hour_slots("18:00", "17:00", 7).unwrap().is_empty());
    }

    #[test]
    fn 格式错误报错() {
        assert!(get_half_hour_slots("16-00", "17:00", 7).is_err());
    }
}
