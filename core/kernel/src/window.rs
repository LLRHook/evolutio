use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
use tao::window::WindowBuilder;
#[cfg(target_os = "linux")]
use wry::WebViewBuilderExtUnix;
use wry::{NewWindowResponse, WebViewBuilder};

use crate::{AppState, WindowController};

#[derive(Debug, Clone)]
pub enum WindowCommand {
    Navigate(String),
    OpenExternal(String),
}

pub struct NativeWindowController {
    proxy: EventLoopProxy<WindowCommand>,
}

impl WindowController for NativeWindowController {
    fn open_keeper_url(&self, url: String) -> bool {
        self.proxy.send_event(WindowCommand::Navigate(url)).is_ok()
    }

    fn open_play_url(&self, url: String) -> bool {
        self.proxy.send_event(WindowCommand::Navigate(url)).is_ok()
    }

    fn open_external_url(&self, url: String) -> bool {
        self.proxy
            .send_event(WindowCommand::OpenExternal(url))
            .is_ok()
    }
}

const RECOVERY_SHORTCUT_SCRIPT: &str = r#"(function () {
  window.addEventListener("keydown", function (e) {
    if ((e.ctrlKey || e.metaKey) && e.shiftKey && e.key === "Backspace") {
      e.preventDefault();
      if (window.ipc && typeof window.ipc.postMessage === "function") {
        window.ipc.postMessage("recover");
      }
    }
  }, true);
})();"#;

/// Runs the native tao + wry event loop on the main thread.
/// Must be called on the main thread.
pub fn run_native_window<F>(initial_recover: bool, boot_servers: F) -> Result<(), String>
where
    F: FnOnce(Arc<dyn WindowController>) -> Result<(Arc<AppState>, String, String), String>,
{
    let event_loop = EventLoopBuilder::<WindowCommand>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    let controller: Arc<dyn WindowController> = Arc::new(NativeWindowController {
        proxy: proxy.clone(),
    });

    let (state, play_url, recovery_url) = boot_servers(controller)?;

    let play_origin = state.play_guard.expected_origin();
    let keeper_origin = state.keeper_guard.expected_origin();
    let initial_url = if initial_recover {
        recovery_url
    } else {
        play_url
    };

    let on_keeper = Arc::new(AtomicBool::new(initial_recover));

    let window = WindowBuilder::new()
        .with_title("Evolutio")
        .with_inner_size(LogicalSize::new(1120.0, 760.0))
        .build(&event_loop)
        .map_err(|e| format!("failed creating window: {e}"))?;

    let nav_play_origin = play_origin.clone();
    let nav_keeper_origin = keeper_origin.clone();
    let nav_on_keeper = on_keeper.clone();
    let nav_proxy = proxy.clone();

    let new_win_on_keeper = on_keeper.clone();
    let new_win_proxy = proxy.clone();

    let ipc_state = state.clone();
    let ipc_proxy = proxy.clone();

    let builder = WebViewBuilder::new()
        .with_url(&initial_url)
        .with_initialization_script(RECOVERY_SHORTCUT_SCRIPT)
        .with_navigation_handler(move |url: String| {
            if is_origin_url(&url, &nav_play_origin) {
                nav_on_keeper.store(false, Ordering::Relaxed);
                return true;
            }
            if is_origin_url(&url, &nav_keeper_origin) {
                nav_on_keeper.store(true, Ordering::Relaxed);
                return true;
            }
            // External links may open in the system browser only from keeper pages.
            if nav_on_keeper.load(Ordering::Relaxed)
                && (url.starts_with("https://") || url.starts_with("http://"))
            {
                let _ = nav_proxy.send_event(WindowCommand::OpenExternal(url));
            }
            false
        })
        .with_new_window_req_handler(move |url: String, _features| {
            if new_win_on_keeper.load(Ordering::Relaxed)
                && (url.starts_with("https://") || url.starts_with("http://"))
            {
                let _ = new_win_proxy.send_event(WindowCommand::OpenExternal(url));
            }
            NewWindowResponse::Deny
        })
        .with_ipc_handler(move |req| {
            if req.body().trim() == "recover" {
                let url = ipc_state.keeper_auth_url("recovery");
                let _ = ipc_proxy.send_event(WindowCommand::Navigate(url));
            }
        });

    #[cfg(target_os = "linux")]
    let webview = {
        use tao::platform::unix::WindowExtUnix;
        let vbox = window
            .default_vbox()
            .ok_or_else(|| "GTK default vbox unavailable".to_string())?;
        builder
            .build_gtk(vbox)
            .map_err(|e| format!("failed creating webview: {e}"))?
    };

    #[cfg(not(target_os = "linux"))]
    let webview = builder
        .build(&window)
        .map_err(|e| format!("failed creating webview: {e}"))?;

    let ev_keeper_origin = keeper_origin;
    let ev_on_keeper = on_keeper;

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;

        match event {
            Event::UserEvent(WindowCommand::Navigate(url)) => {
                let is_k = is_origin_url(&url, &ev_keeper_origin);
                ev_on_keeper.store(is_k, Ordering::Relaxed);
                if let Err(e) = webview.load_url(&url) {
                    tracing::warn!("webview navigation failed: {e}");
                }
            }
            Event::UserEvent(WindowCommand::OpenExternal(url)) => {
                let _ = open::that(url);
            }
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                *control_flow = ControlFlow::Exit;
            }
            _ => {}
        }
    });
}

fn is_origin_url(url: &str, origin: &str) -> bool {
    if url == origin {
        return true;
    }
    url.strip_prefix(origin)
        .is_some_and(|rest| rest.starts_with('/') || rest.starts_with('?') || rest.starts_with('#'))
}
