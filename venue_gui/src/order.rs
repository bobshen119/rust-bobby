//! 订单信息校验：只允许预订未来时间，所有错误一次性汇总返回。

use chrono::{NaiveDate, NaiveDateTime, NaiveTime};

use crate::booking::parse_run_at;
use crate::slots::{TimeSlot, get_half_hour_slots};

/// 界面上填写的原始文本。
pub struct OrderInput<'a> {
    pub date: &'a str,
    pub start: &'a str,
    pub end: &'a str,
    pub price: &'a str,
    pub people: &'a str,
    pub rounds: &'a str,
    pub run_at: &'a str,
}

/// 校验通过的订单。
#[derive(Debug, Clone)]
pub struct Order {
    pub date: String,
    pub start: String,
    pub end: String,
    pub slots: Vec<TimeSlot>,
    /// 每半小时价格（分步模式由用户填写；定场模式取场地代表价）。
    pub price: i64,
    pub people: u32,
    pub rounds: u32,
    /// 下单时间（含日期）；`None` 表示点击后立即下单。
    pub run_at: Option<NaiveDateTime>,
}

fn parse_hhmm(text: &str) -> Option<NaiveTime> {
    NaiveTime::parse_from_str(text.trim(), "%H:%M").ok()
}

fn on_half_hour(t: NaiveTime) -> bool {
    use chrono::Timelike;
    t.minute() % 30 == 0 && t.second() == 0
}

