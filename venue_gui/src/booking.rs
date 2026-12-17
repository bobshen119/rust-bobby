//! 抢单调度：等待开抢时刻、并发下单、成功即停。

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use chrono::{Datelike, Duration as ChronoDuration, Local, NaiveDate, NaiveDateTime, NaiveTime};

use crate::client::{BookingStatus, Field, VenueClient};
use crate::slots::TimeSlot;

/// 日志级别，供界面区分普通流程记录与需要醒目标示的错误。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLevel {
    /// 普通流程记录。
    Info,
    /// 需要提示但不致命（如场地已被预定、已取消）。
    Warn,
    /// 错误，界面以红色加粗显示。
    Error,
}

/// 日志回调（线程安全）。第一个参数是级别，第二个参数是内容。
pub type LogFn = Arc<dyn Fn(LogLevel, String) + Send + Sync>;

/// 生成从 `today` 起的 `count` 天下拉选项：`(YYYY-MM-DD, "YYYY-MM-DD 周X")`。
///
/// 第一项是 `today` 本身，依次递增一天，供界面的日期下拉直接使用。
pub fn date_options(today: NaiveDate, count: u32) -> Vec<(String, String)> {
    const WEEKDAYS: [&str; 7] = ["一", "二", "三", "四", "五", "六", "日"];
    (0..count)
        .map(|offset| {
            let day = today + ChronoDuration::days(i64::from(offset));
            let weekday = WEEKDAYS[day.weekday().num_days_from_monday() as usize];
            (day.format("%Y-%m-%d").to_string(), format!("{} 周{weekday}", day.format("%Y-%m-%d")))
        })
        .collect()
}

/// 解析「下单时间」文本；空串表示点击后立即开始。
///
/// 支持 `YYYY-MM-DD HH:MM:SS`（完整日期时间）以及 `HH:MM:SS` / `HH:MM`（视作 `today` 当天）。
pub fn parse_run_at(text: &str, today: NaiveDate) -> Result<Option<NaiveDateTime>, String> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    for fmt in ["%Y-%m-%d %H:%M:%S", "%Y-%m-%d %H:%M"] {
        if let Ok(dt) = NaiveDateTime::parse_from_str(text, fmt) {
            return Ok(Some(dt));
        }
    }
    for fmt in ["%H:%M:%S", "%H:%M"] {
        if let Ok(t) = NaiveTime::parse_from_str(text, fmt) {
            return Ok(Some(today.and_time(t)));
        }
    }
    Err(format!(
        "下单时间格式错误：{text}（应为 YYYY-MM-DD HH:MM:SS 或 HH:MM:SS，留空表示立即下单）"
    ))
}

/// 阻塞等待到 `target`；已到或已过则立即返回 `true`；`cancel` 置位时提前返回 `false`。
pub fn wait_until(target: NaiveDateTime, cancel: &AtomicBool, log: &LogFn) -> bool {
    let now = Local::now();
    let target_dt = target.and_local_timezone(Local).single().unwrap_or(now);
    if target_dt <= now {
        log(
            LogLevel::Warn,
            format!("下单时间 {} 已到或已过，立即下单", target_dt.format("%Y-%m-%d %H:%M:%S")),
        );
        return true;
    }
    log(LogLevel::Info, format!("等待直到 {}", target_dt.format("%Y-%m-%d %H:%M:%S")));
    let mut last_log = 0_i64;
    loop {
        if cancel.load(Ordering::Relaxed) {
            log(LogLevel::Warn, "等待期间被取消".to_string());
            return false;
        }
        let remaining = (target_dt - Local::now()).num_milliseconds();
        if remaining <= 0 {
            break;
        }
        if remaining <= 20 {
            // 最后 20ms 自旋：放号是整秒开抢，sleep 的调度抖动会让我们晚于整秒发出请求。
            std::hint::spin_loop();
            continue;
        }
        let secs = remaining / 1000;
        if secs >= 1 && secs / 60 != last_log {
            last_log = secs / 60;
            log(LogLevel::Info, format!("剩余等待 {:.1} 分钟", remaining as f64 / 60000.0));
        }
        // 留出 20ms 余量给上面的自旋收尾，避免一觉睡过头。
        thread::sleep(Duration::from_millis((remaining - 20).clamp(10, 200) as u64));
    }
    log(LogLevel::Info, "已到下单时间，开始下单".to_string());
    true
}

