//! The window: Win32, drawn with Direct2D and DirectWrite from rustyfiles'
//! look. No child controls, so every part follows the palette.

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use windows::core::{w, Interface, BOOL, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP};
use windows::Win32::Graphics::Direct3D11::{D3D11CreateDevice, ID3D11Device, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION};
use windows::Win32::Graphics::DirectComposition::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::Graphics::Gdi::{InvalidateRect, ScreenToClient, ValidateRect};
use windows_numerics::Vector2;
use windows::Win32::Security::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::clean::{Cleaner, Done};
use crate::icons::Icon;
use crate::look::{theme_arg, Color, Look, Material, Theme, Wash};
use crate::model::{App, Confidence, Finding, Report};

const WM_WORKER: u32 = WM_APP + 1;
const WM_MOUSELEAVE: u32 = 0x02A3;
const TIMER_LOOK: usize = 1;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn d2d(c: Color) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r: c.r, g: c.g, b: c.b, a: c.a }
}

#[derive(Clone, Copy, Debug, Default)]
struct Rect {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl Rect {
    fn new(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect { x, y, w, h }
    }
    fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && py >= self.y && px < self.x + self.w && py < self.y + self.h
    }
    fn d2d(&self) -> D2D_RECT_F {
        D2D_RECT_F { left: self.x, top: self.y, right: self.x + self.w, bottom: self.y + self.h }
    }
    fn inset(&self, d: f32) -> Rect {
        Rect::new(self.x + d, self.y + d, self.w - 2.0 * d, self.h - 2.0 * d)
    }
    fn right(&self) -> f32 {
        self.x + self.w
    }
    fn bottom(&self) -> f32 {
        self.y + self.h
    }
}

/// What a click on a spot does.
#[derive(Clone, Debug, PartialEq)]
enum Action {
    Select(usize),
    Toggle(usize),
    /// Ticks or unticks every finding in a group of the current page.
    ToggleGroup(Vec<usize>, bool),
    /// Ticks a program for the batch uninstall.
    Tick(usize),
    UntickAll,
    Batch,
    Page(Page),
    RegScan,
    RegClean,
    RegFilter(Option<String>),
    Clean { skip_uninstaller: bool },
    Elevate,
    OpenBackups,
    Back,
    Search,
}

struct Hit {
    rect: Rect,
    action: Action,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    Programs,
    Registry,
}

enum Msg {
    Apps(Vec<App>),
    Icons(HashMap<String, Icon>),
    Progress(String),
    /// A batch uninstall's results, one entry per program, and the backups' folder.
    Batched(Vec<(String, Vec<Done>)>, PathBuf),
    Registry(Vec<Finding>),
    Scanned(Report),
    Cleaned(Vec<Done>, PathBuf),
}

#[derive(PartialEq)]
enum Phase {
    Idle,
    Scanning,
    Cleaning,
    Done,
}

struct Fonts {
    regular: IDWriteTextFormat,
    regular_right: IDWriteTextFormat,
    semibold: IDWriteTextFormat,
    small: IDWriteTextFormat,
    small_right: IDWriteTextFormat,
    small_wrap: IDWriteTextFormat,
    title: IDWriteTextFormat,
    heading: IDWriteTextFormat,
}

/// The devices behind a see-through window: Direct3D for the swap chain,
/// Direct2D on it, DirectComposition to show it. Made before the window.
struct CompDevice {
    d3d: ID3D11Device,
    dxgi: IDXGIDevice,
    d2d_device: ID2D1Device,
    dcomp: IDCompositionDevice,
}

enum Gfx {
    /// Plain: Direct2D straight onto the window, opaque. Also the fallback.
    Hwnd { rt: ID2D1HwndRenderTarget, brush: ID2D1SolidColorBrush },
    /// A swap chain with alpha, composed by DirectComposition: the window's
    /// material (or HyperGlass) shows through wherever the drawing is translucent.
    Comp { ctx: ID2D1DeviceContext, swap: IDXGISwapChain1, _target: IDCompositionTarget, _visual: IDCompositionVisual, brush: ID2D1SolidColorBrush },
}

struct State {
    hwnd: HWND,
    look: Look,
    look_path: Option<PathBuf>,
    look_mtime: Option<SystemTime>,
    scale: f32,
    d2d: ID2D1Factory,
    dwrite: IDWriteFactory,
    comp: Option<CompDevice>,
    gfx: Option<Gfx>,
    glass_on: bool,
    glass_running: bool,
    glass_failed: bool,
    fonts: Option<Fonts>,
    apps: Vec<App>,
    icons: HashMap<String, Icon>,
    bitmaps: HashMap<String, ID2D1Bitmap>,
    /// Programs ticked for a batch uninstall, by uninstall key (two can share a name).
    ticked: BTreeSet<String>,
    confirm_batch: bool,
    batch_done: Vec<(String, Vec<Done>)>,
    filtered: Vec<usize>,
    query: String,
    selected: Option<usize>,
    report: Option<Report>,
    checked: Vec<bool>,
    page: Page,
    reg_findings: Vec<Finding>,
    reg_checked: Vec<bool>,
    reg_filter: Option<String>,
    reg_scanned: bool,
    phase: Phase,
    done: Vec<Done>,
    backup_dir: Option<PathBuf>,
    confirm: Option<bool>,
    status: String,
    list_scroll: f32,
    detail_scroll: f32,
    detail_height: f32,
    hits: Vec<Hit>,
    hover: Option<usize>,
    mouse: (f32, f32),
    pressed: Option<usize>,
    tracking: bool,
    elevated: bool,
    inbox: Arc<Mutex<Vec<Msg>>>,
}

pub fn run(args: &[String]) -> i32 {
    // A windowed program has nowhere to print a crash: keep it in a file next to the backups.
    std::panic::set_hook(Box::new(|info| {
        if let Some(dir) = crate::clean::data_dir() {
            let _ = std::fs::create_dir_all(&dir);
            let _ = std::fs::write(dir.join("crash.log"), format!("{info}\n"));
        }
        message_box(&format!("RustyCleaner stopped because of an error:\n\n{info}"));
    }));
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let Ok(d2d) = D2D1CreateFactory::<ID2D1Factory>(D2D1_FACTORY_TYPE_SINGLE_THREADED, None) else {
            return message_box("RustyCleaner needs Direct2D, which this Windows could not start.");
        };
        let Ok(dwrite) = DWriteCreateFactory::<IDWriteFactory>(DWRITE_FACTORY_TYPE_SHARED) else {
            return message_box("RustyCleaner needs DirectWrite, which this Windows could not start.");
        };

        let exe = std::env::current_exe().unwrap_or_default();
        let look_path = crate::look::look_path(&exe);
        let look_mtime = look_path.as_deref().and_then(|p| p.metadata().ok()?.modified().ok());
        let look = look_path
            .as_deref()
            .and_then(Look::load)
            .unwrap_or_else(|| Look::plain(theme_arg(args).unwrap_or_else(system_theme)));

        let comp = comp_device(&d2d);
        let ex_style = if comp.is_some() { WS_EX_NOREDIRECTIONBITMAP } else { WINDOW_EX_STYLE::default() };
        let hinstance: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        let class = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wndproc),
            hInstance: hinstance,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: w!("RustyCleanerWindow"),
            ..Default::default()
        };
        RegisterClassW(&class);

        let dpi = GetDpiForSystem() as f32 / 96.0;
        let state = Box::new(State {
            hwnd: HWND::default(),
            look,
            look_path,
            look_mtime,
            scale: dpi,
            d2d,
            dwrite,
            comp,
            gfx: None,
            glass_on: false,
            glass_running: false,
            glass_failed: false,
            fonts: None,
            apps: Vec::new(),
            filtered: Vec::new(),
            query: String::new(),
            selected: None,
            report: None,
            checked: Vec::new(),
            page: Page::Programs,
            reg_findings: Vec::new(),
            reg_checked: Vec::new(),
            reg_filter: None,
            reg_scanned: false,
            phase: Phase::Idle,
            done: Vec::new(),
            backup_dir: None,
            confirm: None,
            status: "Reading the list of installed programs...".into(),
            list_scroll: 0.0,
            detail_scroll: 0.0,
            detail_height: 0.0,
            hits: Vec::new(),
            hover: None,
            mouse: (-1.0, -1.0),
            pressed: None,
            tracking: false,
            elevated: is_elevated(),
            inbox: Arc::new(Mutex::new(Vec::new())),
            icons: HashMap::new(),
            bitmaps: HashMap::new(),
            ticked: BTreeSet::new(),
            confirm_batch: false,
            batch_done: Vec::new(),
        });
        let hwnd = CreateWindowExW(
            ex_style,
            w!("RustyCleanerWindow"),
            w!("RustyCleaner"),
            WS_OVERLAPPEDWINDOW,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            (1040.0 * dpi) as i32,
            (700.0 * dpi) as i32,
            None,
            None,
            Some(hinstance),
            Some(Box::into_raw(state) as *const _),
        );
        let Ok(hwnd) = hwnd else { return message_box("RustyCleaner could not open its window.") };
        let _ = ShowWindow(hwnd, SW_SHOW);
        if let Some(s) = state_of(hwnd) {
            if s.glass_on {
                rf_glass::shown(hwnd.0 as isize);
            }
        }

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        msg.wParam.0 as i32
    }
}

/// Direct3D (the GPU, else the WARP software renderer), Direct2D on it and
/// DirectComposition. None on a Windows without them: the window is then opaque.
fn comp_device(d2d: &ID2D1Factory) -> Option<CompDevice> {
    unsafe {
        let mut d3d: Option<ID3D11Device> = None;
        for driver in [D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP] {
            if D3D11CreateDevice(None, driver, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, None, D3D11_SDK_VERSION, Some(&mut d3d), None, None).is_ok() && d3d.is_some() {
                break;
            }
            d3d = None;
        }
        let d3d = d3d?;
        let dxgi: IDXGIDevice = d3d.cast().ok()?;
        let f1: ID2D1Factory1 = d2d.cast().ok()?;
        let d2d_device = f1.CreateDevice(&dxgi).ok()?;
        let dcomp: IDCompositionDevice = DCompositionCreateDevice(&dxgi).ok()?;
        Some(CompDevice { d3d, dxgi, d2d_device, dcomp })
    }
}

