use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
use tao::platform::run_return::EventLoopExtRunReturn;
use tao::window::{Window, WindowBuilder};
#[cfg(target_os = "linux")]
use wry::WebViewBuilderExtUnix;
use wry::{NewWindowResponse, ProxyConfig, ProxyEndpoint, WebView, WebViewBuilder};

use crate::{AppState, WindowController};

#[derive(Debug, Clone)]
pub enum WindowCommand {
    Navigate(String),
    Recreate(String),
    OpenExternal(String),
    ExitForRelaunch,
    ExitClean,
    HealthPing(std::sync::mpsc::SyncSender<()>),
}

pub struct NativeWindowController {
    proxy: EventLoopProxy<WindowCommand>,
}

impl WindowController for NativeWindowController {
    fn open_keeper_url(&self, url: String) -> bool {
        self.proxy.send_event(WindowCommand::Navigate(url)).is_ok()
    }

    fn recreate_play_url(&self, url: String) -> bool {
        self.proxy.send_event(WindowCommand::Recreate(url)).is_ok()
    }

    fn open_external_url(&self, url: String) -> bool {
        self.proxy
            .send_event(WindowCommand::OpenExternal(url))
            .is_ok()
    }

    fn exit_for_relaunch(&self) -> bool {
        self.proxy
            .send_event(WindowCommand::ExitForRelaunch)
            .is_ok()
    }

    fn ping_window_loop(&self) -> bool {
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        if self
            .proxy
            .send_event(WindowCommand::HealthPing(tx))
            .is_err()
        {
            return false;
        }
        rx.recv_timeout(std::time::Duration::from_secs(2)).is_ok()
    }
}

pub struct NativeBootInfo {
    pub state: Arc<AppState>,
    pub play_url: String,
    pub recovery_url: String,
    pub proxy_port: Option<u16>,
    pub data_dir: PathBuf,
    pub on_close_save: Box<dyn Fn() + Send + 'static>,
}

/// Runs the native tao + wry event loop on the main thread, returning cleanly when the window
/// closes or requests a core-switch relaunch (never calling `std::process::exit` directly).
pub fn run_native_window<F>(initial_recover: bool, boot_servers: F) -> Result<(), String>
where
    F: FnOnce(Arc<dyn WindowController>) -> Result<NativeBootInfo, String>,
{
    let mut event_loop = EventLoopBuilder::<WindowCommand>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    let controller: Arc<dyn WindowController> = Arc::new(NativeWindowController {
        proxy: proxy.clone(),
    });

    let boot = boot_servers(controller)?;
    let state = boot.state;
    let play_origin = state.play_guard.expected_origin();
    let keeper_origin = state.keeper_guard.expected_origin();
    let proxy_port = boot.proxy_port;
    let data_dir = boot.data_dir;
    let on_close_save = boot.on_close_save;

    let initial_url = if initial_recover {
        boot.recovery_url
    } else {
        boot.play_url
    };

    let window = WindowBuilder::new()
        .with_title("Evolutio")
        .with_inner_size(LogicalSize::new(1120.0, 760.0))
        .build(&event_loop)
        .map_err(|e| format!("failed creating window: {e}"))?;

    // B17: Handle Ctrl/Cmd+Shift+Backspace natively outside the webview process so it works
    // when the inner game iframe has focus AND while the page is stuck in an endless loop.
    #[cfg(target_os = "linux")]
    install_linux_recovery_shortcut(&window, state.clone(), proxy.clone());

    #[cfg(any(target_os = "macos", target_os = "windows"))]
    let _native_menu = install_native_menu(&window, state.clone(), proxy.clone());

    // Set when the window is told to show a page, and again when a page really loads: the Back
    // button of a mouse moves between the game and Keeper without asking the kernel.
    let show: Arc<dyn Fn(&str) + Send + Sync> = {
        let (state, play, keeper) = (state.clone(), play_origin.clone(), keeper_origin.clone());
        Arc::new(move |url: &str| {
            let is_keeper = is_origin_url(url, &keeper);
            if is_keeper || is_origin_url(url, &play) {
                state.keeper_shown.store(is_keeper, Ordering::Relaxed);
            }
        })
    };
    show(&initial_url);
    let mut webview: Option<WebView> = Some(create_webview(
        &window,
        &initial_url,
        &play_origin,
        &keeper_origin,
        proxy_port,
        &data_dir,
        show.clone(),
    )?);

    let mut closing = false;
    event_loop.run_return(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;

        match event {
            Event::UserEvent(WindowCommand::Navigate(url)) => {
                show(&url);
                if let Some(ref wv) = webview
                    && let Err(e) = wv.load_url(&url)
                {
                    tracing::warn!("webview navigation failed: {e}");
                }
            }
            Event::UserEvent(WindowCommand::Recreate(url)) => {
                tracing::info!("recreating native webview");
                show(&url);
                // B3 / B5 / B17: Destroy the stuck/broken webview process and create a fresh one.
                drop(webview.take());
                #[cfg(target_os = "linux")]
                clear_linux_vbox(&window);
                match create_webview(
                    &window,
                    &url,
                    &play_origin,
                    &keeper_origin,
                    proxy_port,
                    &data_dir,
                    show.clone(),
                ) {
                    Ok(new_wv) => {
                        webview = Some(new_wv);
                        #[cfg(target_os = "linux")]
                        show_linux_vbox(&window);
                    }
                    Err(e) => {
                        tracing::error!("failed recreating webview: {e}");
                    }
                }
            }
            Event::UserEvent(WindowCommand::OpenExternal(url)) => {
                let _ = open::that(url);
            }
            Event::UserEvent(WindowCommand::HealthPing(tx)) => {
                let _ = tx.send(());
            }
            Event::UserEvent(WindowCommand::ExitForRelaunch)
            | Event::UserEvent(WindowCommand::ExitClean) => {
                closing = true;
                crate::core_rebuild::signal_core_closed();
                drop(webview.take());
                *control_flow = ControlFlow::Exit;
            }
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                closing = true;
                (on_close_save)();
                crate::core_rebuild::signal_core_closed();
                drop(webview.take());
                *control_flow = ControlFlow::Exit;
            }
            // Quit from the menu or with Cmd+Q on macOS ends the program without closing the window
            // first. Save and say goodbye here as well.
            Event::LoopDestroyed if !closing => {
                closing = true;
                (on_close_save)();
                crate::core_rebuild::signal_core_closed();
            }
            _ => {}
        }
    });
    Ok(())
}

