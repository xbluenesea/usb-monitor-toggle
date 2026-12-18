//! Tray app that puts all monitors to sleep (Windows only).
//!
//! - OFF: all monitors go to power-save.
//! - Any input wakes them; the tray then shows "ON" for 30 seconds.
//!   Pressing ON in that window keeps the monitors awake. Otherwise they sleep again.

// GUI subsystem: no console window when launched normally.
#![windows_subsystem = "windows"]

mod support;

use std::time::{Duration, Instant};
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, HWND_BROADCAST, MSG, PM_REMOVE, PeekMessageW, SendMessageW,
    TranslateMessage,
};

const TOGGLE_ID: &str = "toggle";
const QUIT_ID: &str = "quit";
/// Time the user has to press ON after the monitors wake up.
const ON_WINDOW: Duration = Duration::from_secs(30);

const WM_SYSCOMMAND: u32 = 0x0112;
const SC_MONITORPOWER: usize = 0xF170;
const MONITOR_OFF: isize = 2;

/// Tick of the last input event seen by Windows.
fn last_input_tick() -> u32 {
    let mut info = LASTINPUTINFO {
        cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    unsafe {
        let _ = GetLastInputInfo(&mut info);
    }
    info.dwTime
}

/// Put every monitor into power-save mode.
fn sleep_monitors() {
    unsafe {
        SendMessageW(
            HWND_BROADCAST,
            WM_SYSCOMMAND,
            Some(WPARAM(SC_MONITORPOWER)),
            Some(LPARAM(MONITOR_OFF)),
        );
    }
}

/// Tray icon from the embedded power PNG, fitted into a square 32x32 canvas.
/// `off` = true gives a grayscale, half-transparent version (monitors are asleep).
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

enum Mode {
    /// Monitors are awake; menu offers "OFF" (sleep them).
    Awake,
    /// Monitors are asleep. `baseline` is the last-input tick at the moment of sleeping;
    /// any change means the user provided input and the monitors woke up.
    Asleep { baseline: u32 },
    /// Woke up by input; waiting for "ON" until `deadline`.
    Pending { deadline: Instant },
}

struct App {
    tray: TrayIcon,
    toggle: MenuItem,
    icon_on: Icon,
    icon_off: Icon,
    mode: Mode,
    shown_seconds: Option<u64>,
}

impl App {
    fn set_mode(&mut self, mode: Mode) {
        self.mode = mode;
        self.shown_seconds = None;
        self.refresh_ui();
    }

    /// Update menu label, icon and tooltip for the current mode.
    fn refresh_ui(&mut self) {
        match self.mode {
            Mode::Awake => {
                self.toggle.set_text("OFF");
                self.tray.set_icon(Some(self.icon_on.clone())).ok();
                self.tray.set_tooltip(Some("모니터 ON")).ok();
            }
            Mode::Asleep { .. } => {
                self.toggle.set_text("ON");
                self.tray.set_icon(Some(self.icon_off.clone())).ok();
                self.tray.set_tooltip(Some("모니터 절전 중")).ok();
            }
            Mode::Pending { deadline } => {
                let left = deadline
                    .saturating_duration_since(Instant::now())
                    .as_secs()
                    + 1;
                self.toggle.set_text("ON");
                self.tray.set_icon(Some(self.icon_on.clone())).ok();
                if self.shown_seconds != Some(left) {
                    self.tray
                        .set_tooltip(Some(format!("{left}초 안에 ON을 누르세요")))
                        .ok();
                    self.shown_seconds = Some(left);
                }
            }
        }
    }

    fn on_menu(&mut self) {
        match self.mode {
            Mode::Awake => {
                support::log("menu: OFF -> sleep");
                sleep_monitors();
                self.set_mode(Mode::Asleep {
                    baseline: last_input_tick(),
                });
            }
            Mode::Asleep { .. } | Mode::Pending { .. } => {
                support::log("menu: ON -> awake");
                self.set_mode(Mode::Awake);
            }
        }
    }

    /// Called every tick: detect wake-up and enforce the ON window.
    fn tick(&mut self) {
        match self.mode {
            Mode::Awake => {}
            Mode::Asleep { baseline } => {
                if last_input_tick() != baseline {
                    support::log("input detected: monitors awake, waiting for ON");
                    self.set_mode(Mode::Pending {
                        deadline: Instant::now() + ON_WINDOW,
                    });
                }
            }
            Mode::Pending { deadline } => {
                if Instant::now() >= deadline {
                    support::log("ON not pressed in time: sleeping again");
                    sleep_monitors();
                    self.set_mode(Mode::Asleep {
                        baseline: last_input_tick(),
                    });
                } else {
                    self.refresh_ui();
                }
            }
        }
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
    support::log("startup");
    let _ = support::ensure_autostart();

    let toggle = MenuItem::with_id(TOGGLE_ID, "OFF", true, None);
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
        mode: Mode::Awake,
        shown_seconds: None,
    };
    app.refresh_ui();

    loop {
        pump_messages();
        let mut quit_requested = false;
        while let Ok(event) = MenuEvent::receiver().try_recv() {
            match event.id.0.as_str() {
                TOGGLE_ID => app.on_menu(),
                QUIT_ID => quit_requested = true,
                _ => {}
            }
        }
        if quit_requested {
            support::log("menu: quit");
            break;
        }
        app.tick();
        std::thread::sleep(Duration::from_millis(100));
    }
}
