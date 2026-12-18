//! 场馆预订桌面工具（Rust + GPUI）。

mod app;
mod auto;
mod booking;
mod client;
mod config;
mod crypto;
mod grid;
mod order;
mod py_config;
mod root;
mod slots;

use gpui_kit::component::Theme;
use gpui_kit::*;

/// 全局字体与配色：Courier New / 13px / 文字 #333333 / 背景 #F5F5F5。
fn apply_style(cx: &mut App) {
    Theme::update(cx, |theme| {
        theme.font_family = "Courier New".into();
        theme.mono_font_family = "Courier New".into();
        theme.font_size = px(13.);
        theme.mono_font_size = px(13.);
        theme.colors.foreground = rgb(0x333333).into();
        theme.colors.background = rgb(0xF5F5F5).into();
    });
}

/// 程序标题。
const APP_TITLE: &str = "东莞市滨江体育公园*订场";

/// macOS：把 Dock 图标设为仓库中的 `doc/ydj-logo.png`。
///
/// GPUI 的 `WindowOptions::icon` 只对 X11 生效，macOS 需要在运行期通过 AppKit 的
/// `NSApplication.setApplicationIconImage:` 设置；图标字节在编译期嵌入二进制。
#[cfg(target_os = "macos")]
fn set_macos_app_icon() {
    use objc2::AnyThread as _;
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSImage};
    use objc2_foundation::NSData;

    let png = include_bytes!("../../doc/ydj-logo.png");
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let Some(image) = NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(png)) else {
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    // SAFETY: 当前处于主线程，且 image 是构造成功的 NSImage。
    unsafe { app.setApplicationIconImage(Some(&image)) };
}

/// 打开主窗口并把它激活到前台；返回是否打开成功。
fn open_main_window(cx: &mut App) -> bool {
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(1080.), px(800.)), cx))),
        titlebar: Some(TitlebarOptions {
            title: Some(APP_TITLE.into()),
            ..Default::default()
        }),
        ..Default::default()
    };
    let opened = gpui_kit::open_window(options, cx, |window, cx| {
        window.set_window_title(APP_TITLE);
        cx.new(|cx| root::RootApp::new(window, cx))
    })
    .is_ok();
    if opened {
        cx.activate(true);
        #[cfg(target_os = "macos")]
        set_macos_app_icon();
    }
    opened
}

fn main() {
    let application = gpui_kit::application();
    // macOS 上关闭最后一个窗口不会退出进程（QuitMode 默认 Explicit），此时点击 Dock
    // 图标只会收到 reopen 回调；若不注册，进程仍活着但再也打不开窗口。
    application.on_reopen(|cx| {
        if cx.windows().is_empty() {
            open_main_window(cx);
        } else {
            cx.activate(true);
        }
    });
    application.run(|cx| {
        gpui_kit::init(cx);
        apply_style(cx);
        assert!(open_main_window(cx), "打开窗口失败");
    });
}
