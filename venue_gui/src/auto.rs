//! 自动抢单页：把 `py_auto_bill` 的流程完整搬到图形界面。
//!
//! 与「定场模式」页完全独立：自带 token、配置项、场地匹配、独立日志与后台任务，
//! 只复用底层接口能力（`/list`、`submitPay`），不依赖定场模式的任何界面状态。
//!
//! 对齐 `py_auto_bill/main.py` 的行为：
//!
//! * 下单日期 = 今天 + `days_ahead` 天；
//! * 场地按 `fieldName`（或 `fieldId`）完全匹配，纯数字同时接受「N号场」写法；
//! * `run_at` 为 `HH:MM:SS`，已过则顺延到明天；
//! * 每个场地每轮各开一个线程提交，线程之间在 `interval_min`~`interval_max` 秒内随机间隔；
//! * 任一线程成功即停止，全部轮数用尽仍失败则结束。

use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;
use std::time::Duration;

use chrono::{Duration as ChronoDuration, Local, NaiveDateTime};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::scroll::{Scrollbar, ScrollbarMode};
use gpui_kit::component::{ActiveTheme, Disableable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::booking::{LogFn, LogLevel, parse_run_at, wait_until};
use crate::client::{Field, VenueClient};
use crate::config::Config;
use crate::py_config::PyConfig;
use crate::slots::{TimeSlot, get_half_hour_slots};

/// 场地表格首行对应的整点，与 `py_auto_bill/slots.py` 的 `_BASE_HOUR` 一致。
const BASE_HOUR: u32 = 7;

/// 一条日志记录。
struct LogLine {
    level: LogLevel,
    text: String,
}

/// 后台线程回传界面的消息。
enum Msg {
    Log(LogLevel, String),
    /// 场地匹配结果：匹配到的 `(列号, 场地)` 与目标日期。
    Matched(Result<(Vec<(usize, Field)>, String), String>),
    Finished(bool),
}

/// 界面读取并校验后的运行参数。
struct Params {
    client: VenueClient,
    /// 下单日期 `YYYY-MM-DD`。
    date: String,
    /// 下单时刻；`None` 表示立即开始。
    run_at: Option<NaiveDateTime>,
    slots: Vec<TimeSlot>,
    rounds: u32,
    interval_min: f64,
    interval_max: f64,
    field_names: Vec<String>,
}

/// 按场地号筛选场地：先按 `fieldName` 完全匹配，再按 `fieldId` 完全匹配；
/// 纯数字标识同时接受「N号场」写法。返回的列号是场地在 `/list` 列表中的下标。
pub fn match_fields(fields: &[Field], identifiers: &[String]) -> Vec<(usize, Field)> {
    let mut wanted: Vec<String> = Vec::new();
    for ident in identifiers {
        wanted.push(ident.clone());
        if !ident.is_empty() && ident.chars().all(|c| c.is_ascii_digit()) {
            wanted.push(format!("{ident}号场"));
        }
    }
    fields
        .iter()
        .enumerate()
        .filter(|(_, f)| wanted.iter().any(|w| *w == f.field_name || *w == f.field_id))
        .map(|(index, f)| (index, f.clone()))
        .collect()
}

/// 在 `[min, max]` 秒内随机取一个间隔；两者相等或非法时退化为固定值。
fn random_interval(min: f64, max: f64) -> Duration {
    let min = if min.is_finite() { min.max(0.0) } else { 0.0 };
    let max = if max.is_finite() { max.max(0.0) } else { min };
    let secs = if max > min {
        rand::random::<f64>().mul_add(max - min, min)
    } else {
        min
    };
    Duration::from_secs_f64(secs)
}

/// 并发循环下单，直到成功、被取消或轮数用尽。返回是否成功。
///
/// 每个场地每轮各开一个线程提交，线程之间随机间隔；与 `py_auto_bill` 一致。
fn run_auto(
    client: &VenueClient,
    date: &str,
    slots: &[TimeSlot],
    fields: &[(usize, Field)],
    rounds: u32,
    interval_min: f64,
    interval_max: f64,
    cancel: &Arc<AtomicBool>,
    log: &LogFn,
) -> bool {
    let success = Arc::new(AtomicBool::new(false));
    let slots: Arc<Vec<TimeSlot>> = Arc::new(slots.to_vec());
    log(
        LogLevel::Info,
        format!(
            "开始抢单：{} 个场地 × {} 轮，每个场地间隔 {:.2}~{:.2} 秒随机，每单 {} 个半小时",
            fields.len(),
            rounds,
            interval_min,
            interval_max,
            slots.len()
        ),
    );

    for round in 1..=rounds {
        for (column, field) in fields.iter() {
            if cancel.load(Ordering::Relaxed) {
                log(LogLevel::Warn, format!("第 {round} 轮开始前被取消"));
                return success.load(Ordering::Relaxed);
            }
            let (client, date, slots, field, column) =
                (client.clone(), date.to_string(), slots.clone(), field.clone(), *column);
            let (flag, log_inner) = (success.clone(), log.clone());
            thread::spawn(move || {
                let result = client.submit(&date, &slots, &field, column);
                match result.status {
                    crate::client::BookingStatus::Success => {
                        log_inner(
                            LogLevel::Info,
                            format!("预定成功 [{}] {}", field.field_name, result.detail),
                        );
                        flag.store(true, Ordering::Relaxed);
                    }
                    crate::client::BookingStatus::AlreadyBooked => {
                        log_inner(LogLevel::Warn, format!("已被预定 [{}] {}", field.field_name, result.detail));
                    }
                    crate::client::BookingStatus::Failed => {
                        log_inner(LogLevel::Error, format!("请求出错 [{}]: {}", field.field_name, result.detail));
                    }
                }
            });
            thread::sleep(random_interval(interval_min, interval_max));
            if success.load(Ordering::Relaxed) {
                log(LogLevel::Info, format!("第 {round} 轮已有场地预定成功，停止抢单"));
                return true;
            }
        }
        log(LogLevel::Info, format!("[第 {round}/{rounds} 轮] 未成功，继续下一轮"));
    }
    // 等最后一批请求返回，避免把已成功的订单报成失败。
    thread::sleep(Duration::from_secs(1));
    let ok = success.load(Ordering::Relaxed);
    if !ok {
        log(LogLevel::Warn, format!("已完成全部 {rounds} 轮，仍未预定成功"));
    }
    ok
}

fn make_input(window: &mut Window, cx: &mut Context<AutoTab>, value: &str, placeholder: &str) -> Entity<InputState> {
    let (value, placeholder) = (value.to_string(), placeholder.to_string());
    cx.new(|cx| InputState::new(window, cx).placeholder(placeholder).default_value(value))
}

/// 自动抢单页。
pub struct AutoTab {
    config: Config,
    /// 兜底单价：时段无有效价时使用。
    price: Entity<InputState>,
    /// 下单日期 = 今天 + N 天。
    days_ahead: Entity<InputState>,
    /// 下单时段起止（半小时一段，终点不含）。
    start_time: Entity<InputState>,
    end_time: Entity<InputState>,
    /// 最大轮数与线程间隔（秒，区间内随机）。
    rounds: Entity<InputState>,
    interval_min: Entity<InputState>,
    interval_max: Entity<InputState>,
    /// 下单时刻 `HH:MM:SS`，留空立即开始。
    run_at: Entity<InputState>,
    /// 可选场地（来自 py_auto_bill 配置的 `fields`）与当前勾选的场地。
    field_options: Vec<String>,
    selected_fields: BTreeSet<String>,
    token_input: Entity<InputState>,
    /// 最近一次匹配到的场地（含列号）与匹配时的目标日期。
    matched: Vec<(usize, Field)>,
    matched_date: String,
    /// 匹配状态文字（成功/失败原因）。
    match_status: Option<(bool, String)>,
    logs: Vec<LogLine>,
    log_scroll: ScrollHandle,
    loading: bool,
    booking: bool,
    cancel: Arc<AtomicBool>,
    tx: Sender<Msg>,
}

impl AutoTab {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        // 界面上的默认值全部来自 py_auto_bill/config.yaml；
        // venue_gui 自己的 config.yaml 只提供接口细节（pay_id、请求超时），不显示在界面上。
        let (py, py_path, py_warn) = match PyConfig::discover() {
            Ok((config, path)) => (config, path, None),
            Err(e) => (
                PyConfig::default(),
                None,
                Some(format!("读取 py_auto_bill/config.yaml 失败，已使用内置默认值：{e}")),
            ),
        };
        let (mut config, cfg_warn) = match Config::discover() {
            Ok((config, _)) => (config, None),
            Err(e) => (Config::default(), Some(format!("读取 config.yaml 失败，已使用默认值：{e}"))),
        };
        // 接口地址 / 门店 id / 项目 id 都不在界面上显示，直接用 py_auto_bill 配置里的值。
        if !py.base_url.trim().is_empty() {
            config.base_url = py.base_url.clone();
        }
        if !py.st_id.trim().is_empty() {
            config.store_id = py.st_id.clone();
        }
        if !py.project_id.trim().is_empty() {
            config.project_id = py.project_id.clone();
        }

        let price = make_input(window, cx, &py.price.to_string(), "兜底单价");
        let days_ahead = make_input(window, cx, &py.days_ahead.to_string(), "今天 + N 天");
        let start_time = make_input(window, cx, &py.start_time, "HH:MM");
        let end_time = make_input(window, cx, &py.end_time, "HH:MM");
        let rounds = make_input(window, cx, &py.rounds.to_string(), "轮数");
        let interval_min = make_input(window, cx, &py.interval_min.to_string(), "最小间隔（秒）");
        let interval_max = make_input(window, cx, &py.interval_max.to_string(), "最大间隔（秒）");
        let run_at = make_input(window, cx, &py.run_at, "HH:MM:SS，留空立即开始");
        let token_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("粘贴抓包得到的 authorization（整串，含 Bearer ）")
                .default_value(py.token.clone())
                .masked(true)
        });

        let (tx, rx) = channel::<Msg>();
        Self::start_polling(rx, cx);

        let mut tab = Self {
            config,
            price,
            days_ahead,
            start_time,
            end_time,
            rounds,
            interval_min,
            interval_max,
            run_at,
            field_options: py.fields.clone(),
            selected_fields: py.fields.iter().cloned().collect(),
            token_input,
            matched: Vec::new(),
            matched_date: String::new(),
            match_status: None,
            logs: Vec::new(),
            log_scroll: ScrollHandle::default(),
            loading: false,
            booking: false,
            cancel: Arc::new(AtomicBool::new(false)),
            tx,
        };
        tab.log("===== 自动抢单：对齐 py_auto_bill 的完整流程 =====".to_string());
        tab.log(match &py_path {
            Some(path) => format!("参数来源：{}", path.display()),
            None => "未找到 py_auto_bill/config.yaml，使用内置默认参数".to_string(),
        });
        tab.log(format!("门店 stId={}，项目 id={}", tab.config.store_id, tab.config.project_id));
        for warn in py_warn.into_iter().chain(cfg_warn) {
            tab.log_warn(warn);
        }
        tab
    }

    /// 定时消费后台消息。
    fn start_polling(rx: Receiver<Msg>, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(150)).await;
                let msgs: Vec<Msg> = rx.try_iter().collect();
                if msgs.is_empty() {
                    continue;
                }
                let alive = this.update(cx, |this, cx| {
                    for m in msgs {
                        this.handle(m);
                    }
                    cx.notify();
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn handle(&mut self, msg: Msg) {
        match msg {
            Msg::Log(level, s) => self.push_log(level, s),
            Msg::Matched(Ok((fields, date))) => {
                self.loading = false;
                self.matched = fields;
                self.matched_date = date;
                let text = if self.matched.is_empty() {
                    "未匹配到任何场地，请检查场地号".to_string()
                } else {
                    format!(
                        "匹配到 {} 个场地：{}",
                        self.matched.len(),
                        self.matched
                            .iter()
                            .map(|(_, f)| f.field_name.clone())
                            .collect::<Vec<_>>()
                            .join("、")
                    )
                };
                self.log(text.clone());
                self.match_status = Some((!self.matched.is_empty(), text));
            }
            Msg::Matched(Err(e)) => {
                self.loading = false;
                self.matched.clear();
                let text = format!("获取场地失败：{e}");
                self.log_error(text.clone());
                self.match_status = Some((false, text));
            }
            Msg::Finished(ok) => {
                self.booking = false;
                let text = if ok { "下单成功，已结束" } else { "已结束，未成功" };
                if ok {
                    self.log(text.to_string());
                } else {
                    self.log_warn(text.to_string());
                }
            }
        }
    }

    /// 追加一条日志；按严重程度着色，错误在界面上以红色加粗突出。
    fn push_log(&mut self, level: LogLevel, text: String) {
        let prefix = match level {
            LogLevel::Info => "",
            LogLevel::Warn => "⚠ ",
            LogLevel::Error => "✗ ",
        };
        self.logs.push(LogLine {
            level,
            text: format!("[{}] {prefix}{text}", Local::now().format("%H:%M:%S")),
        });
        if self.logs.len() > 500 {
            self.logs.drain(..self.logs.len() - 500);
        }
        self.log_scroll.scroll_to_bottom();
    }

    fn log(&mut self, text: String) {
        self.push_log(LogLevel::Info, text);
    }

    fn log_warn(&mut self, text: String) {
        self.push_log(LogLevel::Warn, text);
    }

    fn log_error(&mut self, text: String) {
        self.push_log(LogLevel::Error, text);
    }

    fn text(entity: &Entity<InputState>, cx: &App) -> String {
        entity.read(cx).value().trim().to_string()
    }

    /// 按「今天 + days_ahead」算出的目标日期；天数非法时返回 `None`。
    fn target_date(&self, cx: &App) -> Option<String> {
        let days = Self::text(&self.days_ahead, cx).parse::<i64>().ok()?;
        if days < 0 {
            return None;
        }
        let date = Local::now().date_naive() + ChronoDuration::days(days);
        Some(date.format("%Y-%m-%d").to_string())
    }

    /// 读取界面上的全部配置并校验；任何一项非法都汇总返回。
    fn read_params(&self, cx: &App) -> Result<Params, Vec<String>> {
        let mut errors: Vec<String> = Vec::new();
        let token = Self::text(&self.token_input, cx);
        if token.is_empty() {
            errors.push("token 不能为空".to_string());
        }

        let mut config = self.config.clone();
        if config.base_url.is_empty() {
            errors.push("接口地址未配置（py_auto_bill/config.yaml 的 base_url）".to_string());
        }
        if config.store_id.is_empty() {
            errors.push("门店 ID 未配置（py_auto_bill/config.yaml 的 st_id）".to_string());
        }
        if config.project_id.is_empty() {
            errors.push("项目 ID 未配置（py_auto_bill/config.yaml 的 project_id）".to_string());
        }
        config.booking.price = match Self::text(&self.price, cx).parse::<i64>() {
            Ok(p) if p >= 0 => p,
            _ => {
                errors.push("兜底单价必须是非负整数".to_string());
                0
            }
        };
        // 首行整点与 py_auto_bill/slots.py 的 _BASE_HOUR 一致，固定 7。
        config.booking.base_hour = BASE_HOUR;

        let days = Self::text(&self.days_ahead, cx).parse::<i64>();
        let days = match days {
            Ok(d) if d >= 0 => d,
            _ => {
                errors.push("日期天数（今天 + N）必须是非负整数".to_string());
                0
            }
        };

        let rounds = match Self::text(&self.rounds, cx).parse::<u32>() {
            Ok(n) if n >= 1 => n,
            _ => {
                errors.push("最大轮数必须是正整数".to_string());
                1
            }
        };

        let parse_interval = |e: &Entity<InputState>, name: &str, errors: &mut Vec<String>| -> f64 {
            match Self::text(e, cx).parse::<f64>() {
                Ok(v) if v.is_finite() && v >= 0.0 => v,
                _ => {
                    errors.push(format!("{name}必须是非负数字"));
                    0.0
                }
            }
        };
        let interval_min = parse_interval(&self.interval_min, "最小间隔", &mut errors);
        let interval_max = parse_interval(&self.interval_max, "最大间隔", &mut errors);
        if interval_min <= 0.0 {
            errors.push("最小间隔必须大于 0".to_string());
        }
        if interval_max < interval_min {
            errors.push("最大间隔不能小于最小间隔".to_string());
        }

        let (start_text, end_text) = (Self::text(&self.start_time, cx), Self::text(&self.end_time, cx));
        let slots = match get_half_hour_slots(&start_text, &end_text, config.booking.base_hour) {
            Ok(s) if !s.is_empty() => s,
            Ok(_) => {
                errors.push(format!("下单时段非法：{start_text}-{end_text}"));
                Vec::new()
            }
            Err(e) => {
                errors.push(format!("{e}"));
                Vec::new()
            }
        };

        let field_names: Vec<String> = self.selected_fields.iter().cloned().collect();
        if field_names.is_empty() {
            errors.push("至少勾选一个场地".to_string());
        }

        let now = Local::now().naive_local();
        let run_at = match parse_run_at(&Self::text(&self.run_at, cx), now.date()) {
            Ok(v) => v,
            Err(e) => {
                errors.push(e);
                None
            }
        };

        if !errors.is_empty() {
            return Err(errors);
        }
        // 与 py_auto_bill 一致：目标时刻已过则顺延到明天。
        let run_at = run_at.map(|dt| if dt <= now { dt + ChronoDuration::days(1) } else { dt });
        let date = (now.date() + ChronoDuration::days(days)).format("%Y-%m-%d").to_string();
        let client = match VenueClient::new(&token, config) {
            Ok(c) => c,
            Err(e) => return Err(vec![format!("创建客户端失败：{e:#}")]),
        };
        Ok(Params {
            client,
            date,
            run_at,
            slots,
            rounds,
            interval_min,
            interval_max,
            field_names,
        })
    }

    /// 「开始抢单」：一条龙走完 py_auto_bill 的全部流程
    /// （读配置 → 取场地并匹配 → 等到下单时刻 → 并发抢单）。
    fn on_start(&mut self, cx: &mut Context<Self>) {
        let params = match self.read_params(cx) {
            Ok(p) => p,
            Err(errs) => {
                for e in &errs {
                    self.log_error(format!("配置有误：{e}"));
                }
                self.match_status = Some((false, format!("配置有误：{}", errs.join("；"))));
                return;
            }
        };
        self.matched.clear();
        self.match_status = None;
        self.loading = true;
        self.booking = true;
        self.cancel = Arc::new(AtomicBool::new(false));
        let cancel = self.cancel.clone();
        let tx = self.tx.clone();
        let log_tx = tx.clone();
        let log: LogFn = Arc::new(move |level, s| {
            let _ = log_tx.send(Msg::Log(level, s));
        });
        self.log("===== 自动抢单：开始 =====".to_string());
        self.log(format!(
            "下单日期：{}，时段：{} - {}（{} 个半小时）",
            params.date,
            params.slots.first().map(|s| s.start_time.clone()).unwrap_or_default(),
            params.slots.last().map(|s| s.end_time.clone()).unwrap_or_default(),
            params.slots.len()
        ));
        self.log(format!(
            "场地号：{}，最大轮数：{}，间隔：{:.2}~{:.2} 秒",
            params.field_names.join("、"),
            params.rounds,
            params.interval_min,
            params.interval_max
        ));

        let Params { client, date, run_at, slots, rounds, interval_min, interval_max, field_names } = params;
        thread::spawn(move || {
            let list = match client.fetch_fields(&date) {
                Ok(v) => v,
                Err(e) => {
                    log(LogLevel::Error, format!("获取场地列表失败：{e:#}"));
                    let _ = tx.send(Msg::Matched(Err(format!("{e:#}"))));
                    let _ = tx.send(Msg::Finished(false));
                    return;
                }
            };
            println!("===== /list 原始响应（解密后）=====\n{}", list.raw);
            let fields = match_fields(&list.fields, &field_names);
            let _ = tx.send(Msg::Matched(Ok((fields.clone(), date.clone()))));
            if fields.is_empty() {
                log(LogLevel::Error, format!("未匹配到场地：{}", field_names.join("、")));
                let _ = tx.send(Msg::Finished(false));
                return;
            }
            if let Some(target) = run_at
                && !wait_until(target, &cancel, &log)
            {
                let _ = tx.send(Msg::Finished(false));
                return;
            }
            let ok = run_auto(&client, &date, &slots, &fields, rounds, interval_min, interval_max, &cancel, &log);
            let _ = tx.send(Msg::Finished(ok));
        });
    }

    fn labeled(label: &'static str, input: &Entity<InputState>, enabled: bool) -> impl IntoElement {
        v_flex()
            .gap_1()
            .child(div().child(label))
            .child(Input::new(input).disabled(!enabled))
    }

    /// 配置区：抢单参数（接口地址 / 门店 id / 项目 id 取配置，不在界面上显示）。
    fn render_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let enabled = !(self.loading || self.booking);
        let row1 = h_flex()
            .gap_2()
            .child(div().flex_1().child(Self::labeled("兜底单价", &self.price, enabled)))
            .child(div().flex_1().child(Self::labeled("日期（今天 + N 天）", &self.days_ahead, enabled)));
        let row2 = h_flex()
            .gap_2()
            .child(div().flex_1().child(Self::labeled("最大轮数", &self.rounds, enabled)))
            .child(div().flex_1().child(Self::labeled("最小间隔（秒）", &self.interval_min, enabled)))
            .child(div().flex_1().child(Self::labeled("最大间隔（秒）", &self.interval_max, enabled)));
        let date_label = self
            .target_date(cx)
            .map(|d| format!("目标日期：{d}"))
            .unwrap_or_else(|| "目标日期：日期天数非法".to_string());
        let row_time = h_flex()
            .items_end()
            .gap_2()
            .child(div().w(px(170.)).text_color(cx.theme().muted_foreground).child(date_label))
            .child(div().flex_1().child(Self::labeled("开始时间", &self.start_time, enabled)))
            .child(div().flex_1().child(Self::labeled("结束时间（不含）", &self.end_time, enabled)))
            .child(div().flex_1().child(Self::labeled("下单时刻", &self.run_at, enabled)));
        v_flex()
            .gap_2()
            .child(row1)
            .child(row2)
            .child(self.render_fields(enabled, cx))
            .child(row_time)
            .into_any_element()
    }

    /// 场地多选：选项来自 py_auto_bill 配置的 `fields`，默认全选。
    fn render_fields(&self, enabled: bool, cx: &mut Context<Self>) -> AnyElement {
        let entity = cx.entity();
        let checks: Vec<AnyElement> = self
            .field_options
            .iter()
            .enumerate()
            .map(|(index, name)| {
                let name_owned = name.clone();
                let entity = entity.clone();
                Checkbox::new(("auto-field", index))
                    .label(name.clone())
                    .checked(self.selected_fields.contains(name))
                    .disabled(!enabled)
                    .on_change(move |checked, _window, cx| {
                        let (name, checked) = (name_owned.clone(), *checked);
                        entity.update(cx, |this, cx| {
                            if checked {
                                this.selected_fields.insert(name);
                            } else {
                                this.selected_fields.remove(&name);
                            }
                            cx.notify();
                        });
                    })
                    .into_any_element()
            })
            .collect();
        v_flex()
            .gap_1()
            .child(div().child(format!("场地（多选，已选 {}/{}）", self.selected_fields.len(), self.field_options.len())))
            .child(h_flex().gap_4().flex_wrap().children(checks))
            .into_any_element()
    }

    /// 日志区。
    fn render_logs(&self, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let (border, foreground, warning, danger) =
            (theme.border, theme.foreground, theme.warning, theme.danger);
        let lines: Vec<AnyElement> = self
            .logs
            .iter()
            .map(|l| {
                let (color, bold) = match l.level {
                    LogLevel::Info => (foreground, false),
                    LogLevel::Warn => (warning, false),
                    LogLevel::Error => (danger, true),
                };
                div()
                    .text_color(color)
                    .when(bold, |this| this.font_bold())
                    .child(l.text.clone())
                    .into_any_element()
            })
            .collect();
        v_flex()
            .flex_1()
            .min_h(px(130.))
            .border_1()
            .border_color(border)
            .rounded_md()
            // 与窗体背景区分开：日志区用独立的灰底。
            .bg(rgb(0xE5E5E5))
            .p_2()
            .gap_1()
            .child(div().font_semibold().child("抢单日志"))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        v_flex()
                            .id("auto-log")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.log_scroll)
                            .children(lines),
                    )
                    .child(
                        div().absolute().inset_0().child(
                            Scrollbar::vertical(&self.log_scroll)
                                .mode(ScrollbarMode::Always)
                                .viewport_from_layout(),
                        ),
                    ),
            )
            .into_any_element()
    }
}

