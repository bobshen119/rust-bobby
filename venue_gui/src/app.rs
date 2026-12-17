//! 主界面：定场模式的场地预订流程。
//!
//! 第一步 选择日期、验证 token 并获取场地 → 第二步 在表格中点选时段 →
//! 第三步 设置下单时间与轮数并确认下单（弹窗确认后才真正提交）。
//!
//! 所有网络与等待逻辑都在后台线程执行，通过 mpsc 通道把结果送回界面线程，
//! 界面侧用一个定时轮询任务消费消息，保证 UI 不被阻塞。

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;
use std::time::Duration;

use chrono::{Duration as ChronoDuration, Local};
use gpui_kit::component::IndexPath;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::scroll::{Scrollbar, ScrollbarMode};
use gpui_kit::component::searchable_list::SearchableListItem;
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::{ActiveTheme, Disableable, StyledExt, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::booking::{LogFn, LogLevel, date_options, run_booking, wait_until};
use crate::client::{Field, FieldList, VenueClient};
use crate::config::Config;
use crate::grid::{grid_range, toggle_cell};
use crate::order::{Order, OrderInput, validate_order};
use crate::slots::get_half_hour_slots;

/// 一条日志记录。
struct LogLine {
    level: LogLevel,
    text: String,
}

/// 居中提示的严重程度，决定边框与文字颜色。
#[derive(Clone, Copy)]
enum HintKind {
    Success,
    Warning,
    Error,
}

/// 一条显示在窗口正中的提示，到点自动消失。
struct Hint {
    text: String,
    kind: HintKind,
}

/// 日期下拉里的一项。
#[derive(Debug, Clone, PartialEq)]
struct DateOption {
    /// 提交接口使用的 `YYYY-MM-DD`。
    iso: String,
    /// 下拉里显示的文字（带星期，便于对照小程序）。
    label: String,
}

impl SearchableListItem for DateOption {
    type Value = String;

    fn title(&self) -> SharedString {
        self.label.clone().into()
    }

    fn value(&self) -> &String {
        &self.iso
    }

    fn matches(&self, query: &str) -> bool {
        let query = query.to_lowercase();
        self.label.to_lowercase().contains(&query) || self.iso.contains(&query)
    }
}

/// 日期下拉可选的未来天数（含今天）。
const DATE_OPTION_DAYS: u32 = 14;

/// 居中提示的显示时长。
const HINT_DURATION: Duration = Duration::from_millis(3000);

/// 后台线程回传界面的消息。
enum Msg {
    Log(LogLevel, String),
    Fields(Result<FieldList, String>),
    Finished(bool),
}

/// 主视图。
pub struct VenueApp {
    config: Config,
    config_source: String,
    token_input: Entity<InputState>,
    /// 顶部日期下拉：决定获取场地列表与下单使用的日期。
    date_select: Entity<SelectState<Vec<DateOption>>>,
    /// 当前选中的日期（`YYYY-MM-DD`）。
    selected_date: String,
    /// 下单时间（留空立即下单）与最大轮数。
    run_at_input: Entity<InputState>,
    rounds_input: Entity<InputState>,
    fields: Vec<Field>,
    /// 选中的格子：`(场地下标, 时间行下标)`，同一场地且行连续。
    grid_cells: BTreeSet<(usize, usize)>,
    /// 定场表格的滚动句柄：用于常驻竖向滚动条。
    grid_scroll: ScrollHandle,
    /// 第一步验证通过时使用的 token；token 被改动后失效。
    verified_token: Option<String>,
    /// 第一步的状态文字（成功/失败原因）。
    fetch_status: Option<(bool, String)>,
    logs: Vec<LogLine>,
    /// 日志区的滚动句柄：新日志到达时用它自动滚到底部。
    log_scroll: ScrollHandle,
    loading_fields: bool,
    booking: bool,
    cancel: Arc<AtomicBool>,
    /// 当前居中提示；到点自动清空。
    hint: Option<Hint>,
    /// 提示序号：定时器到点时用它判断提示是否已被新的顶替。
    hint_seq: u64,
    tx: Sender<Msg>,
}

fn make_input(window: &mut Window, cx: &mut Context<VenueApp>, value: &str, placeholder: &str) -> Entity<InputState> {
    let (value, placeholder) = (value.to_string(), placeholder.to_string());
    cx.new(|cx| InputState::new(window, cx).placeholder(placeholder).default_value(value))
}

fn describe_source(path: &Option<PathBuf>) -> String {
    match path {
        Some(p) => format!("配置文件：{}", p.display()),
        None => "未找到 config.yaml，使用内置默认配置".to_string(),
    }
}

/// 步骤卡片：标题 + 状态 + 内容；未解锁时整体变灰。
fn step_card(
    border: Hsla,
    muted: Hsla,
    title: &'static str,
    state: &'static str,
    unlocked: bool,
    body: impl IntoElement,
) -> Div {
    v_flex()
        .border_1()
        .border_color(border)
        .rounded_md()
        .p_2()
        .gap_1()
        .when(!unlocked, |this| this.opacity(0.55))
        .child(
            h_flex()
                .gap_1()
                .items_center()
                .child(div().font_semibold().child(title))
                .child(div().text_color(muted).child(format!("［{state}］"))),
        )
        .child(body)
}

impl VenueApp {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (config, path, warn) = match Config::discover() {
            Ok((c, p)) => (c, p, None),
            Err(e) => (Config::default(), None, Some(format!("读取配置失败，已使用默认值：{e}"))),
        };
        let b = &config.booking;
        let token_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("粘贴抓包得到的 authorization（整串，含 Bearer ）")
                .masked(true)
        });
        let date_option_list: Vec<DateOption> = date_options(Local::now().date_naive(), DATE_OPTION_DAYS)
            .into_iter()
            .map(|(iso, label)| DateOption { iso, label })
            .collect();
        // 默认选中配置里的 days_ahead 那一天（越界则落到第一项）。
        let default_index = usize::try_from(b.days_ahead.max(0))
            .unwrap_or(0)
            .min(date_option_list.len().saturating_sub(1));
        let selected_date = date_option_list.get(default_index).map(|o| o.iso.clone()).unwrap_or_default();
        let date_select = cx.new(|cx| {
            SelectState::new(date_option_list, Some(IndexPath::new(default_index)), window, cx)
        });
        cx.subscribe_in(&date_select, window, |this, _, event: &SelectEvent<Vec<DateOption>>, window, cx| {
            if let SelectEvent::Confirm(Some(iso)) = event {
                this.on_date_selected(iso.clone(), window, cx);
            }
        })
        .detach();
        // 下单时间：配置留空时默认填入「当天 11:59:50」（放号前 10 秒，提前把请求准备好），
        // 清空输入框即为立即下单。
        let default_run_at = if b.run_at.trim().is_empty() {
            Local::now()
                .date_naive()
                .and_hms_opt(11, 59, 50)
                .map(|t| t.format("%Y-%m-%d %H:%M:%S").to_string())
                .unwrap_or_default()
        } else {
            b.run_at.clone()
        };
        let run_at_input = make_input(window, cx, &default_run_at, "YYYY-MM-DD HH:MM:SS，留空立即下单");
        let rounds_input = make_input(window, cx, &b.rounds.to_string(), "轮数");

        let (tx, rx) = channel::<Msg>();
        Self::start_polling(rx, window, cx);

        let mut app = Self {
            config_source: describe_source(&path),
            config,
            token_input,
            date_select,
            selected_date,
            run_at_input,
            rounds_input,
            fields: Vec::new(),
            grid_cells: BTreeSet::new(),
            grid_scroll: ScrollHandle::default(),
            verified_token: None,
            fetch_status: None,
            logs: Vec::new(),
            log_scroll: ScrollHandle::default(),
            loading_fields: false,
            booking: false,
            cancel: Arc::new(AtomicBool::new(false)),
            hint: None,
            hint_seq: 0,
            tx,
        };
        app.log(app.config_source.clone());
        if let Some(w) = warn {
            app.log(w);
        }
        app.log(format!("门店 stId={}，接口 {}", app.config.store_id, app.config.base_url));
        app
    }

    /// 定时消费后台消息。
    fn start_polling(rx: Receiver<Msg>, window: &Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(150)).await;
                let msgs: Vec<Msg> = rx.try_iter().collect();
                if msgs.is_empty() {
                    continue;
                }
                let alive = this.update_in(cx, |this, window, cx| {
                    for m in msgs {
                        this.handle(m, window, cx);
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

    fn handle(&mut self, msg: Msg, window: &mut Window, cx: &mut Context<Self>) {
        match msg {
            Msg::Log(level, s) => self.push_log(level, s),
            Msg::Fields(Ok(list)) if list.fields.is_empty() => {
                self.fetch_failed("接口返回成功，但场地列表为空".to_string(), window, cx);
            }
            Msg::Fields(Ok(list)) => {
                self.loading_fields = false;
                let count = list.fields.len();
                let text = format!("token 可用，获取到 {count} 个场地，请在表格中点选时段");
                self.log(text.clone());
                // 场地占用明细不再打到界面日志；解密后的明文 JSON 仍打到终端，方便复制排查。
                println!("===== /list 原始响应（解密后）=====\n{}", list.raw);
                self.fetch_status = Some((true, text.clone()));
                self.grid_cells.clear();
                self.fields = list.fields;
                // 刷新后默认把场地表滚到底部（下一帧布局时生效），晚上时段的格子通常在底部。
                self.grid_scroll.scroll_to_bottom();
                self.show_hint(text, HintKind::Success, cx);
            }
            Msg::Fields(Err(e)) => self.fetch_failed(e, window, cx),
            Msg::Finished(ok) => {
                self.booking = false;
                let text = if ok { "下单成功，已结束" } else { "已结束，未成功" };
                if ok {
                    self.log(text.to_string());
                } else {
                    self.log_warn(text.to_string());
                }
                let kind = if ok { HintKind::Success } else { HintKind::Warning };
                self.show_hint(text, kind, cx);
            }
        }
    }

    fn fetch_failed(&mut self, reason: String, _window: &mut Window, cx: &mut Context<Self>) {
        self.loading_fields = false;
        self.verified_token = None;
        self.fields.clear();
        self.grid_cells.clear();
        let text = format!("获取场地失败：{reason}");
        self.log_error(text.clone());
        self.fetch_status = Some((false, text.clone()));
        self.show_hint(text, HintKind::Error, cx);
    }

    /// 追加一条日志；按严重程度着色，错误在界面上以红色加粗突出。
    fn push_log(&mut self, level: LogLevel, text: String) {
        let prefix = match level {
            LogLevel::Info => "",
            LogLevel::Warn => "⚠ ",
            LogLevel::Error => "✗ ",
        };
        self.logs
            .push(LogLine { level, text: format!("[{}] {prefix}{text}", Local::now().format("%H:%M:%S")) });
        if self.logs.len() > 500 {
            self.logs.drain(..self.logs.len() - 500);
        }
        // 有新日志时把视图滚到底部（下一帧布局时生效）。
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

    /// 第一步是否通过：已验证且 token 未被改动。
    fn step1_ok(&self, cx: &App) -> bool {
        self.verified_token.as_deref() == Some(Self::text(&self.token_input, cx).as_str())
    }

    /// 弹一条显示在窗口正中的提示，`HINT_DURATION` 后自动消失。
    fn show_hint(&mut self, text: impl Into<String>, kind: HintKind, cx: &mut Context<Self>) {
        self.hint = Some(Hint { text: text.into(), kind });
        self.hint_seq = self.hint_seq.wrapping_add(1);
        let seq = self.hint_seq;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(HINT_DURATION).await;
            this.update(cx, |this, cx| {
                // 期间又弹了新提示（序号变了）就交给新的那条自己收尾。
                if this.hint_seq == seq {
                    this.hint = None;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn notify_error(&mut self, title: &str, lines: &[String], _window: &mut Window, cx: &mut Context<Self>) {
        for l in lines {
            self.log_error(format!("{title}：{l}"));
        }
        let msg = format!("{title}\n{}", lines.join("\n"));
        self.show_hint(msg, HintKind::Error, cx);
    }

    /// 顶部日期下拉改变：旧列表随之失效；token 仍有效时自动按新日期重新获取。
    fn on_date_selected(&mut self, date: String, window: &mut Window, cx: &mut Context<Self>) {
        if date == self.selected_date {
            return;
        }
        self.selected_date = date.clone();
        self.log(format!("日期已切换为 {date}"));
        let verified = self.step1_ok(cx);
        self.fields.clear();
        self.grid_cells.clear();
        self.fetch_status = None;
        if verified {
            self.on_fetch(window, cx);
        } else {
            self.log_warn(format!("请点击“获取场地列表”加载 {date} 的场地"));
        }
        cx.notify();
    }

    /// 第一步：验证 token 并获取场地列表。
    fn on_fetch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let token = Self::text(&self.token_input, cx);
        if token.is_empty() {
            return self.notify_error("无法获取场地", &["请先输入 token".to_string()], window, cx);
        }
        let client = match VenueClient::new(&token, self.config.clone()) {
            Ok(c) => c,
            Err(e) => return self.notify_error("无法获取场地", &[format!("{e:#}")], window, cx),
        };
        // 重新验证：后续步骤全部重置。
        self.verified_token = Some(token);
        self.fields.clear();
        self.grid_cells.clear();
        self.fetch_status = None;
        self.loading_fields = true;
        let date = self.selected_date.clone();
        self.log("===== 第一步：验证 token 并获取场地列表 =====".to_string());
        self.log(format!("正在验证 token 并获取 {date} 的场地列表…"));
        let tx = self.tx.clone();
        thread::spawn(move || {
            let res = client.fetch_fields(&date).map_err(|e| format!("{e:#}"));
            let _ = tx.send(Msg::Fields(res));
        });
    }

    fn open_confirm_dialog(&mut self, order: Order, field: Field, window: &mut Window, cx: &mut Context<Self>) {
        let entity = cx.entity();
        let total: i64 = order.slots.iter().map(|s| field.price_at(s.rows_index)).sum();
        let lines: Vec<String> = vec![
            format!("场地：{}（{}）", field.field_name, field.field_id),
            format!("日期：{}", order.date),
            format!("时间：{} - {}（共 {} 个半小时）", order.start, order.end, order.slots.len()),
            format!("人数：{}", order.people),
            format!("费用：合计 {total} 元（{} 个半小时）", order.slots.len()),
            format!(
                "下单时间：{}",
                order.run_at.map_or("立即下单".to_string(), |t| t.format("%Y-%m-%d %H:%M:%S").to_string())
            ),
            format!("最大轮数：{}", order.rounds),
        ];
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let (entity, order, field) = (entity.clone(), order.clone(), field.clone());
            let body = v_flex().gap_1().children(lines.iter().map(|l| div().child(l.clone())));
            dialog
                .title("请确认订单信息")
                .description(body)
                .confirm()
                .ok_text("确认下单")
                .cancel_text("返回修改")
                .on_ok(move |_, _, cx| {
                    let (order, field) = (order.clone(), field.clone());
                    entity.update(cx, |this, cx| {
                        this.start_booking(order, field, cx);
                        cx.notify();
                    });
                    true
                })
        });
    }

    /// 用户确认后才真正提交。
    fn start_booking(&mut self, order: Order, mut field: Field, cx: &mut Context<Self>) {
        let Some(token) = self.verified_token.clone() else {
            return self.log_error("token 已失效，请重新获取场地".to_string());
        };
        let client = match VenueClient::new(&token, self.config.clone()) {
            Ok(c) => c,
            Err(e) => return self.log_error(format!("创建客户端失败：{e:#}")),
        };
        // 实际提交的总价：按每段真实价格累加（接口逐半小时给价）。
        let total: i64 = order.slots.iter().map(|s| field.price_at(s.rows_index)).sum();
        field.price = order.price;
        let chosen = vec![field];

        self.booking = true;
        self.cancel = Arc::new(AtomicBool::new(false));
        let cancel = self.cancel.clone();
        let interval = Duration::from_secs_f64(self.config.booking.interval_seconds.max(0.0));
        let tx = self.tx.clone();
        let log_tx = tx.clone();
        let log: LogFn = Arc::new(move |level, s| {
            let _ = log_tx.send(Msg::Log(level, s));
        });
        self.log("用户已确认订单，开始模拟下单".to_string());
        self.log(format!("　场地：{}({})", chosen[0].field_name, chosen[0].field_id));
        self.log(format!(
            "　时间：{} {} - {}（{} 个半小时时段）",
            order.date,
            order.start,
            order.end,
            order.slots.len()
        ));
        self.log(format!("　人数：{}（仅界面展示，不提交接口）", order.people));
        self.log(format!("　费用：合计 {total} 元（{} 个半小时）", order.slots.len()));
        self.log(format!(
            "　下单时间：{}，最大轮数：{}，轮间隔：{:.1} 秒",
            order.run_at.map_or("立即下单".to_string(), |t| t.format("%Y-%m-%d %H:%M:%S").to_string()),
            order.rounds,
            self.config.booking.interval_seconds.max(0.0)
        ));
        let _ = cx;

        thread::spawn(move || {
            if let Some(target) = order.run_at
                && !wait_until(target, &cancel, &log)
            {
                let _ = tx.send(Msg::Finished(false));
                return;
            }
            let ok = run_booking(&client, &order.date, &order.slots, &chosen, order.rounds, interval, &cancel, &log);
            let _ = tx.send(Msg::Finished(ok));
        });
    }

    fn labeled(label: &'static str, input: &Entity<InputState>, enabled: bool) -> impl IntoElement {
        v_flex()
            .gap_1()
            .child(div().child(label))
            .child(Input::new(input).disabled(!enabled))
    }

    /// 日期只读展示：日期由顶部下拉统一决定，保证下单日期与已获取的场地列表一致。
    fn date_display(label: &'static str, date: &str, muted: Hsla) -> impl IntoElement {
        v_flex()
            .gap_1()
            .child(div().child(label))
            .child(div().text_color(muted).child(date.to_string()))
    }

    /// 「下单时间」输入：文本框 + 一键设为「当前时刻 + 1 分钟」。
    ///
    /// 输入支持 `YYYY-MM-DD HH:MM:SS` 或 `HH:MM:SS`，留空表示点击下单后立即开始。
    fn run_at_field(input: &Entity<InputState>, enabled: bool, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .gap_1()
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(div().child("下单时间（留空立即）"))
                    .child(
                        Button::new("run-at-now-plus-1")
                            .outline()
                            .label("现在+1分钟")
                            .disabled(!enabled)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.set_run_at_now_plus_1min(window, cx);
                            })),
                    ),
            )
            .child(Input::new(input).disabled(!enabled))
    }

    /// 把「下单时间」填入当前时刻 + 1 分钟（含日期），便于快速联调。
    fn set_run_at_now_plus_1min(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target = Local::now().naive_local() + ChronoDuration::minutes(1);
        let text = target.format("%Y-%m-%d %H:%M:%S").to_string();
        self.run_at_input.update(cx, |state, cx| state.set_value(text.clone(), window, cx));
        self.log(format!("下单时间已设为 {text}"));
        cx.notify();
    }

    /// 定场表格的时间行（半小时一行），由配置的营业时间生成。
    ///
    /// 刻意不用 `/list` 返回的时间轴：目标日期的时段在放号时间（如 12:00）之前还没
    /// 放出来，接口此时可能根本不返回 `timeList`。用配置轴能保证放号前后表格形状一致，
    /// 从而支持「放号前先选好场地与时间、到点自动抢」的计划式下单。
    fn grid_labels(&self) -> Vec<String> {
        let b = &self.config.booking;
        get_half_hour_slots(&b.business_start, &b.business_end, b.base_hour)
            .map(|slots| slots.iter().map(|s| s.start_time.clone()).collect())
            .unwrap_or_default()
    }

    /// 点选一个格子：任何格子都可点（放号前接口不返回格况，不能因此挡住预选）；
    /// 只允许同一场地、时间连续的格子；再点已选中的格子即取消。
    fn toggle_grid_cell(&mut self, col: usize, row: usize) {
        if col >= self.fields.len() {
            return;
        }
        self.grid_cells = toggle_cell(&self.grid_cells, col, row);
    }

    /// 定场模式选中的下单目标：`(场地下标, 起始时间, 结束时间)`。
    fn grid_target(&self) -> Option<(usize, String, String)> {
        grid_range(&self.grid_cells, &self.grid_labels())
    }

    /// 定场模式已选格子的合计费用（按逐段真实价格累加）。
    fn grid_total(&self) -> i64 {
        self.grid_cells
            .iter()
            .map(|(col, row)| self.fields.get(*col).map(|f| f.price_at(*row as i64)).unwrap_or(0))
            .sum()
    }

    /// 定场模式：校验选中的格子并弹窗确认。
    fn on_grid_order_click(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.log("===== 定场模式：提交选中的场地与时段 =====".to_string());
        if !(self.step1_ok(cx) && !self.fields.is_empty()) {
            return self.notify_error("无法下单", &["请先在顶部获取场地列表".to_string()], window, cx);
        }
        let Some((col, start, end)) = self.grid_target() else {
            return self.notify_error("无法下单", &["请先在表格中点选要预订的时段".to_string()], window, cx);
        };
        let Some(field) = self.fields.get(col).cloned() else {
            return self.notify_error("无法下单", &["选中的场地已失效，请重新获取列表".to_string()], window, cx);
        };
        let date = self.selected_date.clone();
        let run_at = Self::text(&self.run_at_input, cx);
        let rounds = Self::text(&self.rounds_input, cx);
        let price = field.price.to_string();
        self.log(format!(
            "已选场地：「{}」（{}），{} - {}（{} 个半小时），合计 ¥{}",
            field.field_name,
            field.field_id,
            start,
            end,
            self.grid_cells.len(),
            self.grid_total()
        ));
        // 人数不提交接口，定场模式固定为 1。
        let input = OrderInput {
            date: &date,
            start: &start,
            end: &end,
            price: &price,
            people: "1",
            rounds: &rounds,
            run_at: &run_at,
        };
        let order = match validate_order(&input, self.config.booking.base_hour, Local::now().naive_local()) {
            Ok(o) => o,
            Err(errs) => return self.notify_error("订单信息有误，请修改后重试", &errs, window, cx),
        };
        self.log("订单信息校验通过，等待用户在弹窗中确认".to_string());
        self.open_confirm_dialog(order, field, window, cx);
    }

    /// 定场内容：仿小程序的「场地 × 时间」表格，点格多选。
    fn render_grid(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let (border, muted, primary, foreground, primary_foreground, bg) = {
            let theme = cx.theme();
            (
                theme.border,
                theme.muted_foreground,
                theme.primary,
                theme.foreground,
                theme.primary_foreground,
                theme.background,
            )
        };

        let step1_ok = self.step1_ok(cx) && !self.fields.is_empty();
        let enabled = step1_ok && !self.booking;
        let labels = self.grid_labels();

        // 表头：左上角留空，其余是场地名。
        // 每格与下方的时间格同样占 `flex_1` 且 `min_w(px(0.))`，名字过长时省略，
        // 保证表头列宽与选择列完全对齐。
        let mut header_cells: Vec<AnyElement> = vec![div().w(px(52.)).into_any_element()];
        for f in &self.fields {
            header_cells.push(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .px_1()
                    .overflow_hidden()
                    .text_color(foreground)
                    .child(
                        div()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(f.field_name.clone()),
                    )
                    .into_any_element(),
            );
        }
        let header_row = h_flex().gap_1().children(header_cells);

        // 表格主体：每行是一个时间，每列是一个场地。
        let mut rows: Vec<AnyElement> = Vec::new();
        for (row, label) in labels.iter().enumerate() {
            let mut cells: Vec<AnyElement> = vec![
                div().w(px(52.)).h(px(22.)).text_color(muted).child(label.clone()).into_any_element(),
            ];
            for col in 0..self.fields.len() {
                let field = &self.fields[col];
                let price = field.cells.get(row).map(|c| c.price).unwrap_or(field.price);
                let picked = self.grid_cells.contains(&(col, row));
                // 不按接口的格况着色：放号前接口不返回（或返回不可信的）格况，
                // 一律显示成统一的可预选样式，只有选中态用主题色高亮。
                let (fill, line, text) = if picked {
                    (primary, primary, primary_foreground)
                } else {
                    (bg, border, foreground)
                };
                let cell = div()
                    .id(("cell", row * 64 + col))
                    .flex_1()
                    .min_w(px(0.))
                    .h(px(22.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_sm()
                    .border_1()
                    .border_color(line)
                    .bg(fill)
                    .text_color(text)
                    .when(!enabled, |this| this.opacity(0.5))
                    .child(if price > 0 { format!("¥{price}") } else { String::new() })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if enabled {
                            this.toggle_grid_cell(col, row);
                            cx.notify();
                        }
                    }));
                cells.push(cell.into_any_element());
            }
            rows.push(h_flex().gap_1().children(cells).into_any_element());
        }

        let table: AnyElement = if step1_ok && !self.fields.is_empty() {
            div()
                .relative()
                .border_1()
                .border_color(border)
                .rounded_md()
                .p_1()
                .max_h(px(320.))
                .child(
                    div()
                        .id("grid")
                        .max_h(px(320.))
                        .overflow_y_scroll()
                        .track_scroll(&self.grid_scroll)
                        .child(v_flex().gap_1().child(header_row).children(rows)),
                )
                // 右侧常驻竖向滚动条，覆盖在表格之上。
                .child(
                    div().absolute().inset_0().child(
                        Scrollbar::vertical(&self.grid_scroll)
                            .mode(ScrollbarMode::Always)
                            .viewport_from_layout(),
                    ),
                )
                .into_any_element()
        } else {
            div().text_color(muted).child("请先在顶部获取场地列表").into_any_element()
        };

        let summary = match self.grid_target() {
            Some((col, start, end)) => {
                let name = self.fields.get(col).map(|f| f.field_name.clone()).unwrap_or_default();
                format!(
                    "已选：{} {} - {}（{} 个半小时），合计 ¥{}",
                    name,
                    start,
                    end,
                    self.grid_cells.len(),
                    self.grid_total()
                )
            }
            None => "点格子预选时段：同一场地可连选多个半小时，再点一次取消".to_string(),
        };

        // 第三步：下单参数与提交。
        let params = h_flex()
            .gap_2()
            .child(div().flex_1().child(Self::date_display("日期（由顶部下拉决定）", &self.selected_date, muted)))
            .child(div().flex_1().child(Self::run_at_field(&self.run_at_input, enabled, cx)))
            .child(div().flex_1().child(Self::labeled("最大轮数", &self.rounds_input, enabled)));

        let actions = h_flex()
            .gap_2()
            .child(
                Button::new("grid-book")
                    .primary()
                    .label("下单")
                    .loading(self.booking)
                    .disabled(!enabled)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.on_grid_order_click(window, cx);
                        cx.notify();
                    })),
            )
            .child(
                Button::new("grid-cancel")
                    .outline()
                    .label("取消下单")
                    .disabled(!self.booking)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.cancel.store(true, Ordering::Relaxed);
                        this.log("正在取消…".to_string());
                        cx.notify();
                    })),
            );

        let step2 = step_card(
            border,
            muted,
            "第二步：在表格中点选要预订的时段",
            if step1_ok { "进行中" } else { "未解锁" },
            step1_ok,
            v_flex().gap_2().child(table).child(div().text_color(muted).child(summary)),
        );

        let step3 = step_card(
            border,
            muted,
            "第三步：设置下单时间与轮数并下单",
            if self.booking { "下单中…" } else if step1_ok { "进行中" } else { "未解锁" },
            step1_ok,
            v_flex()
                .gap_2()
                .child(params)
                .child(div().text_color(muted).child("点击“下单”后会弹出订单信息，确认后才会真正提交"))
                .child(actions),
        );

        v_flex()
            .gap_2()
            .child(step2)
            .child(step3)
            .into_any_element()
    }

    /// 底部调试日志。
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
            // 自适应高度：占满窗口剩余空间，窗口拉大时随之变高；至少保留 130px。
            .flex_1()
            .min_h(px(130.))
            .border_1()
            .border_color(border)
            .rounded_md()
            // 日志区底色用灰色，与 #F5F5F5 的窗体背景区分开。
            .bg(rgb(0xE5E5E5))
            .p_2()
            .gap_1()
            .child(div().font_semibold().child("调试日志"))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        v_flex()
                            .id("log")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.log_scroll)
                            .children(lines),
                    )
                    // 右侧常驻竖向滚动条，覆盖在日志区之上。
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