/// Points the Direct2D context at the swap chain's back buffer.
unsafe fn bind_target(ctx: &ID2D1DeviceContext, swap: &IDXGISwapChain1) -> Option<()> {
    let surface: IDXGISurface = swap.GetBuffer(0).ok()?;
    let props = D2D1_BITMAP_PROPERTIES1 {
        pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
        dpiX: 96.0,
        dpiY: 96.0,
        bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
        colorContext: std::mem::ManuallyDrop::new(None),
    };
    let bitmap = ctx.CreateBitmapFromDxgiSurface(&surface, Some(&props)).ok()?;
    ctx.SetTarget(&bitmap);
    Some(())
}

fn message_box(text: &str) -> i32 {
    unsafe {
        MessageBoxW(None, PCWSTR(wide(text).as_ptr()), w!("RustyCleaner"), MB_OK | MB_ICONERROR);
    }
    1
}

/// Windows' own light/dark choice, for a start without rustyfiles.
fn system_theme() -> Theme {
    let light = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER)
        .open_subkey("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize")
        .and_then(|k| k.get_value::<u32, _>("AppsUseLightTheme"))
        .unwrap_or(0);
    if light == 1 { Theme::Light } else { Theme::Dark }
}

fn is_elevated() -> bool {
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let mut info = TOKEN_ELEVATION::default();
        let mut len = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut info as *mut _ as *mut _),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(token);
        ok && info.TokenIsElevated != 0
    }
}

