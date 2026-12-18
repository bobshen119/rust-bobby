//! 主窗口外壳：把「定场模式」与「自动抢单」拆成两个并行的 Tab。
//!
//! 两个 Tab 各自持有独立的界面状态、后台任务与日志（[`VenueApp`] / [`AutoTab`]），
//! 这里只负责切换显示，不参与任何业务流程。

use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{ActiveTheme, WindowExt, h_flex, v_flex};
use gpui_kit::*;

use crate::app::VenueApp;
use crate::auto::AutoTab;

/// Tab 序号：自动抢单（`py_auto_bill` 的流程图形化），位于首位且默认选中。
const TAB_AUTO: usize = 0;
/// Tab 序号：定场模式（沿用原有网格定场流程）。
const TAB_GRID: usize = 1;

/// 主视图：顶部 Tab 栏 + 当前 Tab 内容。
pub struct RootApp {
    active: usize,
    grid: Entity<VenueApp>,
    auto: Entity<AutoTab>,
}

impl RootApp {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let grid = cx.new(|cx| VenueApp::new(window, cx));
        let auto = cx.new(|cx| AutoTab::new(window, cx));
        // 点关闭按钮先弹确认框，确认后才退出程序（macOS 上关闭窗口默认只是隐藏窗口）。
        window.on_window_should_close(cx, |window, cx| {
            window.open_alert_dialog(cx, |dialog, _, _| {
                dialog
                    .title("退出程序")
                    .description("确定要退出吗？正在进行的抢单会立即停止。")
                    .confirm()
                    .ok_text("退出")
                    .cancel_text("取消")
                    .on_ok(|_, _, cx| {
                        cx.quit();
                        true
                    })
            });
            false
        });
        Self { active: TAB_AUTO, grid, auto }
    }
}

impl Render for RootApp {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (bg, border) = {
            let theme = cx.theme();
            (theme.background, theme.border)
        };
        let entity = cx.entity();
        let tabs = TabBar::new("root-tabs")
            .selected_index(self.active)
            .on_click(move |index, _window, cx| {
                let index = *index;
                entity.update(cx, |this, cx| {
                    if this.active != index {
                        this.active = index;
                        cx.notify();
                    }
                });
            })
            .child(Tab::new().label("自动抢单"))
            .child(Tab::new().label("定场模式"));

        let body: AnyElement = if self.active == TAB_GRID {
            self.grid.clone().into_any_element()
        } else {
            self.auto.clone().into_any_element()
        };

        v_flex()
            .size_full()
            .bg(bg)
            .child(
                h_flex()
                    .px_3()
                    .pt_2()
                    .border_b_1()
                    .border_color(border)
                    .child(tabs),
            )
            .child(div().flex_1().min_h_0().child(body))
    }
}