impl Render for AutoTab {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (border, muted, danger, foreground) = {
            let theme = cx.theme();
            (theme.border, theme.muted_foreground, theme.danger, theme.foreground)
        };
        let busy = self.loading || self.booking;

        let match_status: AnyElement = match &self.match_status {
            Some((ok, text)) => div()
                .text_color(if *ok { muted } else { danger })
                .child(text.clone())
                .into_any_element(),
            None => div()
                .text_color(muted)
                .child("点「开始抢单」后会先获取场地、按勾选的场地号匹配，再等到下单时刻并发抢单")
                .into_any_element(),
        };

        let actions = h_flex()
            .gap_2()
            .child(
                Button::new("auto-start")
                    .primary()
                    .label("开始抢单")
                    .loading(busy)
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.on_start(cx);
                        cx.notify();
                    })),
            )
            .child(
                Button::new("auto-cancel")
                    .outline()
                    .label("取消")
                    .disabled(!self.booking)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.cancel.store(true, Ordering::Relaxed);
                        this.log("正在取消…".to_string());
                        cx.notify();
                    })),
            );

        let matched_view: AnyElement = if self.matched.is_empty() {
            div()
                .text_color(muted)
                .child("尚未匹配场地：点「开始抢单」后自动获取场地列表。")
                .into_any_element()
        } else {
            let text = format!(
                "{} 的场地（{} 个）：{}",
                self.matched_date,
                self.matched.len(),
                self.matched
                    .iter()
                    .map(|(col, f)| format!("{}（列 {col}）", f.field_name))
                    .collect::<Vec<_>>()
                    .join("、")
            );
            div().text_color(foreground).child(text).into_any_element()
        };

        v_flex()
            .flex_1()
            .min_h_0()
            .gap_2()
            .child(
                v_flex()
                    .gap_2()
                    .p_2()
                    .border_1()
                    .border_color(border)
                    .rounded_md()
                    .child(div().font_semibold().child("自动抢单参数（对齐 py_auto_bill，界面修改直接生效）"))
                    .child(self.render_settings(cx)),
            )
            .child(
                v_flex()
                    .gap_2()
                    .p_2()
                    .border_1()
                    .border_color(border)
                    .rounded_md()
                    .child(
                        h_flex()
                            .gap_2()
                            .child(div().flex_1().child(Input::new(&self.token_input).mask_toggle().disabled(busy)))
                            .child(actions),
                    )
                    .child(match_status)
                    .child(matched_view),
            )
            .child(self.render_logs(cx))
    }
}