fn create_webview(
    window: &Window,
    url: &str,
    play_origin: &str,
    keeper_origin: &str,
    proxy_port: Option<u16>,
    data_dir: &Path,
    show: Arc<dyn Fn(&str) + Send + Sync>,
) -> Result<WebView, String> {
    let nav_play = play_origin.to_string();
    let nav_keeper = keeper_origin.to_string();

    #[cfg(target_os = "windows")]
    let mut web_context = wry::WebContext::new(Some(data_dir.join("webview")));
    #[cfg(not(target_os = "windows"))]
    let _ = data_dir;

    #[cfg(target_os = "windows")]
    let mut builder = WebViewBuilder::new_with_web_context(&mut web_context);
    #[cfg(not(target_os = "windows"))]
    let mut builder = WebViewBuilder::new();

    // B15 / B18: Keep zero browser storage between runs (evo.save is the only persistence).
    builder = builder.with_incognito(true);

    // B15: Route non-loopback traffic through our local refusing proxy where wry supports it.
    if let Some(port) = proxy_port {
        builder = builder.with_proxy_config(ProxyConfig::Http(ProxyEndpoint {
            host: "127.0.0.1".to_string(),
            port: port.to_string(),
        }));
    }

    // B16: Navigation handler allows ONLY play or keeper origins; never opens external links!
    builder = builder
        .with_url(url)
        .with_navigation_handler(move |target: String| {
            is_origin_url(&target, &nav_play) || is_origin_url(&target, &nav_keeper)
        })
        .with_on_page_load_handler(move |_, url| show(&url))
        .with_new_window_req_handler(|_target: String, _features| NewWindowResponse::Deny);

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

    #[cfg(target_os = "windows")]
    let webview = builder.build(window).map_err(|e| {
        let msg = e.to_string();
        if msg.to_ascii_lowercase().contains("webview2")
            || msg.to_ascii_lowercase().contains("edge")
            || msg.to_ascii_lowercase().contains("loader")
        {
            "Evolutio needs the Microsoft Edge WebView2 Runtime to open its window. Install it from https://developer.microsoft.com/microsoft-edge/webview2/ and open Evolutio again.".to_string()
        } else {
            format!("Evolutio could not open its window: {msg}")
        }
    })?;

    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    let webview = builder
        .build(window)
        .map_err(|e| format!("Evolutio could not open its window: {e}"))?;

    Ok(webview)
}

/// Shows a small native message box when Evolutio cannot start in native window mode
/// (e.g. already open, newer data folder, or missing WebView2 on Windows).
/// Never runs if `EVOLUTIO_NO_DIALOG=1` is set.
pub fn show_startup_error(title: &str, message: &str) {
    if std::env::var("EVOLUTIO_NO_DIALOG")
        .ok()
        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
    {
        return;
    }

    #[cfg(target_os = "linux")]
    {
        use gtk::prelude::{DialogExt, GtkWindowExt};
        if gtk::init().is_ok() {
            let dialog = gtk::MessageDialog::new(
                None::<&gtk::Window>,
                gtk::DialogFlags::MODAL,
                gtk::MessageType::Error,
                gtk::ButtonsType::Ok,
                message,
            );
            dialog.set_title(title);
            dialog.run();
            dialog.close();
        }
    }

    #[cfg(target_os = "windows")]
    {
        use std::ffi::c_void;
        #[link(name = "user32")]
        unsafe extern "system" {
            fn MessageBoxW(
                hwnd: *mut c_void,
                lp_text: *const u16,
                lp_caption: *const u16,
                u_type: u32,
            ) -> i32;
        }
        const MB_OK: u32 = 0x0000_0000;
        const MB_ICONERROR: u32 = 0x0000_0010;
        let text_w: Vec<u16> = message.encode_utf16().chain(std::iter::once(0)).collect();
        let title_w: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                text_w.as_ptr(),
                title_w.as_ptr(),
                MB_OK | MB_ICONERROR,
            );
        }
    }

    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("/usr/bin/osascript")
            .args([
                "-e",
                "on run argv",
                "-e",
                "display alert (item 1 of argv) message (item 2 of argv) as critical buttons {\"OK\"} default button \"OK\"",
                "-e",
                "end run",
                "--",
                title,
                message,
            ])
            .status();
    }
}