unsafe fn state_of(hwnd: HWND) -> Option<&'static mut State> {
    let p = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut State;
    p.as_mut()
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_NCCREATE {
        let cs = lparam.0 as *const CREATESTRUCTW;
        let state = (*cs).lpCreateParams as *mut State;
        (*state).hwnd = hwnd;
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, state as isize);
        (*state).on_create();
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let Some(s) = state_of(hwnd) else { return DefWindowProcW(hwnd, msg, wparam, lparam) };
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            s.paint();
            let _ = ValidateRect(Some(hwnd), None);
            LRESULT(0)
        }
        WM_SIZE => {
            let (w, h) = ((lparam.0 & 0xFFFF) as u32, ((lparam.0 >> 16) & 0xFFFF) as u32);
            let ok = match &s.gfx {
                Some(Gfx::Hwnd { rt, .. }) => rt.Resize(&D2D_SIZE_U { width: w, height: h }).is_ok(),
                Some(Gfx::Comp { ctx, swap, .. }) if w > 0 && h > 0 => {
                    ctx.SetTarget(None::<&ID2D1Image>);
                    swap.ResizeBuffers(0, w, h, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0)).is_ok() && bind_target(ctx, swap).is_some()
                }
                _ => true,
            };
            if !ok {
                s.gfx = None;
                s.bitmaps.clear();
            }
            s.repaint();
            LRESULT(0)
        }
        WM_DPICHANGED => {
            s.scale = (wparam.0 & 0xFFFF) as f32 / 96.0;
            s.fonts = None;
            let r = &*(lparam.0 as *const RECT);
            let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
            LRESULT(0)
        }
        WM_GETMINMAXINFO => {
            let mmi = &mut *(lparam.0 as *mut MINMAXINFO);
            mmi.ptMinTrackSize.x = (720.0 * s.scale) as i32;
            mmi.ptMinTrackSize.y = (480.0 * s.scale) as i32;
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let (x, y) = ((lparam.0 & 0xFFFF) as i16 as f32, ((lparam.0 >> 16) & 0xFFFF) as i16 as f32);
            if !s.tracking {
                let mut t = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                let _ = TrackMouseEvent(&mut t);
                s.tracking = true;
            }
            s.mouse = (x, y);
            let hit = s.hit_at(x, y);
            if hit != s.hover {
                s.hover = hit;
                s.repaint();
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            s.tracking = false;
            s.mouse = (-1.0, -1.0);
            if s.hover.is_some() {
                s.hover = None;
                s.repaint();
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let (x, y) = ((lparam.0 & 0xFFFF) as i16 as f32, ((lparam.0 >> 16) & 0xFFFF) as i16 as f32);
            s.pressed = s.hit_at(x, y);
            let _ = SetFocus(Some(hwnd));
            s.repaint();
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let (x, y) = ((lparam.0 & 0xFFFF) as i16 as f32, ((lparam.0 >> 16) & 0xFFFF) as i16 as f32);
            let hit = s.hit_at(x, y);
            let pressed = s.pressed.take();
            if let Some(h) = hit.filter(|_| hit == pressed) {
                if let Some(action) = s.hits.get(h).map(|h| h.action.clone()) {
                    s.act(action);
                }
            }
            s.repaint();
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) & 0xFFFF) as u16 as i16 as f32 / 120.0;
            let mut pt = POINT { x: (lparam.0 & 0xFFFF) as i16 as i32, y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32 };
            let _ = ScreenToClient(hwnd, &mut pt);
            s.scroll(pt.x as f32, pt.y as f32, delta);
            LRESULT(0)
        }
        WM_SETCURSOR => {
            if (lparam.0 & 0xFFFF) as u32 == HTCLIENT {
                let hand = s.hover.and_then(|h| s.hits.get(h)).is_some_and(|h| !matches!(h.action, Action::Search));
                let cursor = LoadCursorW(None, if hand { IDC_HAND } else { IDC_ARROW }).ok();
                SetCursor(cursor);
                return LRESULT(1);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_CHAR => {
            let c = wparam.0 as u32;
            match c {
                8 => {
                    s.query.pop();
                }
                27 => s.query.clear(),
                c if c >= 32 => {
                    if let Some(ch) = char::from_u32(c) {
                        s.query.push(ch);
                    }
                }
                _ => return LRESULT(0),
            }
            s.filter();
            s.repaint();
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let key = VIRTUAL_KEY(wparam.0 as u16);
            if key == VK_DOWN || key == VK_UP {
                let pos = s.selected.and_then(|sel| s.filtered.iter().position(|&i| i == sel));
                let next = match (pos, key) {
                    (Some(p), k) if k == VK_DOWN => (p + 1).min(s.filtered.len().saturating_sub(1)),
                    (Some(p), _) => p.saturating_sub(1),
                    (None, _) => 0,
                };
                if let Some(&i) = s.filtered.get(next) {
                    s.act(Action::Select(i));
                }
            }
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == TIMER_LOOK {
                s.check_look();
                s.check_glass();
            }
            LRESULT(0)
        }
        WM_WORKER => {
            s.drain_inbox();
            LRESULT(0)
        }
        WM_DESTROY => {
            if s.glass_on {
                rf_glass::detach(hwnd.0 as isize);
                s.glass_on = false;
            }
            PostQuitMessage(0);
            LRESULT(0)
        }
        WM_NCDESTROY => {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            drop(Box::from_raw(s as *mut State));
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

impl State {
    fn on_create(&mut self) {
        self.apply_title_bar();
        self.apply_material();
        unsafe {
            SetTimer(Some(self.hwnd), TIMER_LOOK, 1000, None);
        }
        let inbox = self.inbox.clone();
        let hwnd = self.hwnd.0 as isize;
        std::thread::spawn(move || {
            let apps = crate::apps::installed();
            post(&inbox, hwnd, Msg::Apps(apps));
        });
    }

    /// The title bar in the theme's colours (Windows 11; older Windows ignores it).
    fn apply_title_bar(&self) {
        unsafe {
            let dark = BOOL(self.look.dark() as i32);
            let _ = DwmSetWindowAttribute(self.hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark as *const _ as *const _, 4);
            let caption = self.look.palette.window.colorref();
            let _ = DwmSetWindowAttribute(self.hwnd, DWMWA_CAPTION_COLOR, &caption as *const _ as *const _, 4);
            let text = self.look.palette.text.colorref();
            let _ = DwmSetWindowAttribute(self.hwnd, DWMWA_TEXT_COLOR, &text as *const _ as *const _, 4);
        }
    }

    /// The material in use: what the file says, if this Windows can show it.
    fn material(&self) -> Material {
        match self.look.material {
            _ if self.comp.is_none() => Material::Solid,
            Material::Glass if self.glass_failed => Material::Acrylic,
            m => m,
        }
    }

    /// Puts the window's material on: Mica, Mica Alt or Acrylic through DWM,
    /// HyperGlass through rustyfiles' engine (Acrylic while it starts).
    fn apply_material(&mut self) {
        let m = self.material();
        let hwnd = self.hwnd.0 as isize;
        if m == Material::Glass {
            if self.glass_on {
                rf_glass::set_dark(hwnd, self.look.dark());
            } else {
                self.glass_on = rf_glass::attach(hwnd, self.look.dark());
                self.glass_running = false;
            }
            if let Some(g) = self.look.glass {
                rf_glass::set_look(rf_glass::LookParams { frost: g[0] as f32, tint: g[1] as f32, refraction: g[2] as f32, saturation: g[3] as f32 });
            }
        } else if self.glass_on {
            rf_glass::detach(hwnd);
            self.glass_on = false;
            self.glass_running = false;
        }
        let backdrop = match m {
            Material::Mica => DWMSBT_MAINWINDOW,
            Material::MicaAlt => DWMSBT_TABBEDWINDOW,
            Material::Acrylic => DWMSBT_TRANSIENTWINDOW,
            Material::Glass if self.glass_running => DWMSBT_NONE,
            Material::Glass => DWMSBT_TRANSIENTWINDOW,
            Material::Solid => DWMSBT_NONE,
        };
        unsafe {
            let d = if m == Material::Solid { 0 } else { -1 };
            let margins = MARGINS { cxLeftWidth: d, cxRightWidth: d, cyTopHeight: d, cyBottomHeight: d };
            let _ = DwmExtendFrameIntoClientArea(self.hwnd, &margins);
            let _ = DwmSetWindowAttribute(self.hwnd, DWMWA_SYSTEMBACKDROP_TYPE, &backdrop as *const _ as *const _, 4);
        }
    }

    /// Follows the glass engine: Acrylic until it runs, Acrylic again if it fails.
    fn check_glass(&mut self) {
        if !self.glass_on {
            return;
        }
        match rf_glass::state(self.hwnd.0 as isize) {
            rf_glass::GlassState::Running if !self.glass_running => {
                self.glass_running = true;
                self.apply_material();
                self.repaint();
            }
            rf_glass::GlassState::Failed(_) | rf_glass::GlassState::Off => {
                self.glass_on = false;
                self.glass_running = false;
                self.glass_failed = true;
                self.apply_material();
                self.repaint();
            }
            _ => {}
        }
    }

    /// Whether the window is see-through, and the colours of its big surfaces.
    fn surfaces(&self) -> (bool, Wash) {
        let p = &self.look.palette;
        let opaque = Wash { window: p.window, sidebar: p.sidebar, content: p.content, card: p.card };
        if !matches!(self.gfx, Some(Gfx::Comp { .. })) {
            return (false, opaque);
        }
        match self.material() {
            Material::Solid => (false, opaque),
            Material::Glass if self.glass_running => (true, self.look.glass_wash()),
            _ => (true, self.look.wash),
        }
    }

    fn repaint(&self) {
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    /// Reloads look.json when rustyfiles has written a new one.
    fn check_look(&mut self) {
        let Some(path) = &self.look_path else { return };
        let mtime = path.metadata().ok().and_then(|m| m.modified().ok());
        if mtime == self.look_mtime {
            return;
        }
        self.look_mtime = mtime;
        if let Some(look) = Look::load(path) {
            if look != self.look {
                self.look = look;
                self.fonts = None;
                self.apply_title_bar();
                self.apply_material();
                self.repaint();
            }
        }
    }

    fn drain_inbox(&mut self) {
        let msgs: Vec<Msg> = std::mem::take(&mut *self.inbox.lock().unwrap());
        for m in msgs {
            match m {
                Msg::Apps(apps) => {
                    let key = self.selected.and_then(|i| self.apps.get(i)).map(|a| a.registry_key.clone());
                    self.apps = apps;
                    self.selected = key.and_then(|k| self.apps.iter().position(|a| a.registry_key.eq_ignore_ascii_case(&k)));
                    self.ticked.retain(|k| self.apps.iter().any(|a| &a.registry_key == k));
                    // Icons for the programs that have none yet, read off the window's thread.
                    let missing: Vec<App> = self.apps.iter().filter(|a| !self.icons.contains_key(&a.registry_key)).cloned().collect();
                    if !missing.is_empty() {
                        let inbox = self.inbox.clone();
                        let hwnd = self.hwnd.0 as isize;
                        let size = (self.row_h() * 0.6).round() as u32;
                        std::thread::spawn(move || post(&inbox, hwnd, Msg::Icons(crate::icons::load_all(&missing, size.clamp(16, 64)))));
                    }
                    if self.report.is_none() && self.phase == Phase::Idle {
                        self.status = format!("{} programs installed. Pick one to see what it leaves behind.", self.apps.len());
                    }
                    self.filter();
                }
                Msg::Icons(icons) => {
                    self.icons.extend(icons);
                }
                Msg::Progress(text) => {
                    self.status = text;
                }
                Msg::Batched(results, dir) => {
                    let (ok, failed) = results.iter().flat_map(|(_, d)| d).fold((0, 0), |(o, f), d| if d.ok { (o + 1, f) } else { (o, f + 1) });
                    self.status = format!("{} programs done: {ok} items removed, {failed} failed. Backups are in {}.", results.len(), dir.display());
                    self.batch_done = results;
                    self.done.clear();
                    self.backup_dir = Some(dir);
                    self.ticked.clear();
                    self.report = None;
                    self.selected = None;
                    self.phase = Phase::Done;
                    self.detail_scroll = 0.0;
                    let inbox = self.inbox.clone();
                    let hwnd = self.hwnd.0 as isize;
                    std::thread::spawn(move || post(&inbox, hwnd, Msg::Apps(crate::apps::installed())));
                }
                Msg::Registry(findings) => {
                    if self.phase == Phase::Scanning && self.page == Page::Registry {
                        let gone = findings.iter().filter(|f| f.confidence != Confidence::Check).count();
                        self.status = if findings.is_empty() {
                            "Nothing found: every checked entry points at something that exists.".into()
                        } else {
                            format!("{gone} entries point at something that is gone, {} to check. Untick anything you want to keep.", findings.len() - gone)
                        };
                        self.reg_checked = findings.iter().map(|f| f.confidence != Confidence::Check).collect();
                        self.reg_findings = findings;
                        self.reg_scanned = true;
                        self.phase = Phase::Idle;
                        self.detail_scroll = 0.0;
                    }
                }
                Msg::Scanned(report) => {
                    if self.phase == Phase::Scanning {
                        self.checked = report.findings.iter().map(|f| f.confidence != Confidence::Check).collect();
                        self.status = describe(&report);
                        self.report = Some(report);
                        self.phase = Phase::Idle;
                        self.detail_scroll = 0.0;
                    }
                }
                Msg::Cleaned(done, dir) => {
                    let failed = done.iter().filter(|d| !d.ok).count();
                    self.status = if failed == 0 {
                        format!("{} items removed. Backups are in {}.", done.len(), dir.display())
                    } else {
                        format!("{} removed, {} failed.{}", done.len() - failed, failed, if self.elevated { "" } else { " Items that need administrator rights are left alone; use Run as administrator above." })
                    };
                    self.done = done;
                    self.backup_dir = Some(dir);
                    self.phase = Phase::Done;
                    self.detail_scroll = 0.0;
                    // The program list has changed: read it again.
                    let inbox = self.inbox.clone();
                    let hwnd = self.hwnd.0 as isize;
                    std::thread::spawn(move || post(&inbox, hwnd, Msg::Apps(crate::apps::installed())));
                }
            }
        }
        self.repaint();
    }

    /// The registry findings' categories (the part of the reason before the colon), with counts.
    fn reg_categories(&self) -> Vec<(String, usize)> {
        let mut cats: Vec<(String, usize)> = Vec::new();
        for f in &self.reg_findings {
            let c = f.reason.split(':').next().unwrap_or("Other").to_string();
            match cats.iter_mut().find(|(n, _)| *n == c) {
                Some((_, n)) => *n += 1,
                None => cats.push((c, 1)),
            }
        }
        cats.sort();
        cats
    }

    fn reg_category_of(f: &Finding) -> &str {
        f.reason.split(':').next().unwrap_or("Other")
    }

    fn start_registry_scan(&mut self) {
        self.phase = Phase::Scanning;
        self.confirm = None;
        self.done.clear();
        self.status = "Reading the registry...".into();
        let inbox = self.inbox.clone();
        let hwnd = self.hwnd.0 as isize;
        std::thread::spawn(move || post(&inbox, hwnd, Msg::Registry(crate::registry::scan())));
    }

    fn filter(&mut self) {
        let q = self.query.to_lowercase();
        self.filtered = (0..self.apps.len()).filter(|&i| q.is_empty() || self.apps[i].name.to_lowercase().contains(&q)).collect();
        self.list_scroll = 0.0;
    }

    fn hit_at(&self, x: f32, y: f32) -> Option<usize> {
        self.hits.iter().rposition(|h| h.rect.contains(x, y))
    }

    fn scroll(&mut self, x: f32, y: f32, delta: f32) {
        let (list, detail) = self.panes();
        let step = 48.0 * self.scale * delta;
        if list.contains(x, y) {
            let rows = if self.page == Page::Registry { self.reg_categories().len() + 1 } else { self.filtered.len() };
            let max = (rows as f32 * self.row_h() - list.h + 8.0 * self.scale).max(0.0);
            self.list_scroll = (self.list_scroll - step).clamp(0.0, max);
        } else if detail.contains(x, y) {
            let max = (self.detail_height - detail.h).max(0.0);
            self.detail_scroll = (self.detail_scroll - step).clamp(0.0, max);
        }
        self.repaint();
    }

    fn act(&mut self, action: Action) {
        match action {
            Action::Select(i) => {
                if self.phase == Phase::Cleaning {
                    return;
                }
                self.batch_done.clear();
                self.selected = Some(i);
                self.report = None;
                self.done.clear();
                self.confirm = None;
                self.phase = Phase::Scanning;
                self.status = format!("Looking for what {} leaves behind...", self.apps[i].name);
                let app = self.apps[i].clone();
                let apps = self.apps.clone();
                let inbox = self.inbox.clone();
                let hwnd = self.hwnd.0 as isize;
                std::thread::spawn(move || {
                    let report = crate::scan::scan(&app, &apps);
                    post(&inbox, hwnd, Msg::Scanned(report));
                });
            }
            Action::Toggle(i) => {
                let list = if self.page == Page::Registry { &mut self.reg_checked } else { &mut self.checked };
                if let Some(c) = list.get_mut(i) {
                    *c = !*c;
                }
                self.confirm = None;
            }
            Action::ToggleGroup(idxs, on) => {
                let list = if self.page == Page::Registry { &mut self.reg_checked } else { &mut self.checked };
                for i in idxs {
                    if let Some(c) = list.get_mut(i) {
                        *c = on;
                    }
                }
                self.confirm = None;
            }
            Action::Tick(i) => {
                if self.phase == Phase::Cleaning {
                    return;
                }
                if let Some(a) = self.apps.get(i) {
                    let key = a.registry_key.clone();
                    if !self.ticked.remove(&key) {
                        self.ticked.insert(key);
                    }
                }
                self.confirm_batch = false;
            }
            Action::UntickAll => {
                self.ticked.clear();
                self.confirm_batch = false;
            }
            Action::Batch => {
                if !self.confirm_batch {
                    self.confirm_batch = true;
                    return;
                }
                self.confirm_batch = false;
                // In the list's order, so the results read the way the list does.
                let keys: Vec<String> = self.apps.iter().filter(|a| self.ticked.contains(&a.registry_key)).map(|a| a.registry_key.clone()).collect();
                if keys.is_empty() {
                    return;
                }
                self.phase = Phase::Cleaning;
                self.confirm = None;
                self.report = None;
                self.status = format!("Uninstalling {} programs, one at a time...", keys.len());
                let inbox = self.inbox.clone();
                let hwnd = self.hwnd.0 as isize;
                std::thread::spawn(move || {
                    let mut results = Vec::new();
                    let total = keys.len();
                    for (n, key) in keys.iter().enumerate() {
                        // The list is read again each time: an uninstaller may take other entries with it.
                        let all = crate::apps::installed();
                        let Some(app) = all.iter().find(|a| &a.registry_key == key).cloned() else { continue };
                        post(&inbox, hwnd, Msg::Progress(format!("{} of {total}: running the uninstaller of {}. Answer its windows; the leftovers go next.", n + 1, app.name)));
                        let mut done = Vec::new();
                        if !app.uninstall_command.is_empty() {
                            if let Err(e) = crate::clean::run_uninstaller(&app) {
                                let f = Finding { kind: crate::model::Kind::RegistryKey, confidence: Confidence::Certain, location: app.registry_key.clone(), value: None, reason: "The program's own uninstaller".into(), size_bytes: None };
                                done.push(Done { finding: f, ok: false, detail: format!("The uninstaller did not finish: {e}") });
                            }
                        }
                        post(&inbox, hwnd, Msg::Progress(format!("{} of {total}: removing what {} left behind...", n + 1, app.name)));
                        let report = crate::scan::scan(&app, &crate::apps::installed());
                        let chosen: Vec<Finding> = report.findings.into_iter().filter(|f| f.confidence != Confidence::Check).collect();
                        match Cleaner::new(&app) {
                            Ok(mut c) => {
                                c.remove(&chosen);
                                done.extend(c.done);
                            }
                            Err(e) => done.push(Done { finding: chosen.first().cloned().unwrap_or_default(), ok: false, detail: e }),
                        }
                        results.push((app.name.clone(), done));
                    }
                    let dir = crate::clean::data_dir().map(|d| d.join("backups")).unwrap_or_default();
                    post(&inbox, hwnd, Msg::Batched(results, dir));
                });
            }
            Action::Page(page) => {
                if self.phase == Phase::Cleaning || page == self.page {
                    return;
                }
                self.page = page;
                self.confirm = None;
                self.done.clear();
                self.detail_scroll = 0.0;
                self.list_scroll = 0.0;
                if self.phase == Phase::Done || self.phase == Phase::Scanning {
                    self.phase = Phase::Idle;
                }
                match page {
                    Page::Registry if !self.reg_scanned => self.start_registry_scan(),
                    Page::Registry => self.status = format!("{} entries found. Scan again to look afresh.", self.reg_findings.len()),
                    Page::Programs => self.status = format!("{} programs installed. Pick one to see what it leaves behind.", self.apps.len()),
                }
            }
            Action::RegScan => {
                if self.phase == Phase::Idle {
                    self.start_registry_scan();
                }
            }
            Action::RegFilter(cat) => {
                self.reg_filter = cat;
                self.detail_scroll = 0.0;
            }
            Action::RegClean => {
                if self.confirm != Some(true) {
                    self.confirm = Some(true);
                    return;
                }
                self.confirm = None;
                let chosen: Vec<Finding> = self.reg_findings.iter().zip(&self.reg_checked).filter(|(_, &c)| c).map(|(f, _)| f.clone()).collect();
                if chosen.is_empty() {
                    return;
                }
                self.phase = Phase::Cleaning;
                self.status = "Backing up and removing...".into();
                self.reg_scanned = false; // the list is stale once something went
                let inbox = self.inbox.clone();
                let hwnd = self.hwnd.0 as isize;
                std::thread::spawn(move || {
                    let app = App { name: "Registry".into(), ..App::default() };
                    let (done, dir) = match Cleaner::new(&app) {
                        Ok(mut c) => {
                            c.remove(&chosen);
                            (c.done, c.backup_dir)
                        }
                        Err(e) => (vec![Done { finding: chosen[0].clone(), ok: false, detail: e }], PathBuf::new()),
                    };
                    post(&inbox, hwnd, Msg::Cleaned(done, dir));
                });
            }
            Action::Clean { skip_uninstaller } => {
                if self.confirm != Some(skip_uninstaller) {
                    self.confirm = Some(skip_uninstaller);
                    return;
                }
                self.confirm = None;
                let Some(report) = &self.report else { return };
                let chosen: Vec<Finding> = report.findings.iter().zip(&self.checked).filter(|(_, &c)| c).map(|(f, _)| f.clone()).collect();
                let app = report.app.clone();
                self.phase = Phase::Cleaning;
                self.status = if skip_uninstaller || app.uninstall_command.is_empty() {
                    "Removing...".into()
                } else {
                    "Running the program's own uninstaller. Answer its windows, then the leftovers go.".into()
                };
                let inbox = self.inbox.clone();
                let hwnd = self.hwnd.0 as isize;
                std::thread::spawn(move || {
                    if !skip_uninstaller && !app.uninstall_command.is_empty() {
                        let _ = crate::clean::run_uninstaller(&app);
                    }
                    // What the uninstaller already removed is skipped by the cleaner ("already gone").
                    let (done, dir) = match Cleaner::new(&app) {
                        Ok(mut c) => {
                            c.remove(&chosen);
                            (c.done, c.backup_dir)
                        }
                        Err(e) => (vec![Done { finding: chosen[0].clone(), ok: false, detail: e }], PathBuf::new()),
                    };
                    post(&inbox, hwnd, Msg::Cleaned(done, dir));
                });
            }
            Action::Elevate => unsafe {
                let exe = wide(&std::env::current_exe().unwrap_or_default().to_string_lossy());
                let r = ShellExecuteW(None, w!("runas"), PCWSTR(exe.as_ptr()), None, None, SW_SHOWNORMAL);
                if r.0 as isize > 32 {
                    let _ = DestroyWindow(self.hwnd);
                }
            },
            Action::OpenBackups => unsafe {
                if let Some(dir) = &self.backup_dir {
                    let p = wide(&dir.to_string_lossy());
                    ShellExecuteW(None, w!("open"), PCWSTR(p.as_ptr()), None, None, SW_SHOWNORMAL);
                }
            },
            Action::Back => {
                self.phase = Phase::Idle;
                self.done.clear();
                self.batch_done.clear();
                if self.page == Page::Registry {
                    self.start_registry_scan();
                } else {
                    self.report = None;
                    self.selected = None;
                    self.status = format!("{} programs installed.", self.apps.len());
                }
            }
            Action::Search => {}
        }
        self.repaint();
    }

    // ----- layout -----

    fn row_h(&self) -> f32 {
        (self.look.text_px() * 3.4 * self.scale).round()
    }

    fn client(&self) -> Rect {
        let mut r = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut r);
        }
        Rect::new(0.0, 0.0, (r.right - r.left) as f32, (r.bottom - r.top) as f32)
    }

    /// The program list and the details pane.
    fn panes(&self) -> (Rect, Rect) {
        let c = self.client();
        let m = 16.0 * self.scale;
        let top = 64.0 * self.scale;
        let list_w = (300.0 * self.scale).min(c.w * 0.4);
        let list = Rect::new(m, top, list_w, c.h - top - m);
        let detail = Rect::new(m + list_w + m, top, c.w - list_w - 3.0 * m, c.h - top - m);
        (list, detail)
    }

    // ----- drawing -----

    fn make_comp_gfx(&self) -> Option<Gfx> {
        let dev = self.comp.as_ref()?;
        let c = self.client();
        unsafe {
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: c.w.max(1.0) as u32,
                Height: c.h.max(1.0) as u32,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                Stereo: BOOL(0),
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: DXGI_SCALING_STRETCH,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
                AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
                Flags: 0,
            };
            let adapter = dev.dxgi.GetAdapter().ok()?;
            let factory: IDXGIFactory2 = adapter.GetParent().ok()?;
            let swap = factory.CreateSwapChainForComposition(&dev.d3d, &desc, None).ok()?;
            let ctx = dev.d2d_device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE).ok()?;
            bind_target(&ctx, &swap)?;
            // topmost: composed above the glass engine's own target on this window
            let target = dev.dcomp.CreateTargetForHwnd(self.hwnd, true).ok()?;
            let visual = dev.dcomp.CreateVisual().ok()?;
            visual.SetContent(&swap).ok()?;
            target.SetRoot(&visual).ok()?;
            dev.dcomp.Commit().ok()?;
            let brush = ctx.CreateSolidColorBrush(&d2d(self.look.palette.text), None).ok()?;
            Some(Gfx::Comp { ctx, swap, _target: target, _visual: visual, brush })
        }
    }

    fn ensure_gfx(&mut self) -> bool {
        if self.gfx.is_none() && self.comp.is_some() {
            self.gfx = self.make_comp_gfx();
            if self.gfx.is_none() {
                // No see-through window on this machine: opaque from here on.
                self.comp = None;
                self.apply_material();
            }
        }
        if self.gfx.is_none() {
            let c = self.client();
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_IGNORE },
                dpiX: 96.0,
                dpiY: 96.0,
                ..Default::default()
            };
            let hprops = D2D1_HWND_RENDER_TARGET_PROPERTIES {
                hwnd: self.hwnd,
                pixelSize: D2D_SIZE_U { width: c.w.max(1.0) as u32, height: c.h.max(1.0) as u32 },
                presentOptions: D2D1_PRESENT_OPTIONS_NONE,
            };
            let rt = match unsafe { self.d2d.CreateHwndRenderTarget(&props, &hprops) } {
                Ok(rt) => rt,
                Err(_) => return false,
            };
            let Ok(brush) = (unsafe { rt.CreateSolidColorBrush(&d2d(self.look.palette.text), None) }) else { return false };
            self.gfx = Some(Gfx::Hwnd { rt, brush });
        }
        if self.fonts.is_none() {
            self.fonts = self.make_fonts();
        }
        self.fonts.is_some()
    }

    fn make_format(&self, size: f32, weight: DWRITE_FONT_WEIGHT, right: bool) -> Option<IDWriteTextFormat> {
        unsafe {
            let family = wide(&self.look.font);
            let f = self
                .dwrite
                .CreateTextFormat(PCWSTR(family.as_ptr()), None, weight, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size * self.scale, w!("en-us"))
                .ok()?;
            let _ = f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            let _ = f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            if right {
                let _ = f.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING);
            }
            if let Ok(sign) = self.dwrite.CreateEllipsisTrimmingSign(&f) {
                let trim = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, delimiter: 0, delimiterCount: 0 };
                let _ = f.SetTrimming(&trim, &sign);
            }
            Some(f)
        }
    }

    fn make_fonts(&self) -> Option<Fonts> {
        let px = self.look.text_px();
        Some(Fonts {
            regular: self.make_format(px, DWRITE_FONT_WEIGHT_NORMAL, false)?,
            regular_right: self.make_format(px, DWRITE_FONT_WEIGHT_NORMAL, true)?,
            semibold: self.make_format(px, DWRITE_FONT_WEIGHT_SEMI_BOLD, false)?,
            small: self.make_format(px * 0.88, DWRITE_FONT_WEIGHT_NORMAL, false)?,
            small_right: self.make_format(px * 0.88, DWRITE_FONT_WEIGHT_NORMAL, true)?,
            small_wrap: {
                let f = self.make_format(px * 0.88, DWRITE_FONT_WEIGHT_NORMAL, false)?;
                unsafe {
                    let _ = f.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP);
                }
                f
            },
            title: self.make_format(px * 1.6, DWRITE_FONT_WEIGHT_SEMI_BOLD, false)?,
            heading: self.make_format(px * 1.15, DWRITE_FONT_WEIGHT_SEMI_BOLD, false)?,
        })
    }

    fn text_width(&self, text: &str, format: &IDWriteTextFormat) -> f32 {
        unsafe {
            let t: Vec<u16> = text.encode_utf16().collect();
            let Ok(layout) = self.dwrite.CreateTextLayout(&t, format, 10_000.0, 1000.0) else { return 0.0 };
            let mut m = DWRITE_TEXT_METRICS::default();
            if layout.GetMetrics(&mut m).is_ok() { m.widthIncludingTrailingWhitespace } else { 0.0 }
        }
    }

    fn paint(&mut self) {
        if !self.ensure_gfx() {
            return;
        }
        self.hits.clear();
        let result = {
            let mut p = Painter::new(self);
            p.draw_all();
            unsafe {
                let r = p.rt.EndDraw(None, None);
                match &p.swap {
                    Some(swap) if r.is_ok() => swap.Present(1, DXGI_PRESENT(0)).ok(),
                    _ => r,
                }
            }
        };
        if result.is_err() {
            self.gfx = None;
            self.bitmaps.clear();
        }
        // The hit list was rebuilt: the hovered index is only valid against the new one.
        let (mx, my) = self.mouse;
        let hover = self.hit_at(mx, my);
        if hover != self.hover {
            self.hover = hover;
            self.repaint();
        }
    }
}