/// 校验订单；`now` 由调用方传入以便测试。
///
/// 返回 `Err` 时包含全部错误信息（每项一行，便于直接展示给用户）。
pub fn validate_order(input: &OrderInput, base_hour: u32, now: NaiveDateTime) -> Result<Order, Vec<String>> {
    let mut errors: Vec<String> = Vec::new();

    let date = match NaiveDate::parse_from_str(input.date.trim(), "%Y-%m-%d") {
        Ok(d) => Some(d),
        Err(_) => {
            errors.push(format!("日期格式错误：“{}”（应为 YYYY-MM-DD）", input.date.trim()));
            None
        }
    };

    let start = parse_hhmm(input.start);
    let end = parse_hhmm(input.end);
    if start.is_none() {
        errors.push(format!("开始时间格式错误：“{}”（应为 HH:MM）", input.start.trim()));
    }
    if end.is_none() {
        errors.push(format!("结束时间格式错误：“{}”（应为 HH:MM）", input.end.trim()));
    }
    if let (Some(s), Some(e)) = (start, end) {
        if s >= e {
            errors.push("开始时间必须早于结束时间".to_string());
        }
        if !on_half_hour(s) || !on_half_hour(e) {
            errors.push("开始/结束时间必须是整点或半点（如 16:00、16:30）".to_string());
        }
        if s < NaiveTime::from_hms_opt(base_hour, 0, 0).unwrap_or_default() {
            errors.push(format!("开始时间不能早于营业起始时间 {base_hour:02}:00"));
        }
    }

    // 只能预订未来时间：日期 + 开始时间必须晚于当前时刻。
    if let (Some(d), Some(s)) = (date, start)
        && d.and_time(s) <= now
    {
        errors.push(format!(
            "只能预订未来的时间：{} {} 已不晚于当前时间 {}",
            d,
            s.format("%H:%M"),
            now.format("%Y-%m-%d %H:%M")
        ));
    }

    let price = match input.price.trim().parse::<i64>() {
        Ok(p) if p >= 0 => Some(p),
        _ => {
            errors.push(format!("价格必须是非负整数：“{}”", input.price.trim()));
            None
        }
    };
    let people = match input.people.trim().parse::<u32>() {
        Ok(n) if (1..=99).contains(&n) => Some(n),
        _ => {
            errors.push(format!("人数必须是 1~99 的整数：“{}”", input.people.trim()));
            None
        }
    };
    let rounds = match input.rounds.trim().parse::<u32>() {
        Ok(n) if n >= 1 => Some(n),
        _ => {
            errors.push(format!("最大轮数必须是正整数：“{}”", input.rounds.trim()));
            None
        }
    };
    let run_at = match parse_run_at(input.run_at, now.date()) {
        Ok(v) => Some(v),
        Err(e) => {
            errors.push(e);
            None
        }
    };

    if !errors.is_empty() {
        return Err(errors);
    }
    // 走到这里所有字段均已解析成功。
    let (Some(date), Some(price), Some(people), Some(rounds), Some(run_at)) = (date, price, people, rounds, run_at)
    else {
        return Err(vec!["订单信息不完整".to_string()]);
    };
    let (start_text, end_text) = (input.start.trim().to_string(), input.end.trim().to_string());
    let slots = get_half_hour_slots(&start_text, &end_text, base_hour).map_err(|e| vec![format!("{e:#}")])?;
    Ok(Order {
        date: date.format("%Y-%m-%d").to_string(),
        start: start_text,
        end: end_text,
        slots,
        price,
        people,
        rounds,
        run_at,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 12, 7).unwrap().and_hms_opt(10, 0, 0).unwrap()
    }

    fn input() -> OrderInput<'static> {
        OrderInput {
            date: "2026-12-10",
            start: "16:00",
            end: "17:00",
            price: "0",
            people: "2",
            rounds: "100",
            run_at: "12:00:00",
        }
    }

    #[test]
    fn 合法订单通过() {
        let o = validate_order(&input(), 7, now()).unwrap();
        assert_eq!(o.slots.len(), 2);
        assert_eq!(o.people, 2);
        assert!(o.run_at.is_some());
    }

    #[test]
    fn 过去日期被拒绝() {
        let mut i = input();
        i.date = "2026-12-06";
        let errs = validate_order(&i, 7, now()).unwrap_err();
        assert!(errs.iter().any(|e| e.contains("未来")));
    }

    #[test]
    fn 今天已过的时间被拒绝_未到的通过() {
        let mut i = input();
        i.date = "2026-12-07";
        i.start = "09:30";
        i.end = "10:30";
        assert!(validate_order(&i, 7, now()).is_err());
        i.start = "10:30";
        i.end = "11:00";
        assert!(validate_order(&i, 7, now()).is_ok());
    }

    #[test]
    fn 开始时间等于当前时刻被拒绝() {
        let mut i = input();
        i.date = "2026-12-07";
        i.start = "10:00";
        i.end = "11:00";
        assert!(validate_order(&i, 7, now()).is_err());
    }

    #[test]
    fn 开始不早于结束被拒绝() {
        let mut i = input();
        i.start = "17:00";
        i.end = "16:00";
        let errs = validate_order(&i, 7, now()).unwrap_err();
        assert!(errs.iter().any(|e| e.contains("早于结束")));
    }

    #[test]
    fn 非半点时间被拒绝() {
        let mut i = input();
        i.start = "16:15";
        assert!(validate_order(&i, 7, now()).is_err());
    }

    #[test]
    fn 早于营业起始被拒绝() {
        let mut i = input();
        i.start = "06:30";
        i.end = "07:30";
        let errs = validate_order(&i, 7, now()).unwrap_err();
        assert!(errs.iter().any(|e| e.contains("营业起始")));
    }

    #[test]
    fn 多个错误一次性汇总() {
        let i = OrderInput {
            date: "abc",
            start: "x",
            end: "17:00",
            price: "-1",
            people: "0",
            rounds: "0",
            run_at: "99",
        };
        let errs = validate_order(&i, 7, now()).unwrap_err();
        assert!(errs.len() >= 6, "{errs:?}");
    }

    #[test]
    fn 下单时间可留空() {
        let mut i = input();
        i.run_at = "";
        assert_eq!(validate_order(&i, 7, now()).unwrap().run_at, None);
    }
}