impl Render for VenueApp {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 先把主题里的颜色拷贝成独立局部变量（Hsla 是 Copy），
        // 让 `cx` 的不可变借用在此结束，后面 render_grid(cx) 才能可变借用。
        let (border, muted, bg, danger, success, warning, popover) = {
            let theme = cx.theme();
            (
                theme.border,
                theme.muted_foreground,
                theme.background,
                theme.danger,
                theme.success,
                theme.warning,
                theme.popover,
            )
        };

        let busy = self.loading_fields || self.booking;
        let step1_ok = self.step1_ok(cx) && !self.fields.is_empty();
        let fetch_state = if step1_ok {
            "已完成"
        } else if self.loading_fields {
            "验证中…"
        } else {
            "进行中"
        };
        let fetch_status: AnyElement = match &self.fetch_status {
            Some((ok, text)) if step1_ok == *ok => {
                div().text_color(if *ok { muted } else { danger }).child(text.clone()).into_any_element()
            }
            _ => div()
                .text_color(muted)
                .child("输入 token 并选择日期后点击“获取场地列表”，接口正常返回后才能点选时段")
                .into_any_element(),
        };

        // ---- 第一步：token、日期下拉与获取场地列表 ----
        let header = step_card(
            border,
            muted,
            "第一步：选择日期、输入 token、获取场地列表",
            fetch_state,
            true,
            v_flex()
                .gap_2()
                .child(
                    h_flex()
                        .gap_2()
                        .child(div().flex_1().child(Input::new(&self.token_input).mask_toggle().disabled(busy)))
                        .child(
                            div()
                                .w(px(200.))
                                .child(Select::new(&self.date_select).w_full().disabled(busy)),
                        )
                        .child(
                            Button::new("fetch")
                                .primary()
                                .label("获取场地列表")
                                .loading(self.loading_fields)
                                .disabled(busy)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.on_fetch(window, cx);
                                    cx.notify();
                                })),
                        ),
                )
                .child(fetch_status),
        );

        v_flex()
            .size_full()
            .bg(bg)
            .p_3()
            .gap_2()
            .child(header)
            .child(
                div()
                    .id("content")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    // 内容至少铺满可视区高度，这样底部的日志区 flex_1 才能向上占满剩余空间。
                    .child(
                        v_flex()
                            .gap_2()
                            .min_h_full()
                            .child(self.render_grid(cx))
                            .child(self.render_logs(cx)),
                    ),
            )
            .children(self.hint.as_ref().map(|hint| {
                let color = match hint.kind {
                    HintKind::Success => success,
                    HintKind::Warning => warning,
                    HintKind::Error => danger,
                };
                // 铺满整个窗口的透明图层，把提示卡片摆在正中央。
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .max_w(px(540.))
                            .px_4()
                            .py_3()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(color)
                            .bg(popover)
                            .text_color(color)
                            .shadow(vec![
                                BoxShadow::new(px(0.), px(10.), hsla(0., 0., 0., 0.12))
                                    .blur_radius(px(7.5))
                                    .spread_radius(px(-3.)),
                            ])
                            .child(hint.text.clone()),
                    )
            }))
    }
}
