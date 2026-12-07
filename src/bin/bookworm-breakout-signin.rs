//! `bookworm-breakout-signin <address>`: Amazon's sign-in in a window of its own, as the Audible
//! app shows it. When the sign-in lands on its last page, the window prints that page's address on
//! stdout and exits 0, before the page shows. Closing the window exits 1; no window or web view
//! here exits 2, and the caller falls back to the browser. A program of its own, so the main
//! window and the command line never load the web view's libraries.
#![cfg_attr(windows, windows_subsystem = "windows")]
use bookworm_breakout::{audible, platform};
use std::{
    io::Write,
    process::{ExitCode, exit},
};
use tao::{
    dpi::LogicalSize,
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder},
    window::WindowBuilder,
};
use wry::{NewWindowResponse, PageLoadEvent, WebViewBuilder};

const LANDED: i32 = 0;
const CLOSED: i32 = 1;
const UNAVAILABLE: u8 = 2;

fn main() -> ExitCode {
    let Some(address) = std::env::args().nth(1).filter(|a| audible::is_sign_in_page(a)) else {
        eprintln!("usage: bookworm-breakout-signin <Amazon sign-in address>");
        return ExitCode::from(UNAVAILABLE);
    };
    #[cfg(target_os = "linux")]
    {
        let set = |name| std::env::var_os(name).is_some_and(|v| !v.is_empty());
        if !set("DISPLAY") && !set("WAYLAND_DISPLAY") {
            return ExitCode::from(UNAVAILABLE);
        }
        // WebKitGTK's DMA-BUF renderer draws a blank window on some drivers and in a
        // Chromebook's Linux; the user's own choice wins.
        if std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_none() {
            // SAFETY: no other thread has started yet.
            unsafe { std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1") };
        }
    }
    let event_loop = EventLoopBuilder::<String>::with_user_event().build();
    let window = WindowBuilder::new()
        .with_title("Sign in to Audible - Bookworm Breakout")
        .with_inner_size(LogicalSize::new(480.0, 760.0))
        .build(&event_loop);
    let Ok(window) = window else {
        return ExitCode::from(UNAVAILABLE);
    };
    let (caught, loaded) = (event_loop.create_proxy(), event_loop.create_proxy());
    let builder = WebViewBuilder::new()
        .with_url(&address)
        // Nothing kept on disk: each sign-in starts clean, whichever account was here last.
        .with_incognito(true)
        .with_navigation_handler(move |url| {
            if audible::is_landing(&url) {
                let _ = caught.send_event(url);
                return false;
            }
            true
        })
        .with_on_page_load_handler(move |event, url| {
            if matches!(event, PageLoadEvent::Started) && audible::is_landing(&url) {
                let _ = loaded.send_event(url);
            }
        })
        // Help pages and the like open in the user's own browser, not in a window with no way back.
        .with_new_window_req_handler(|url, _| {
            if url.starts_with("https://") {
                platform::open_url(&url);
            }
            NewWindowResponse::Deny
        });
    #[cfg(target_os = "linux")]
    let webview = {
        use tao::platform::unix::WindowExtUnix;
        use wry::WebViewBuilderExtUnix;
        match window.default_vbox() {
            Some(vbox) => builder.build_gtk(vbox),
            None => return ExitCode::from(UNAVAILABLE),
        }
    };
    #[cfg(not(target_os = "linux"))]
    let webview = builder.build(&window);
    let Ok(webview) = webview else {
        return ExitCode::from(UNAVAILABLE);
    };
    event_loop.run(move |event, _, flow| {
        *flow = ControlFlow::Wait;
        let _keep = &webview;
        match event {
            Event::UserEvent(url) => {
                // The address holds a one-time code: it goes to the caller only.
                let mut out = std::io::stdout().lock();
                let printed = writeln!(out, "{url}").and_then(|()| out.flush());
                exit(if printed.is_ok() {
                    LANDED
                } else {
                    i32::from(UNAVAILABLE)
                });
            }
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => exit(CLOSED),
            _ => {}
        }
    })
}
