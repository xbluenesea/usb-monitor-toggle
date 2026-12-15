//! Tray app that turns external monitors on/off (Windows only).
//!
//! Menu: "ON" when external monitors are off, "OFF" when they are on. Quit restores them.

// GUI subsystem: no console window when launched normally.
#![windows_subsystem = "windows"]

mod display;
mod state;

use std::time::{Duration, Instant};
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, MB_ICONERROR, MB_OK, MSG, MessageBoxW, PM_REMOVE, PeekMessageW,
    TranslateMessage,
};
use windows::core::{HSTRING, w};

const TOGGLE_ID: &str = "toggle";
const QUIT_ID: &str = "quit";

fn show_error(msg: &str) {
    state::log(&format!("ERROR: {msg}"));
    unsafe {
        MessageBoxW(
            Some(HWND::default()),
            &HSTRING::from(msg),
            w!("usb-monitor-toggle"),
            MB_OK | MB_ICONERROR,
        );
    }
}

/// Tray icon from the embedded power PNG, fitted into a square 32x32 canvas.
/// `off` = true gives a grayscale, half-transparent version (monitors are off).
fn load_icon(off: bool) -> Icon {
    const S: u32 = 32;
    let src = image::load_from_memory_with_format(
        include_bytes!("../assets/power.png"),
        image::ImageFormat::Png,
    )
    .expect("embedded icon decodes")
    .to_rgba8();

    // Keep the aspect ratio, center on a transparent square canvas.
    let (w, h) = src.dimensions();
    let scale = S as f32 / w.max(h) as f32;
    let (nw, nh) = (
        ((w as f32 * scale).round() as u32).clamp(1, S),
        ((h as f32 * scale).round() as u32).clamp(1, S),
    );
    let scaled = image::imageops::resize(&src, nw, nh, image::imageops::FilterType::Lanczos3);
    let mut canvas = image::RgbaImage::new(S, S);
    image::imageops::overlay(
        &mut canvas,
        &scaled,
        ((S - nw) / 2) as i64,
        ((S - nh) / 2) as i64,
    );

    let mut rgba = canvas.into_raw();
    if off {
        for px in rgba.chunks_exact_mut(4) {
            let gray = (0.299 * px[0] as f32 + 0.587 * px[1] as f32 + 0.114 * px[2] as f32) as u8;
            px[0] = gray;
            px[1] = gray;
            px[2] = gray;
            px[3] /= 2;
        }
    }
    Icon::from_rgba(rgba, S, S).expect("valid icon")
}

/// Turn back on the monitors recorded in the state file and clear it.
fn restore_saved() -> Result<(), String> {
    let st = state::load();
    if st.disabled.is_empty() {
        return Ok(());
    }
    state::log(&format!("restore: enabling {:?}", st.disabled));
    display::enable_keys(&st.disabled)?;
    state::save(&state::State::default())
}

/// Turn off external monitors if on, or turn them back on if we turned them off.
fn toggle_monitors() -> Result<(), String> {
    let st = state::load();
    if !st.disabled.is_empty() {
        return restore_saved();
    }
    let keys = display::disable_externals()?;
    if keys.is_empty() {
        return Err("끌 외장 모니터를 찾지 못했습니다.".into());
    }
    state::save(&state::State { disabled: keys })
}

/// What the menu should show right now.
enum Status {
    /// We turned the monitors off. Menu offers "ON".
    Off,
    /// External monitors are on. Menu offers "OFF".
    On,
    /// No external monitors present.
    NoExternal,
}

fn current_status() -> Result<Status, String> {
    if !state::load().disabled.is_empty() {
        return Ok(Status::Off);
    }
    let topo = display::topology()?;
    Ok(if topo.external_active.is_empty() {
        Status::NoExternal
    } else {
        Status::On
    })
}

struct App {
    tray: TrayIcon,
    toggle: MenuItem,
    icon_on: Icon,
    icon_off: Icon,
    last_status: Option<u8>,
}

impl App {
    fn refresh(&mut self) {
        let status = match current_status() {
            Ok(s) => s,
            Err(e) => {
                self.toggle.set_text("상태 확인 실패");
                self.toggle.set_enabled(false);
                self.tray.set_tooltip(Some(format!("오류: {e}"))).ok();
                return;
            }
        };
        let (text, enabled, tooltip, icon, key) = match status {
            Status::Off => ("ON", true, "외장 모니터: OFF", &self.icon_off, 0u8),
            Status::On => ("OFF", true, "외장 모니터: ON", &self.icon_on, 1u8),
            Status::NoExternal => ("외장 모니터 없음", false, "외장 모니터 없음", &self.icon_on, 2u8),
        };
        self.toggle.set_text(text);
        self.toggle.set_enabled(enabled);
        if self.last_status != Some(key) {
            self.tray.set_tooltip(Some(tooltip)).ok();
            self.tray.set_icon(Some(icon.clone())).ok();
            self.last_status = Some(key);
        }
    }

    fn on_toggle(&mut self) {
        state::log("menu: toggle");
        if let Err(e) = toggle_monitors() {
            show_error(&e);
        }
        self.refresh();
    }
}

fn pump_messages() {
    unsafe {
        let mut msg = MSG::default();
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--toggle") {
        // Test hook: perform one toggle without the tray UI, result goes to app.log.
        state::log("cli: --toggle");
        if let Err(e) = toggle_monitors() {
            state::log(&format!("cli toggle error: {e}"));
        }
        return;
    }
    state::log("startup");

    // Recover from a previous run that left monitors off, then register autostart.
    if let Err(e) = restore_saved() {
        show_error(&e);
    }
    let _ = state::ensure_autostart();

    let toggle = MenuItem::with_id(TOGGLE_ID, "ON", true, None);
    let quit = MenuItem::with_id(QUIT_ID, "종료", true, None);
    let menu = Menu::new();
    menu.append_items(&[&toggle, &PredefinedMenuItem::separator(), &quit])
        .expect("menu items");

    let icon_on = load_icon(false);
    let icon_off = load_icon(true);
    let tray = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(true)
        .with_tooltip("usb-monitor-toggle")
        .with_icon(icon_on.clone())
        .build()
        .expect("tray icon");

    let mut app = App {
        tray,
        toggle,
        icon_on,
        icon_off,
        last_status: None,
    };
    app.refresh();

    let mut last_refresh = Instant::now();
    loop {
        pump_messages();
        let mut quit_requested = false;
        while let Ok(event) = MenuEvent::receiver().try_recv() {
            state::log(&format!("menu event: {}", event.id.0));
            match event.id.0.as_str() {
                TOGGLE_ID => app.on_toggle(),
                QUIT_ID => quit_requested = true,
                _ => {}
            }
        }
        if quit_requested {
            state::log("menu: quit");
            if let Err(e) = restore_saved() {
                show_error(&e);
            }
            break;
        }
        if last_refresh.elapsed() >= Duration::from_secs(1) {
            app.refresh();
            last_refresh = Instant::now();
        }
        std::thread::sleep(Duration::from_millis(30));
    }
}