#[cfg(test)]
mod tests {
    // 刻意不用 `use super::*`：会把 gpui 的 `test` 属性宏一并带进作用域，
    // 覆盖标准库的 `#[test]` 并触发宏展开递归。
    use super::{match_fields, random_interval};
    use crate::client::Field;

    fn field(id: &str, name: &str) -> Field {
        Field { field_id: id.to_string(), field_name: name.to_string(), price: 30, cells: Vec::new() }
    }

    fn names(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn 按场地名精确匹配() {
        let fields = vec![field("1", "硬地场1"), field("2", "硬地场2"), field("3", "网球场")];
        let got = match_fields(&fields, &names(&["硬地场1", "网球场"]));
        assert_eq!(got.len(), 2);
        assert_eq!(got[0], (0, fields[0].clone()));
        assert_eq!(got[1], (2, fields[2].clone()));
    }

    #[test]
    fn 纯数字场地号同时接受n号场写法() {
        let fields = vec![field("1号场", "1号场"), field("2", "2号场")];
        let got = match_fields(&fields, &names(&["1"]));
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].1.field_name, "1号场");
    }

    #[test]
    fn 按场地id匹配且保持列表顺序() {
        let fields = vec![field("100026", "硬地场1"), field("200026", "硬地场2")];
        let got = match_fields(&fields, &names(&["200026", "100026"]));
        assert_eq!(got.iter().map(|(c, _)| *c).collect::<Vec<_>>(), vec![0, 1]);
    }

    #[test]
    fn 匹配不到的场地被忽略() {
        let fields = vec![field("1", "硬地场1")];
        assert!(match_fields(&fields, &names(&["硬地场9"])).is_empty());
    }

    #[test]
    fn 随机间隔落在区间内且退化时固定() {
        for _ in 0..50 {
            let d = random_interval(0.2, 0.4).as_secs_f64();
            assert!((0.2..=0.4).contains(&d), "{d}");
        }
        assert_eq!(random_interval(0.3, 0.3).as_secs_f64(), 0.3);
        assert_eq!(random_interval(0.5, 0.1).as_secs_f64(), 0.5);
    }
}