/// 并发循环下单，直到成功、被取消或轮数用尽。返回是否成功。
///
/// 每个场地每轮开一个线程，线程之间间隔 `interval`；任一线程成功即结束。
pub fn run_booking(
    client: &VenueClient,
    date: &str,
    slots: &[TimeSlot],
    fields: &[Field],
    rounds: u32,
    interval: Duration,
    cancel: &Arc<AtomicBool>,
    log: &LogFn,
) -> bool {
    let success = Arc::new(AtomicBool::new(false));
    let slots: Arc<Vec<TimeSlot>> = Arc::new(slots.to_vec());
    log(
        LogLevel::Info,
        format!(
            "开始抢单：{} 个场地 × {} 轮，每个场地每轮间隔 {:.1} 秒，每单 {} 个半小时时段",
            fields.len(),
            rounds,
            interval.as_secs_f64(),
            slots.len()
        ),
    );

    for round in 1..=rounds {
        for (column, field) in fields.iter().enumerate() {
            if cancel.load(Ordering::Relaxed) {
                log(LogLevel::Warn, format!("第 {round} 轮开始前被取消"));
                return success.load(Ordering::Relaxed);
            }
            let (client, date, slots, field) = (client.clone(), date.to_string(), slots.clone(), field.clone());
            let (success_flag, round_copy) = (success.clone(), round);
            let log_inner = log.clone();
            let field_name = field.field_name.clone();
            thread::spawn(move || {
                log_inner(
                    LogLevel::Info,
                    format!("第 {round_copy} 轮：提交场地「{field_name}」（列 {column}），{} 个时段", slots.len()),
                );
                let result = client.submit(&date, &slots, &field, column);
                match result.status {
                    BookingStatus::Success => {
                        log_inner(LogLevel::Info, format!("预定成功 [{}]：{}", field.field_name, result.detail));
                        success_flag.store(true, Ordering::Relaxed);
                    }
                    BookingStatus::AlreadyBooked => {
                        log_inner(LogLevel::Warn, format!("[{}] {}", field.field_name, result.detail));
                    }
                    BookingStatus::Failed => {
                        log_inner(LogLevel::Error, format!("请求出错 [{}]：{}", field.field_name, result.detail));
                    }
                }
            });
            thread::sleep(interval);
            if success.load(Ordering::Relaxed) {
                log(LogLevel::Info, format!("第 {round} 轮已有场地预定成功，停止抢单"));
                return true;
            }
        }
        if round % 10 == 0 {
            log(LogLevel::Info, format!("已完成 {round}/{rounds} 轮"));
        }
    }
    // 等最后一批请求返回
    thread::sleep(Duration::from_secs(1));
    let ok = success.load(Ordering::Relaxed);
    if !ok {
        log(LogLevel::Warn, format!("已完成全部 {rounds} 轮，仍未预定成功"));
    }
    ok
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 下拉日期从今天开始递增() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 16).unwrap();
        let options = date_options(today, 3);
        assert_eq!(options.len(), 3);
        assert_eq!(options[0], ("2026-12-16".to_string(), "2026-12-16 周三".to_string()));
        assert_eq!(options[1].0, "2026-12-17");
        assert_eq!(options[2], ("2026-12-18".to_string(), "2026-12-18 周五".to_string()));
        assert!(date_options(today, 0).is_empty());
    }

    #[test]
    fn 解析下单时间() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 16).unwrap();
        assert_eq!(parse_run_at("", today).unwrap(), None);
        // 只给时分秒：视作 today 当天
        assert_eq!(
            parse_run_at(" 12:00:00 ", today).unwrap(),
            Some(NaiveDate::from_ymd_opt(2026, 12, 16).unwrap().and_hms_opt(12, 0, 0).unwrap())
        );
        // 完整日期时间
        assert_eq!(
            parse_run_at("2026-12-19 09:30:00", today).unwrap(),
            Some(NaiveDate::from_ymd_opt(2026, 12, 19).unwrap().and_hms_opt(9, 30, 0).unwrap())
        );
        assert!(parse_run_at("abc", today).is_err());
    }

    #[test]
    fn 取消时等待提前返回() {
        let cancel = AtomicBool::new(true);
        let log: LogFn = Arc::new(|_, _| {});
        let far = Local::now().naive_local() + ChronoDuration::hours(1);
        assert!(!wait_until(far, &cancel, &log));
    }

    #[test]
    fn 下单时间已过则立即返回() {
        let cancel = AtomicBool::new(false);
        let log: LogFn = Arc::new(|_, _| {});
        let past = Local::now().naive_local() - ChronoDuration::minutes(1);
        assert!(wait_until(past, &cancel, &log));
    }
}