fn post(inbox: &Arc<Mutex<Vec<Msg>>>, hwnd: isize, msg: Msg) {
    inbox.lock().unwrap().push(msg);
    unsafe {
        let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WM_WORKER, WPARAM(0), LPARAM(0));
    }
}

fn describe(r: &Report) -> String {
    let n = |c: Confidence| r.findings.iter().filter(|f| f.confidence == c).count();
    format!(
        "{} certain, {} very likely, {} to check. Untick anything you want to keep.",
        n(Confidence::Certain),
        n(Confidence::Likely),
        n(Confidence::Check)
    )
}

fn size_text(bytes: Option<u64>) -> String {
    match bytes {
        Some(b) if b >= 1 << 30 => format!("{:.2} GB", b as f64 / (1u64 << 30) as f64),
        Some(b) if b >= 1 << 20 => format!("{:.1} MB", b as f64 / (1u64 << 20) as f64),
        Some(b) if b > 0 => format!("{:.0} KB", (b as f64 / 1024.0).max(1.0)),
        _ => String::new(),
    }
}

/// One frame. Borrows the state's graphics and palette, collects hit areas.
struct Painter<'a> {
    s: &'a mut State,
    rt: ID2D1RenderTarget,
    swap: Option<IDXGISwapChain1>,
    brush: ID2D1SolidColorBrush,
    fonts: Fonts,
    sc: f32,
}

