//! shellf: the Windows app. M0 scaffold: opens an empty window to prove the build works.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(windows)]
mod scaffold {
    use gpui::{
        App, Application, Bounds, Context, KeyBinding, Window, WindowBounds, WindowOptions,
        actions, div, prelude::*, px, rgb, size,
    };

    actions!(shellf, [LockNow]);

    struct Root;

    impl Render for Root {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgb(0x1e1e2e))
                .text_color(rgb(0xcdd6f4))
                .child(shellf_core::APP_NAME)
        }
    }

    pub fn run() {
        Application::new().run(|cx: &mut App| {
            cx.bind_keys([KeyBinding::new("ctrl-shift-l", LockNow, None)]);
            let bounds = Bounds::centered(None, size(px(1200.), px(760.)), cx);
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    ..Default::default()
                },
                |_, cx| cx.new(|_| Root),
            )
            .expect("open the main window");
            cx.activate(true);
        });
    }
}

#[cfg(windows)]
fn main() {
    scaffold::run();
}

#[cfg(not(windows))]
fn main() {
    eprintln!(
        "{} is a Windows application. Build it with --target x86_64-pc-windows-msvc.",
        shellf_core::APP_NAME
    );
    std::process::exit(1);
}