#[cfg(target_os = "linux")]
fn install_linux_recovery_shortcut(
    window: &Window,
    state: Arc<AppState>,
    proxy: EventLoopProxy<WindowCommand>,
) {
    use gtk::gdk::{ModifierType, keys};
    use gtk::glib::Propagation;
    use gtk::prelude::WidgetExt;
    use tao::platform::unix::WindowExtUnix;

    let gtk_win = window.gtk_window();
    gtk_win.connect_key_press_event(move |_, ev| {
        let mods = ev.state();
        let has_ctrl_shift =
            mods.contains(ModifierType::CONTROL_MASK) && mods.contains(ModifierType::SHIFT_MASK);
        if has_ctrl_shift && ev.keyval() == keys::constants::BackSpace {
            tracing::info!("native recovery shortcut triggered");
            let url = state.keeper_page_url("recovery");
            let _ = proxy.send_event(WindowCommand::Recreate(url));
            return Propagation::Stop;
        }
        Propagation::Proceed
    });
}

#[cfg(target_os = "linux")]
fn clear_linux_vbox(window: &Window) {
    use gtk::prelude::ContainerExt;
    use tao::platform::unix::WindowExtUnix;
    if let Some(vbox) = window.default_vbox() {
        for child in vbox.children() {
            vbox.remove(&child);
        }
    }
}

#[cfg(target_os = "linux")]
fn show_linux_vbox(window: &Window) {
    use gtk::prelude::WidgetExt;
    use tao::platform::unix::WindowExtUnix;
    if let Some(vbox) = window.default_vbox() {
        vbox.show_all();
    }
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn install_native_menu(
    window: &Window,
    state: Arc<AppState>,
    proxy: EventLoopProxy<WindowCommand>,
) -> Option<muda::Menu> {
    #[cfg(target_os = "macos")]
    use muda::PredefinedMenuItem;
    use muda::accelerator::{Accelerator, Code, Modifiers};
    use muda::{Menu, MenuEvent, MenuId, MenuItem, Submenu};

    let menu = Menu::new();

    #[cfg(target_os = "macos")]
    {
        let app_menu = Submenu::new("Evolutio", true);
        let _ = app_menu.append(&PredefinedMenuItem::quit(None));
        let _ = menu.append(&app_menu);

        // macOS Edit menu so Cmd+C / Cmd+V / Cmd+X / Cmd+A work in keeper input fields.
        let edit_menu = Submenu::new("Edit", true);
        let _ = edit_menu.append_items(&[
            &PredefinedMenuItem::undo(None),
            &PredefinedMenuItem::redo(None),
            &PredefinedMenuItem::separator(),
            &PredefinedMenuItem::cut(None),
            &PredefinedMenuItem::copy(None),
            &PredefinedMenuItem::paste(None),
            &PredefinedMenuItem::select_all(None),
        ]);
        let _ = menu.append(&edit_menu);
    }

    let recover_id = MenuId::new("evolutio-recover");
    #[cfg(target_os = "macos")]
    let accel = Accelerator::new(Modifiers::SUPER | Modifiers::SHIFT, Code::Backspace);
    #[cfg(target_os = "windows")]
    let accel = Accelerator::new(Modifiers::CONTROL | Modifiers::SHIFT, Code::Backspace);

    let recover_item = MenuItem::with_id(recover_id.clone(), "Recovery", true, Some(accel));
    let tools_menu = Submenu::new("Keeper", true);
    let _ = tools_menu.append(&recover_item);
    let _ = menu.append(&tools_menu);

    #[cfg(target_os = "macos")]
    {
        let _ = window;
        menu.init_for_nsapp();
    }
    #[cfg(target_os = "windows")]
    {
        use tao::platform::windows::WindowExtWindows;
        unsafe {
            let _ = menu.init_for_hwnd(window.hwnd());
        }
    }

    MenuEvent::set_event_handler(Some(Arc::new(move |ev: MenuEvent| {
        if ev.id == recover_id {
            tracing::info!("native recovery shortcut triggered");
            let url = state.keeper_page_url("recovery");
            let _ = proxy.send_event(WindowCommand::Recreate(url));
        }
    })));

    Some(menu)
}

fn is_origin_url(url: &str, origin: &str) -> bool {
    if url == origin {
        return true;
    }
    url.strip_prefix(origin)
        .is_some_and(|rest| rest.starts_with('/') || rest.starts_with('?') || rest.starts_with('#'))
}