impl<'a> Painter<'a> {
    fn new(s: &'a mut State) -> Painter<'a> {
        let (rt, swap, brush): (ID2D1RenderTarget, Option<IDXGISwapChain1>, ID2D1SolidColorBrush) = match s.gfx.as_ref().unwrap() {
            Gfx::Hwnd { rt, brush } => (rt.cast().unwrap(), None, brush.clone()),
            Gfx::Comp { ctx, swap, brush, .. } => (ctx.cast().unwrap(), Some(swap.clone()), brush.clone()),
        };
        let f = s.fonts.as_ref().unwrap();
        let fonts = Fonts {
            regular: f.regular.clone(),
            regular_right: f.regular_right.clone(),
            semibold: f.semibold.clone(),
            small: f.small.clone(),
            small_right: f.small_right.clone(),
            small_wrap: f.small_wrap.clone(),
            title: f.title.clone(),
            heading: f.heading.clone(),
        };
        let sc = s.scale;
        unsafe { rt.BeginDraw() };
        Painter { s, rt, swap, brush, fonts, sc }
    }

    fn fill(&self, r: Rect, c: Color) {
        unsafe {
            self.brush.SetColor(&d2d(c));
            self.rt.FillRectangle(&r.d2d(), &self.brush);
        }
    }

    fn round(&self, r: Rect, radius: f32, c: Color) {
        unsafe {
            self.brush.SetColor(&d2d(c));
            self.rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: radius, radiusY: radius }, &self.brush);
        }
    }

    fn outline(&self, r: Rect, radius: f32, c: Color) {
        unsafe {
            self.brush.SetColor(&d2d(c));
            let rr = D2D1_ROUNDED_RECT { rect: r.inset(0.5).d2d(), radiusX: radius, radiusY: radius };
            self.rt.DrawRoundedRectangle(&rr, &self.brush, 1.0, None);
        }
    }

    fn line(&self, x1: f32, y1: f32, x2: f32, y2: f32, width: f32, c: Color) {
        unsafe {
            self.brush.SetColor(&d2d(c));
            self.rt.DrawLine(Vector2 { X: x1, Y: y1 }, Vector2 { X: x2, Y: y2 }, &self.brush, width, None);
        }
    }

    fn text(&self, text: &str, format: &IDWriteTextFormat, r: Rect, c: Color) {
        if text.is_empty() {
            return;
        }
        unsafe {
            self.brush.SetColor(&d2d(c));
            let t: Vec<u16> = text.encode_utf16().collect();
            self.rt.DrawText(&t, format, &r.d2d(), &self.brush, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
        }
    }

    fn clip(&self, r: Rect) {
        unsafe { self.rt.PushAxisAlignedClip(&r.d2d(), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) }
    }

    fn unclip(&self) {
        unsafe { self.rt.PopAxisAlignedClip() }
    }

    fn hit(&mut self, rect: Rect, action: Action) -> bool {
        let idx = self.s.hits.len();
        self.s.hits.push(Hit { rect, action });
        self.s.hover == Some(idx)
    }

    /// A button; returns true when the pointer is over it.
    fn button(&mut self, r: Rect, label: &str, primary: bool, danger: bool, action: Action) {
        let p = self.s.look.palette.clone();
        let hover = self.hit(r, action);
        let radius = 6.0 * self.sc;
        let (bg, fg) = match (primary, danger) {
            (_, true) => (p.danger, if p.danger.is_light() { Color::rgb(0, 0, 0) } else { Color::rgb(255, 255, 255) }),
            (true, _) => (p.accent, p.accent_text),
            _ => (if hover { p.hover } else { p.card }, p.text),
        };
        let bg = if hover && (primary || danger) { bg.with_alpha(0.9).over(p.content) } else { bg };
        self.round(r, radius, bg);
        if !primary && !danger {
            self.outline(r, radius, p.border);
        }
        let tw = self.s.text_width(label, &self.fonts.semibold);
        self.text(label, &self.fonts.semibold, Rect::new(r.x + (r.w - tw) / 2.0, r.y, tw + 2.0, r.h), fg);
    }

    /// The program's icon in `r`, or a plain tile with its initial.
    fn icon(&mut self, key: &str, name: &str, r: Rect) {
        let p = self.s.look.palette.clone();
        if !self.s.bitmaps.contains_key(key) {
            if let Some(ic) = self.s.icons.get(key) {
                let props = D2D1_BITMAP_PROPERTIES {
                    pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                    dpiX: 96.0,
                    dpiY: 96.0,
                };
                let made = unsafe { self.rt.CreateBitmap(D2D_SIZE_U { width: ic.w, height: ic.h }, Some(ic.bgra.as_ptr() as *const _), ic.w * 4, &props) };
                if let Ok(b) = made {
                    self.s.bitmaps.insert(key.to_string(), b);
                }
            }
        }
        if let Some(b) = self.s.bitmaps.get(key) {
            unsafe { self.rt.DrawBitmap(b, Some(&r.d2d()), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None) };
        } else {
            self.round(r, 4.0 * self.sc, p.hover);
            let initial: String = name.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
            let tw = self.s.text_width(&initial, &self.fonts.semibold);
            self.text(&initial, &self.fonts.semibold, Rect::new(r.x + (r.w - tw) / 2.0, r.y, tw + 2.0, r.h), p.text_secondary);
        }
    }

    fn checkbox(&self, r: Rect, on: bool) {
        let p = &self.s.look.palette;
        let radius = 3.0 * self.sc;
        if on {
            self.round(r, radius, p.accent);
            let (x, y, w, h) = (r.x, r.y, r.w, r.h);
            let c = p.accent_text;
            self.line(x + w * 0.25, y + h * 0.52, x + w * 0.43, y + h * 0.72, 1.8 * self.sc, c);
            self.line(x + w * 0.43, y + h * 0.72, x + w * 0.77, y + h * 0.3, 1.8 * self.sc, c);
        } else {
            self.round(r, radius, p.content);
            self.outline(r, radius, p.text_tertiary);
        }
    }

    fn draw_all(&mut self) {
        let look = self.s.look.clone();
        let p = look.palette.clone();
        let c = self.s.client();
        let sc = self.sc;
        let m = 16.0 * sc;
        let (see_through, wash) = self.s.surfaces();
        unsafe {
            if see_through {
                self.rt.Clear(Some(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.0 }));
                self.fill(c, wash.window);
            } else {
                self.rt.Clear(Some(&d2d(wash.window)));
            }
        }

        // Header: title, search, administrator link.
        let header = Rect::new(m, 0.0, c.w - 2.0 * m, 64.0 * sc);
        self.text("RustyCleaner", &self.fonts.title, Rect::new(header.x, header.y, 200.0 * sc, header.h), p.text);
        let title_w = self.s.text_width("RustyCleaner", &self.fonts.title);
        // The two pages, as tabs.
        let mut tx = header.x + title_w + 28.0 * sc;
        for (label, page) in [("Programs", Page::Programs), ("Registry", Page::Registry)] {
            let w = self.s.text_width(label, &self.fonts.semibold) + 20.0 * sc;
            let r = Rect::new(tx, header.y + 14.0 * sc, w, 36.0 * sc);
            let active = self.s.page == page;
            let hover = self.hit(r, Action::Page(page));
            if hover && !active {
                self.round(r, 6.0 * sc, p.hover);
            }
            self.text(label, &self.fonts.semibold, Rect::new(r.x + 10.0 * sc, r.y, r.w, r.h), if active { p.text } else { p.text_secondary });
            if active {
                self.round(Rect::new(r.x + 10.0 * sc, r.bottom() - 3.0 * sc, r.w - 20.0 * sc, 3.0 * sc), 1.5 * sc, p.accent);
            }
            tx += w + 4.0 * sc;
        }
        if self.s.page == Page::Programs {
            let search = Rect::new(tx + 16.0 * sc, header.y + 16.0 * sc, (280.0 * sc).min(c.w * 0.3), 32.0 * sc);
            self.hit(search, Action::Search);
            self.round(search, 6.0 * sc, wash.content);
            self.outline(search, 6.0 * sc, if self.s.query.is_empty() { p.border } else { p.accent });
            let inner = Rect::new(search.x + 10.0 * sc, search.y, search.w - 20.0 * sc, search.h);
            if self.s.query.is_empty() {
                self.text("Type to search programs", &self.fonts.regular, inner, p.text_tertiary);
            } else {
                let q = format!("{}_", self.s.query);
                self.text(&q, &self.fonts.regular, inner, p.text);
            }
        }
        if !self.s.elevated {
            let label = "Run as administrator";
            let w = self.s.text_width(label, &self.fonts.regular) + 24.0 * sc;
            let r = Rect::new(header.right() - w, header.y + 16.0 * sc, w, 32.0 * sc);
            self.button(r, label, false, false, Action::Elevate);
        }

        let (list, detail) = self.s.panes();
        if self.s.page == Page::Registry {
            self.draw_categories(list, &p, wash.content);
            self.draw_registry(detail, &p, wash.card);
        } else {
            self.draw_list(list, &p, wash.content);
            self.draw_detail(detail, &p, wash.card);
        }
    }

    fn draw_list(&mut self, list: Rect, p: &crate::look::Palette, bg: Color) {
        let sc = self.sc;
        let radius = 8.0 * sc;
        self.round(list, radius, bg);
        self.outline(list, radius, p.border);
        self.clip(list.inset(1.0));
        let row_h = self.s.row_h();
        let scroll = self.s.list_scroll;
        let filtered = self.s.filtered.clone();
        if filtered.is_empty() {
            let msg = if self.s.apps.is_empty() { "Reading installed programs..." } else { "No program matches." };
            self.text(msg, &self.fonts.regular, Rect::new(list.x + 16.0 * sc, list.y, list.w - 32.0 * sc, 48.0 * sc), p.text_secondary);
        }
        let first = (scroll / row_h).floor() as usize;
        let visible = (list.h / row_h).ceil() as usize + 2;
        for (n, &i) in filtered.iter().enumerate().skip(first).take(visible) {
            let y = list.y + 4.0 * sc + n as f32 * row_h - scroll;
            let r = Rect::new(list.x + 4.0 * sc, y, list.w - 8.0 * sc, row_h - 2.0 * sc);
            let hover = self.hit(r, Action::Select(i));
            let selected = self.s.selected == Some(i);
            if selected {
                self.round(r, 4.0 * sc, p.selection);
                self.round(Rect::new(r.x, r.y + r.h * 0.25, 3.0 * sc, r.h * 0.5), 1.5 * sc, p.accent);
            } else if hover {
                self.round(r, 4.0 * sc, p.hover);
            }
            let app = self.s.apps[i].clone();
            // A tick box for the batch uninstall, then the icon, then the name.
            let cb = 16.0 * sc;
            let cb_r = Rect::new(r.x + 10.0 * sc, r.y + (r.h - cb) / 2.0, cb, cb);
            self.hit(Rect::new(r.x, r.y, cb + 20.0 * sc, r.h), Action::Tick(i));
            self.checkbox(cb_r, self.s.ticked.contains(&app.registry_key));
            let ic = (r.h * 0.6).round();
            let ic_r = Rect::new(cb_r.right() + 10.0 * sc, r.y + (r.h - ic) / 2.0, ic, ic);
            self.icon(&app.registry_key, &app.name, ic_r);
            let left = ic_r.right() + 10.0 * sc;
            let tx = Rect::new(left, r.y + 4.0 * sc, r.right() - left - 12.0 * sc, r.h * 0.5);
            let sub = Rect::new(left, r.y + r.h * 0.5 - 2.0 * sc, r.right() - left - 12.0 * sc, r.h * 0.45);
            let name = app.name.clone();
            let mut line2 = app.publisher.clone();
            if !app.version.is_empty() {
                if !line2.is_empty() {
                    line2.push_str("  ·  ");
                }
                line2.push_str(&app.version);
            }
            self.text(&name, if selected { &self.fonts.semibold } else { &self.fonts.regular }, tx, p.text);
            self.text(&line2, &self.fonts.small, sub, p.text_secondary);
        }
        self.unclip();
    }

    fn draw_detail(&mut self, d: Rect, p: &crate::look::Palette, bg: Color) {
        let sc = self.sc;
        let radius = 8.0 * sc;
        self.round(d, radius, bg);
        self.outline(d, radius, p.border);
        let pad = 20.0 * sc;
        let bar_h = 64.0 * sc;
        let body = Rect::new(d.x, d.y, d.w, d.h - bar_h);

        if self.s.phase == Phase::Done && !self.s.batch_done.is_empty() {
            self.draw_batch_done(d, p, bar_h);
            return;
        }
        let app = self.s.report.as_ref().map(|r| r.app.clone()).or_else(|| self.s.selected.and_then(|i| self.s.apps.get(i).cloned()));
        let Some(app) = app else {
            if !self.s.ticked.is_empty() {
                self.draw_ticked(d, p, bar_h);
                return;
            }
            let r = Rect::new(d.x + pad, d.y, d.w - 2.0 * pad, d.h);
            let msg = "Pick a program on the left to see what it leaves behind.";
            let w = self.s.text_width(msg, &self.fonts.regular);
            self.text(msg, &self.fonts.regular, Rect::new(d.x + (d.w - w) / 2.0, r.y, w + 2.0, d.h * 0.9), p.text_secondary);
            self.draw_status(d, bar_h, p);
            return;
        };

        self.clip(body.inset(1.0));
        let scroll = self.s.detail_scroll;
        let mut y = d.y + pad - scroll;
        let x = d.x + pad;
        let w = d.w - 2.0 * pad;
        {
            self.text(&app.name, &self.fonts.heading, Rect::new(x, y, w, 28.0 * sc), p.text);
            y += 28.0 * sc;
            let mut line = app.version.clone();
            if !app.publisher.is_empty() {
                if !line.is_empty() {
                    line.push_str("  ·  ");
                }
                line.push_str(&app.publisher);
            }
            self.text(&line, &self.fonts.small, Rect::new(x, y, w, 20.0 * sc), p.text_secondary);
            y += 20.0 * sc;
            let dir = format!("Install folder: {}", app.install_dir.as_deref().unwrap_or("not recorded by Windows"));
            self.text(&dir, &self.fonts.small, Rect::new(x, y, w, 20.0 * sc), p.text_tertiary);
            y += 28.0 * sc;
        }

        let row_h = (self.s.look.text_px() * 3.2 * sc).round();
        match self.s.phase {
            Phase::Scanning => {
                self.text("Scanning...", &self.fonts.regular, Rect::new(x, y, w, row_h), p.text_secondary);
                y += row_h;
            }
            Phase::Done => {
                let done = std::mem::take(&mut self.s.done);
                y = self.done_rows(&done, x, y, w, p);
                self.s.done = done;
            }
            _ => {
                let report = self.s.report.clone();
                if let Some(report) = report {
                    if report.findings.is_empty() {
                        self.text("Nothing found beyond the uninstall entry.", &self.fonts.regular, Rect::new(x, y, w, row_h), p.text_secondary);
                        y += row_h;
                    }
                    let groups = [
                        (Confidence::Certain, "Certainly this program's"),
                        (Confidence::Likely, "Very likely this program's"),
                        (Confidence::Check, "Check before removing"),
                    ]
                    .into_iter()
                    .map(|(conf, title)| {
                        let idxs: Vec<usize> = report.findings.iter().enumerate().filter(|(_, f)| f.confidence == conf).map(|(i, _)| i).collect();
                        (title.to_string(), idxs, conf == Confidence::Check)
                    })
                    .collect();
                    let checked = self.s.checked.clone();
                    y = self.findings_rows(&report.findings, &checked, groups, x, y, w, p);
                    for n in &report.notes {
                        y += 8.0 * sc;
                        self.text(n, &self.fonts.small, Rect::new(x, y, w, 20.0 * sc), p.text_tertiary);
                        y += 20.0 * sc;
                    }
                }
            }
        }
        self.s.detail_height = y + scroll - d.y + pad;
        self.unclip();
        self.draw_status(d, bar_h, p);
    }

    /// The right pane while programs are ticked and none is selected: the list of what will be uninstalled.
    fn draw_ticked(&mut self, d: Rect, p: &crate::look::Palette, bar_h: f32) {
        let sc = self.sc;
        let pad = 20.0 * sc;
        let body = Rect::new(d.x, d.y, d.w, d.h - bar_h);
        self.clip(body.inset(1.0));
        let scroll = self.s.detail_scroll;
        let mut y = d.y + pad - scroll;
        let (x, w) = (d.x + pad, d.w - 2.0 * pad);
        let names: Vec<(String, String)> = self.s.apps.iter().filter(|a| self.s.ticked.contains(&a.registry_key)).map(|a| (a.registry_key.clone(), a.name.clone())).collect();
        self.text(&format!("{} programs ticked", names.len()), &self.fonts.heading, Rect::new(x, y, w, 28.0 * sc), p.text);
        y += 28.0 * sc;
        self.text("Uninstall and clean runs each program's own uninstaller in turn, then removes its certain and very likely leftovers. Anything in the \"check first\" group, such as data shared with a program you keep, is left alone.", &self.fonts.small_wrap, Rect::new(x, y, w, 40.0 * sc), p.text_secondary);
        y += 48.0 * sc;
        let row_h = (self.s.look.text_px() * 3.2 * sc).round();
        for (key, name) in names {
            let r = Rect::new(x, y, w, row_h);
            let ic = (r.h * 0.6).round();
            self.icon(&key, &name, Rect::new(r.x, r.y + (r.h - ic) / 2.0, ic, ic));
            self.text(&name, &self.fonts.regular, Rect::new(r.x + ic + 10.0 * sc, r.y, r.w - ic - 10.0 * sc, r.h), p.text);
            y += row_h;
        }
        self.s.detail_height = y + scroll - d.y + pad;
        self.unclip();
        self.draw_status(d, bar_h, p);
    }

    /// The right pane after a batch uninstall: each program's rows under its name.
    fn draw_batch_done(&mut self, d: Rect, p: &crate::look::Palette, bar_h: f32) {
        let sc = self.sc;
        let pad = 20.0 * sc;
        let body = Rect::new(d.x, d.y, d.w, d.h - bar_h);
        self.clip(body.inset(1.0));
        let scroll = self.s.detail_scroll;
        let mut y = d.y + pad - scroll;
        let (x, w) = (d.x + pad, d.w - 2.0 * pad);
        let results = std::mem::take(&mut self.s.batch_done);
        self.text(&format!("{} programs uninstalled and cleaned", results.len()), &self.fonts.heading, Rect::new(x, y, w, 28.0 * sc), p.text);
        y += 36.0 * sc;
        for (name, done) in &results {
            self.text(name, &self.fonts.semibold, Rect::new(x, y, w, 24.0 * sc), p.text);
            y += 26.0 * sc;
            self.line(x, y, x + w, y, 1.0, p.divider);
            y += 2.0 * sc;
            if done.is_empty() {
                self.text("Nothing was left behind.", &self.fonts.small, Rect::new(x, y, w, 20.0 * sc), p.text_tertiary);
                y += 24.0 * sc;
            }
            y = self.done_rows(done, x, y, w, p) + 8.0 * sc;
        }
        self.s.batch_done = results;
        self.s.detail_height = y + scroll - d.y + pad;
        self.unclip();
        self.draw_status(d, bar_h, p);
    }

    /// Rows of findings with checkboxes, in titled groups. Returns the y below them.
    #[allow(clippy::too_many_arguments)]
    fn findings_rows(&mut self, findings: &[Finding], checked: &[bool], groups: Vec<(String, Vec<usize>, bool)>, x: f32, mut y: f32, w: f32, p: &crate::look::Palette) -> f32 {
        let sc = self.sc;
        let row_h = (self.s.look.text_px() * 3.2 * sc).round();
        for (title, idxs, danger) in groups {
            if idxs.is_empty() {
                continue;
            }
            y += 6.0 * sc;
            let head = format!("{title}  ({})", idxs.len());
            // The group's own tick box: all of it, or none of it.
            let all_on = idxs.iter().all(|&i| checked.get(i).copied().unwrap_or(false));
            let any_on = idxs.iter().any(|&i| checked.get(i).copied().unwrap_or(false));
            let cb = 16.0 * sc;
            let head_r = Rect::new(x, y, w, 24.0 * sc);
            let hover = self.hit(Rect::new(x - 8.0 * sc, y, w + 16.0 * sc, 24.0 * sc), Action::ToggleGroup(idxs.clone(), !all_on));
            if hover {
                self.round(Rect::new(x - 8.0 * sc, y, w + 16.0 * sc, 24.0 * sc), 4.0 * sc, p.hover);
            }
            let cb_r = Rect::new(x, y + (24.0 * sc - cb) / 2.0, cb, cb);
            self.checkbox(cb_r, all_on);
            if any_on && !all_on {
                self.round(cb_r.inset(5.0 * sc), 1.0, p.accent);
            }
            self.text(&head, &self.fonts.semibold, Rect::new(x + cb + 12.0 * sc, head_r.y, w - cb - 12.0 * sc, head_r.h), if danger { p.danger } else { p.text });
            y += 26.0 * sc;
            self.line(x, y, x + w, y, 1.0, p.divider);
            y += 2.0 * sc;
            for i in idxs {
                let f = &findings[i];
                let r = Rect::new(x, y, w, row_h);
                let hover = self.hit(r, Action::Toggle(i));
                if hover {
                    self.round(Rect::new(r.x - 8.0 * sc, r.y, r.w + 16.0 * sc, r.h), 4.0 * sc, p.hover);
                }
                let cb = 16.0 * sc;
                self.checkbox(Rect::new(r.x, r.y + (r.h - cb) / 2.0, cb, cb), checked.get(i).copied().unwrap_or(false));
                let tx = r.x + cb + 12.0 * sc;
                self.text(f.kind.label(), &self.fonts.small, Rect::new(tx, r.y, 104.0 * sc, r.h * 0.55), p.text_secondary);
                let size = size_text(f.size_bytes);
                let size_w = if size.is_empty() { 0.0 } else { 80.0 * sc };
                let mut loc = f.location.clone();
                if let Some(v) = &f.value {
                    loc.push_str(&format!("  ·  value \"{v}\""));
                }
                self.text(&loc, &self.fonts.regular, Rect::new(tx + 108.0 * sc, r.y, r.w - (tx - r.x) - 108.0 * sc - size_w, r.h * 0.55), p.text);
                if size_w > 0.0 {
                    self.text(&size, &self.fonts.small_right, Rect::new(r.right() - size_w, r.y, size_w, r.h * 0.55), p.text_secondary);
                }
                self.text(&f.reason, &self.fonts.small, Rect::new(tx, r.y + r.h * 0.5, r.w - (tx - r.x), r.h * 0.45), p.text_tertiary);
                y += row_h;
            }
        }
        y
    }

    /// The registry page's left pane: one row per category of finding.
    fn draw_categories(&mut self, list: Rect, p: &crate::look::Palette, bg: Color) {
        let sc = self.sc;
        let radius = 8.0 * sc;
        self.round(list, radius, bg);
        self.outline(list, radius, p.border);
        self.clip(list.inset(1.0));
        let row_h = self.s.row_h();
        let mut rows: Vec<(Option<String>, String, usize)> = vec![(None, "All entries".into(), self.s.reg_findings.len())];
        for (c, n) in self.s.reg_categories() {
            rows.push((Some(c.clone()), c, n));
        }
        let scroll = self.s.list_scroll;
        for (n, (filter, label, count)) in rows.into_iter().enumerate() {
            let y = list.y + 4.0 * sc + n as f32 * row_h - scroll;
            let r = Rect::new(list.x + 4.0 * sc, y, list.w - 8.0 * sc, row_h - 2.0 * sc);
            let selected = self.s.reg_filter == filter;
            let hover = self.hit(r, Action::RegFilter(filter));
            if selected {
                self.round(r, 4.0 * sc, p.selection);
                self.round(Rect::new(r.x, r.y + r.h * 0.25, 3.0 * sc, r.h * 0.5), 1.5 * sc, p.accent);
            } else if hover {
                self.round(r, 4.0 * sc, p.hover);
            }
            self.text(&label, if selected { &self.fonts.semibold } else { &self.fonts.regular }, Rect::new(r.x + 12.0 * sc, r.y, r.w - 70.0 * sc, r.h), p.text);
            self.text(&count.to_string(), &self.fonts.small_right, Rect::new(r.right() - 60.0 * sc, r.y, 48.0 * sc, r.h), p.text_secondary);
        }
        self.unclip();
    }

    /// The registry page's right pane: the findings of the chosen category.
    fn draw_registry(&mut self, d: Rect, p: &crate::look::Palette, bg: Color) {
        let sc = self.sc;
        let radius = 8.0 * sc;
        self.round(d, radius, bg);
        self.outline(d, radius, p.border);
        let pad = 20.0 * sc;
        let bar_h = 64.0 * sc;
        let body = Rect::new(d.x, d.y, d.w, d.h - bar_h);
        self.clip(body.inset(1.0));
        let scroll = self.s.detail_scroll;
        let mut y = d.y + pad - scroll;
        let x = d.x + pad;
        let w = d.w - 2.0 * pad;
        self.text("Registry entries that point at things that are gone", &self.fonts.heading, Rect::new(x, y, w, 28.0 * sc), p.text);
        y += 28.0 * sc;
        self.text("Start-up entries, program paths, file types, cached names and the like whose program or file no longer exists. Every key is backed up before it is removed.", &self.fonts.small, Rect::new(x, y, w, 20.0 * sc), p.text_secondary);
        y += 30.0 * sc;
        let row_h = (self.s.look.text_px() * 3.2 * sc).round();
        match self.s.phase {
            Phase::Scanning => {
                self.text("Reading the registry...", &self.fonts.regular, Rect::new(x, y, w, row_h), p.text_secondary);
                y += row_h;
            }
            Phase::Done => {
                let done = std::mem::take(&mut self.s.done);
                y = self.done_rows(&done, x, y, w, p);
                self.s.done = done;
            }
            _ => {
                let findings = self.s.reg_findings.clone();
                let checked = self.s.reg_checked.clone();
                let filter = self.s.reg_filter.clone();
                let pick = |i: usize| filter.as_deref().is_none_or(|c| State::reg_category_of(&findings[i]) == c);
                let groups = vec![
                    ("Pointing at something that is gone".to_string(), (0..findings.len()).filter(|&i| pick(i) && findings[i].confidence != Confidence::Check).collect(), false),
                    ("Check before removing".to_string(), (0..findings.len()).filter(|&i| pick(i) && findings[i].confidence == Confidence::Check).collect(), true),
                ];
                if findings.is_empty() && self.s.reg_scanned {
                    self.text("Nothing found: every checked entry points at something that exists.", &self.fonts.regular, Rect::new(x, y, w, row_h), p.text_secondary);
                    y += row_h;
                }
                y = self.findings_rows(&findings, &checked, groups, x, y, w, p);
            }
        }
        self.s.detail_height = y + scroll - d.y + pad;
        self.unclip();
        self.draw_status(d, bar_h, p);
    }

    /// The rows of a finished clean: a mark, what it was, what happened.
    fn done_rows(&mut self, done: &[Done], x: f32, mut y: f32, w: f32, p: &crate::look::Palette) -> f32 {
        let sc = self.sc;
        let row_h = (self.s.look.text_px() * 3.2 * sc).round();
        for dn in done {
            let r = Rect::new(x, y, w, row_h);
            let m = Rect::new(r.x, r.y + r.h * 0.27 - 8.0 * sc, 16.0 * sc, 16.0 * sc);
            if dn.ok {
                self.line(m.x + m.w * 0.15, m.y + m.h * 0.55, m.x + m.w * 0.4, m.y + m.h * 0.8, 2.0 * sc, p.accent);
                self.line(m.x + m.w * 0.4, m.y + m.h * 0.8, m.x + m.w * 0.9, m.y + m.h * 0.2, 2.0 * sc, p.accent);
            } else {
                self.line(m.x + m.w * 0.2, m.y + m.h * 0.2, m.x + m.w * 0.8, m.y + m.h * 0.8, 2.0 * sc, p.danger);
                self.line(m.x + m.w * 0.8, m.y + m.h * 0.2, m.x + m.w * 0.2, m.y + m.h * 0.8, 2.0 * sc, p.danger);
            }
            let kind = dn.finding.kind.label();
            self.text(kind, &self.fonts.small, Rect::new(r.x + 24.0 * sc, r.y, 110.0 * sc, r.h * 0.55), p.text_secondary);
            let mut loc = dn.finding.location.clone();
            if let Some(v) = &dn.finding.value {
                loc.push_str(&format!("  ·  {v}"));
            }
            self.text(&loc, &self.fonts.regular, Rect::new(r.x + 136.0 * sc, r.y, r.w - 136.0 * sc, r.h * 0.55), p.text);
            self.text(&dn.detail, &self.fonts.small, Rect::new(r.x + 24.0 * sc, r.y + r.h * 0.5, r.w - 24.0 * sc, r.h * 0.45), if dn.ok { p.text_tertiary } else { p.danger });
            y += row_h;
        }
        y
    }

    /// The bottom bar: buttons and the status line.
    fn draw_status(&mut self, d: Rect, bar_h: f32, p: &crate::look::Palette) {
        let sc = self.sc;
        let bar = Rect::new(d.x, d.bottom() - bar_h, d.w, bar_h);
        self.fill(Rect::new(bar.x + 1.0, bar.y, bar.w - 2.0, 1.0), p.divider);
        let pad = 20.0 * sc;
        let bh = 34.0 * sc;
        let by = bar.y + (bar_h - bh) / 2.0;
        let mut right = bar.right() - pad;
        let status = self.s.status.clone();
        match self.s.phase {
            Phase::Idle if self.s.page == Page::Registry => {
                let any = self.s.reg_checked.iter().any(|&c| c);
                let mut buttons: Vec<(String, bool, bool, Action)> = Vec::new();
                match self.s.confirm {
                    Some(_) => buttons.push(("Click again to remove the ticked entries".into(), false, true, Action::RegClean)),
                    None => {
                        if any {
                            buttons.push(("Remove the ticked entries".into(), true, false, Action::RegClean));
                        }
                        buttons.push(("Scan again".into(), false, false, Action::RegScan));
                    }
                }
                for (label, primary, danger, action) in buttons.into_iter().rev() {
                    let w = self.s.text_width(&label, &self.fonts.semibold) + 28.0 * sc;
                    let r = Rect::new(right - w, by, w, bh);
                    self.button(r, &label, primary, danger, action);
                    right -= w + 10.0 * sc;
                }
            }
            Phase::Idle if self.s.report.is_some() || !self.s.ticked.is_empty() => {
                let any = self.s.checked.iter().any(|&c| c);
                let has_uninstaller = self.s.report.as_ref().is_some_and(|r| !r.app.uninstall_command.is_empty());
                let n = self.s.ticked.len();
                let buttons: Vec<(String, bool, bool, Action)> = if self.s.confirm_batch {
                    vec![(format!("Click again to uninstall {n} programs and clean up after them"), false, true, Action::Batch)]
                } else if n > 0 {
                    // The batch takes over the bar: the ticked programs are what the user is working on.
                    vec![
                        ("Untick all".to_string(), false, false, Action::UntickAll),
                        (format!("Uninstall and clean {n} ticked program{}", if n == 1 { "" } else { "s" }), true, false, Action::Batch),
                    ]
                } else {
                    match self.s.confirm {
                        Some(skip) => vec![(if skip { "Click again to remove the ticked items" } else { "Click again to uninstall and clean" }.to_string(), false, true, Action::Clean { skip_uninstaller: skip })],
                        None => {
                            let mut b = Vec::new();
                            if has_uninstaller {
                                b.push(("Uninstall and clean".to_string(), true, false, Action::Clean { skip_uninstaller: false }));
                            }
                            if any && self.s.report.is_some() {
                                b.push((if has_uninstaller { "Remove leftovers only" } else { "Remove the ticked items" }.to_string(), !has_uninstaller, false, Action::Clean { skip_uninstaller: true }));
                            }
                            b
                        }
                    }
                };
                for (label, primary, danger, action) in buttons.into_iter().rev() {
                    let w = self.s.text_width(&label, &self.fonts.semibold) + 28.0 * sc;
                    let r = Rect::new(right - w, by, w, bh);
                    self.button(r, &label, primary, danger, action);
                    right -= w + 10.0 * sc;
                }
            }
            Phase::Done => {
                for (label, action) in [("Back to the list", Action::Back), ("Open the backups folder", Action::OpenBackups)] {
                    if action == Action::OpenBackups && self.s.backup_dir.as_ref().is_none_or(|d| d.as_os_str().is_empty()) {
                        continue;
                    }
                    let w = self.s.text_width(label, &self.fonts.semibold) + 28.0 * sc;
                    let r = Rect::new(right - w, by, w, bh);
                    self.button(r, label, action == Action::Back, false, action);
                    right -= w + 10.0 * sc;
                }
            }
            _ => {}
        }
        let status_r = Rect::new(bar.x + pad, bar.y, (right - bar.x - 2.0 * pad).max(0.0), bar_h);
        self.text(&status, &self.fonts.small_wrap, status_r.inset(2.0), p.text_secondary);
    }
}
