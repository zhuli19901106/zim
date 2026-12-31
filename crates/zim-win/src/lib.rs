//! Shared Win32 UI pieces: borderless top-most candidate window drawn with GDI.

#![cfg(windows)]

use once_cell::sync::Lazy;
use std::cell::RefCell;
use std::ffi::c_void;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::Mutex;
use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM,
};
use windows_sys::Win32::Graphics::GdiPlus::{
    GdipAddPathArc, GdipClosePathFigure, GdipCreateFont, GdipCreateFontFamilyFromName,
    GdipCreateFromHDC, GdipCreatePath, GdipCreatePen1, GdipCreateSolidFill, GdipCreateStringFormat,
    GdipDeleteBrush, GdipDeleteFont, GdipDeleteFontFamily, GdipDeleteGraphics, GdipDeletePath,
    GdipDeletePen, GdipDeleteStringFormat, GdipDrawArc, GdipDrawLine, GdipDrawPath, GdipDrawString,
    GdipFillPath, GdipGraphicsClear, GdipSetCompositingQuality, GdipSetPenEndCap,
    GdipSetPenStartCap, GdipSetPixelOffsetMode, GdipSetSmoothingMode, GdipSetStringFormatAlign,
    GdipSetStringFormatLineAlign, GdipSetTextRenderingHint, GdiplusStartup, GdiplusStartupInput,
    CompositingQualityHighQuality, FillModeWinding, FontStyleRegular, GpBrush, GpFont, GpFontFamily,
    GpGraphics, GpPath, GpPen, GpSolidFill, GpStringFormat, LineCapRound, PixelOffsetModeHighQuality,
    RectF, SmoothingModeAntiAlias, StringAlignmentCenter, TextRenderingHintAntiAliasGridFit, UnitPixel,
};
use windows_sys::Win32::System::Threading::{
    OpenEventW, OpenMutexW, OpenProcess, QueryFullProcessImageNameW, SetEvent,
    EVENT_MODIFY_STATE, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, ClientToScreen, CreateCompatibleDC, CreateDIBSection, CreateFontW,
    CreateRoundRectRgn, CreateSolidBrush, DeleteDC, DeleteObject, DrawTextW, EndPaint, FillRect,
    FillRgn, GetDC, GetMonitorInfoW, GetTextExtentPoint32W, InvalidateRect, MonitorFromPoint,
    ReleaseDC, SelectObject,
    SetBkMode, SetTextColor, UpdateWindow, ANTIALIASED_QUALITY, AC_SRC_ALPHA,
    AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, CLEARTYPE_QUALITY,
    CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH, DIB_RGB_COLORS, DT_CENTER, DT_LEFT,
    DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, FF_DONTCARE, FW_NORMAL, FW_SEMIBOLD, HDC, HFONT,
    HGDIOBJ, MONITORINFO, MONITOR_DEFAULTTONEAREST, OUT_DEFAULT_PRECIS, PAINTSTRUCT, TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::{
    InitCommonControlsEx, ICC_WIN95_CLASSES, INITCOMMONCONTROLSEX, TTF_SUBCLASS, TTM_ADDTOOLW,
    TTM_SETMAXTIPWIDTH, TTS_ALWAYSTIP, TTS_NOPREFIX, TTTOOLINFOW,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, MapVirtualKeyW, ReleaseCapture, SendInput, SetCapture, TrackMouseEvent,
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, MAPVK_VK_TO_VSC, TME_LEAVE,
    TRACKMOUSEEVENT,
};

/// True when the physical/async key state reports the virtual key down.
pub fn key_down(vk: i32) -> bool {
    unsafe { (GetAsyncKeyState(vk) as u16 & 0x8000) != 0 }
}

/// True when the foreground window belongs to this process.
pub fn foreground_is_current_process() -> bool {
    unsafe {
        let fg = GetForegroundWindow();
        if fg.is_null() {
            return false;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(fg, &mut pid);
        pid == std::process::id()
    }
}
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    EnumWindows, GetClassNameW, GetCursorPos, GetForegroundWindow, GetGUIThreadInfo, GetWindowRect,
    GetWindowThreadProcessId, HWND_BROADCAST, IsWindow, IsWindowVisible, KillTimer, LoadCursorW,
    MessageBoxW, PostMessageW, RegisterClassExW, RegisterWindowMessageW, SendMessageW, SetTimer,
    SetWindowPos, ShowWindow, SystemParametersInfoW, TrackPopupMenu, UpdateLayeredWindow,
    CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, GUITHREADINFO, ULW_ALPHA, WS_EX_LAYERED,
    IDC_ARROW,
    MB_ICONINFORMATION, MB_OK, MF_CHECKED, MF_POPUP, MF_SEPARATOR, MF_STRING, MA_NOACTIVATE,
    SPI_GETWORKAREA, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SW_HIDE,
    SW_SHOWNOACTIVATE,
    TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, WINDOWPOS, WM_CAPTURECHANGED, WM_CLOSE,
    WM_ERASEBKGND, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_NCHITTEST,
    WM_PAINT,
    WM_RBUTTONUP, WM_TIMER, WM_WINDOWPOSCHANGING, WNDCLASSEXW, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use zim_core::symbols::CATEGORIES;
use zim_core::theme::{Theme, ThemeName};

const CLASS_NAME: &str = "ZimCandidateWindow";
const MAX_ROW_WIDTH: i32 = 760;
const ITEM_HEIGHT: i32 = 40;
const ROW_GAP: i32 = 4;
const PADDING_X: i32 = 8;
const PADDING_Y: i32 = 6;
const LABEL_WIDTH: i32 = 44;
const PREEDIT_HEIGHT: i32 = 34;
const PREEDIT_FONT: i32 = 18;

#[derive(Debug, Clone)]
struct Item {
    text: String,
    width: i32,
    selected: bool,
}

#[derive(Debug, Clone)]
struct Row {
    items: Vec<Item>,
}

#[derive(Clone)]
struct RenderState {
    theme: Theme,
    label_width: i32,
    rows: Vec<Row>,
    label: Option<String>,
    preedit: Option<String>,
    preedit_caret: usize,
    preedit_height: i32,
    width: i32,
    height: i32,
}

// HWND is only touched on the thread that owns the window (the hook/message loop thread).
static RENDER: Lazy<Mutex<Option<RenderState>>> = Lazy::new(|| Mutex::new(None));

thread_local! {
    static CANDIDATE_CLICK: RefCell<Option<Box<dyn Fn(usize)>>> = const { RefCell::new(None) };
}

/// Register a callback invoked with the clicked candidate index.
pub fn set_candidate_click_handler(handler: impl Fn(usize) + 'static) {
    CANDIDATE_CLICK.with(|slot| *slot.borrow_mut() = Some(Box::new(handler)));
}

pub fn clear_candidate_click_handler() {
    CANDIDATE_CLICK.with(|slot| *slot.borrow_mut() = None);
}

fn candidate_hit_test(state: &RenderState, x: i32, y: i32) -> Option<usize> {
    let mut index = 0usize;
    for (row_index, row) in state.rows.iter().enumerate() {
        let row_top =
            PADDING_Y + state.preedit_height + row_index as i32 * (ITEM_HEIGHT + ROW_GAP);
        let row_bottom = row_top + ITEM_HEIGHT;
        let mut cursor = PADDING_X;
        if row_index == 0 && state.label.is_some() {
            cursor += state.label_width;
        }
        for item in &row.items {
            if y >= row_top && y <= row_bottom && x >= cursor && x <= cursor + item.width {
                return Some(index);
            }
            cursor += item.width;
            index += 1;
        }
    }
    None
}

pub struct CandidateView<'a> {
    pub items: &'a [String],
    pub selected: usize,
    pub label: Option<&'a str>,
    pub theme: Theme,
    /// Optional raw composing text (with display-only separators) shown in a
    /// line above the candidate rows, with our own visible caret.
    pub preedit: Option<&'a str>,
    /// Caret offset inside `preedit`, counted in chars.
    pub preedit_caret: usize,
}

/// Win32 window classes are process-global by name. A host that keeps an old
/// TSF DLL loaded while loading a newer one would otherwise get the old
/// module's WndProc for new windows. Scope each class name by the address of
/// its creator inside this module so old and new DLL builds can coexist.
fn scoped_class(base: &str, tag: usize) -> Vec<u16> {
    format!("{base}_{tag:x}")
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect()
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn rgb(hex: u32) -> u32 {
    let r = (hex >> 16) & 0xFF;
    let g = (hex >> 8) & 0xFF;
    let b = hex & 0xFF;
    r | (g << 8) | (b << 16)
}

fn blend_hex(a: u32, b: u32, t: f32) -> u32 {
    let channel = |shift: u32| -> u32 {
        let x = ((a >> shift) & 0xFF) as f32;
        let y = ((b >> shift) & 0xFF) as f32;
        ((x * (1.0 - t) + y * t).round() as u32).min(255) << shift
    };
    channel(16) | channel(8) | channel(0)
}

fn text_width(text: &str, font_px: i32) -> i32 {
    text.chars()
        .map(|c| if c.is_ascii() { font_px * 9 / 16 } else { font_px })
        .sum()
}

fn layout(view: &CandidateView<'_>) -> RenderState {
    let font_px = 17;
    // Labels such as "人名 1/3" or "主题" must never be clipped: size the label
    // column from its actual text width instead of a fixed 44px box.
    let label_width = view
        .label
        .as_ref()
        .map(|label| (text_width(label, font_px) + 16).max(LABEL_WIDTH))
        .unwrap_or(0);
    let mut rows: Vec<Row> = Vec::new();
    let mut current = Row { items: Vec::new() };
    let mut current_width = if view.label.is_some() {
        label_width
    } else {
        0
    };

    for (index, text) in view.items.iter().enumerate() {
        let number = format!("{} ", index + 1);
        let label = format!("{number}{text}");
        let width = text_width(&label, font_px) + 24;
        let needed = if current.items.is_empty() && rows.is_empty() {
            current_width + width
        } else {
            current_width + width
        };
        if !current.items.is_empty() && needed > MAX_ROW_WIDTH {
            rows.push(current);
            current = Row { items: Vec::new() };
            current_width = 0;
        }
        current_width += width;
        current.items.push(Item {
            text: label,
            width,
            selected: index == view.selected,
        });
    }
    if !current.items.is_empty() {
        rows.push(current);
    }

    let content_width = rows
        .iter()
        .enumerate()
        .map(|(i, row)| {
            let row_width: i32 = row.items.iter().map(|it| it.width).sum();
            if i == 0 && view.label.is_some() {
                row_width + label_width
            } else {
                row_width
            }
        })
        .max()
        .unwrap_or(160);
    let preedit_width = view
        .preedit
        .as_ref()
        .map(|text| text_width(text, PREEDIT_FONT) + 28)
        .unwrap_or(0);
    let preedit_height = if view.preedit.is_some() {
        PREEDIT_HEIGHT
    } else {
        0
    };
    let width = content_width.max(preedit_width) + PADDING_X * 2;
    let height = preedit_height
        + rows.len() as i32 * ITEM_HEIGHT
        + (rows.len() as i32 - 1).max(0) * ROW_GAP
        + PADDING_Y * 2;

    RenderState {
        theme: view.theme,
        label_width,
        rows,
        label: view.label.map(str::to_owned),
        preedit: view.preedit.map(str::to_owned),
        preedit_caret: view.preedit_caret,
        preedit_height,
        width: width.max(160),
        height,
    }
}

fn caret_anchor() -> (i32, i32) {
    unsafe {
        let fg = GetForegroundWindow();
        if !fg.is_null() {
            let tid = GetWindowThreadProcessId(fg, std::ptr::null_mut());
            let mut info: GUITHREADINFO = std::mem::zeroed();
            info.cbSize = std::mem::size_of::<GUITHREADINFO>() as u32;
            if tid != 0 && GetGUIThreadInfo(tid, &mut info) != 0 && !info.hwndCaret.is_null() {
                let mut point = POINT {
                    x: info.rcCaret.left,
                    y: info.rcCaret.bottom,
                };
                if ClientToScreen(info.hwndCaret, &mut point) != 0 {
                    return (point.x, point.y + 10);
                }
            }
        }
        let mut pt = POINT { x: 0, y: 0 };
        GetCursorPos(&mut pt);
        (pt.x, pt.y + 18)
    }
}

fn position_and_show(hwnd: HWND, state: &RenderState, anchor: Option<(i32, i32)>) {
    unsafe {
        let (mut x, mut y) = anchor.unwrap_or_else(caret_anchor);
        let mut work: RECT = std::mem::zeroed();
        SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            &mut work as *mut RECT as *mut c_void,
            0,
        );
        let work_left = if work.right > work.left { work.left } else { 0 };
        let work_top = if work.bottom > work.top { work.top } else { 0 };
        let work_right = if work.right > work.left {
            work.right
        } else {
            1920
        };
        let work_bottom = if work.bottom > work.top {
            work.bottom
        } else {
            1080
        };
        if x + state.width > work_right - 8 {
            x = (work_right - state.width - 8).max(work_left + 8);
        }
        if x < work_left + 8 {
            x = work_left + 8;
        }
        if y + state.height > work_bottom - 8 {
            y = (y - state.height - 28).max(work_top + 8);
        }
        SetWindowPos(
            hwnd,
            windows_sys::Win32::UI::WindowsAndMessaging::HWND_TOPMOST,
            x,
            y,
            state.width,
            state.height,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
        InvalidateRect(hwnd, std::ptr::null(), 1);
        UpdateWindow(hwnd);
    }
}

pub fn create() -> Result<isize, String> {
    unsafe {
        let hinstance = GetModuleHandleW(std::ptr::null());
        let class = scoped_class(CLASS_NAME, create as fn() -> Result<isize, String> as usize);
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: std::ptr::null_mut(),
            hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: class.as_ptr(),
            hIconSm: std::ptr::null_mut(),
        };
        if RegisterClassExW(&wc) == 0 && GetLastError() != 1410 {
            // 1410 = ERROR_CLASS_ALREADY_EXISTS (the DLL can be activated
            // several times in the same host process).
            return Err("RegisterClassExW failed".into());
        }
        let title = wide("Zim");
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            0,
            0,
            10,
            10,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinstance,
            std::ptr::null_mut(),
        );
        if hwnd.is_null() {
            return Err("CreateWindowExW failed".into());
        }
        Ok(hwnd as isize)
    }
}

pub fn update_window(handle: isize, view: &CandidateView<'_>) {
    update_window_impl(handle, view, None);
}

/// Same as [`update_window`], but positions the popup at an explicit screen
/// coordinate (used by the TSF text service, which gets the caret box from
/// `ITfContextView::GetTextExt`).
pub fn update_window_at(handle: isize, view: &CandidateView<'_>, x: i32, y: i32) {
    update_window_impl(handle, view, Some((x, y)));
}

fn update_window_impl(handle: isize, view: &CandidateView<'_>, anchor: Option<(i32, i32)>) {
    let state = layout(view);
    if let Ok(mut guard) = RENDER.lock() {
        *guard = Some(state.clone());
    }
    // Do not hold the RENDER lock while showing the window: UpdateWindow sends
    // WM_PAINT synchronously and paint() locks RENDER again.
    position_and_show(handle as HWND, &state, anchor);
}

pub fn hide_window(handle: isize) {
    if handle == 0 {
        return;
    }
    unsafe {
        ShowWindow(handle as HWND, SW_HIDE);
    }
}

/// True while `handle` refers to a live window in this process.
pub fn is_window(handle: isize) -> bool {
    handle != 0 && unsafe { IsWindow(handle as HWND) != 0 }
}

/// Destroy a window created by this module. Must be called on the thread that
/// owns it (the TSF Deactivate callback runs on that thread).
pub fn destroy_window(handle: isize) {
    if handle != 0 {
        unsafe {
            DestroyWindow(handle as HWND);
        }
    }
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        WM_LBUTTONUP => {
            let x = (lparam & 0xFFFF) as i16 as i32;
            let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
            let hit = RENDER
                .lock()
                .ok()
                .and_then(|guard| guard.as_ref().and_then(|state| candidate_hit_test(state, x, y)));
            if let Some(index) = hit {
                CANDIDATE_CLICK.with(|slot| {
                    if let Some(handler) = slot.borrow().as_ref() {
                        handler(index);
                    }
                });
            }
            0
        }
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            paint(hwnd);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn make_font(height: i32, weight: u32) -> HFONT {
    make_font_face("Microsoft YaHei UI", height, weight)
}

fn make_font_face(face_name: &str, height: i32, weight: u32) -> HFONT {
    make_font_face_quality(face_name, height, weight, CLEARTYPE_QUALITY as u32)
}

fn make_font_face_quality(face_name: &str, height: i32, weight: u32, quality: u32) -> HFONT {
    let face = wide(face_name);
    unsafe {
        CreateFontW(
            -height,
            0,
            0,
            0,
            weight as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            OUT_DEFAULT_PRECIS as u32,
            CLIP_DEFAULT_PRECIS as u32,
            quality,
            (DEFAULT_PITCH | FF_DONTCARE) as u32,
            face.as_ptr(),
        )
    }
}

fn paint(hwnd: HWND) {
    let guard = match RENDER.lock() {
        Ok(g) => g,
        Err(_) => return,
    };
    let Some(state) = guard.as_ref() else {
        return;
    };
    unsafe {
        let mut ps: PAINTSTRUCT = std::mem::zeroed();
        let hdc: HDC = BeginPaint(hwnd, &mut ps);
        let mut client: RECT = std::mem::zeroed();
        windows_sys::Win32::UI::WindowsAndMessaging::GetClientRect(hwnd, &mut client);

        // Background.
        let bg_brush = CreateSolidBrush(rgb(state.theme.surface));
        FillRect(hdc, &client, bg_brush);
        DeleteObject(bg_brush as HGDIOBJ);

        // Border.
        let border_brush = CreateSolidBrush(rgb(state.theme.border));
        let top = RECT {
            left: 0,
            top: 0,
            right: client.right,
            bottom: 1,
        };
        let bottom = RECT {
            left: 0,
            top: client.bottom - 1,
            right: client.right,
            bottom: client.bottom,
        };
        let left = RECT {
            left: 0,
            top: 0,
            right: 1,
            bottom: client.bottom,
        };
        let right = RECT {
            left: client.right - 1,
            top: 0,
            right: client.right,
            bottom: client.bottom,
        };
        FillRect(hdc, &top, border_brush);
        FillRect(hdc, &bottom, border_brush);
        FillRect(hdc, &left, border_brush);
        FillRect(hdc, &right, border_brush);
        DeleteObject(border_brush as HGDIOBJ);

        SetBkMode(hdc, TRANSPARENT as i32);
        let normal_font = make_font(15, FW_NORMAL);
        let bold_font = make_font(15, FW_SEMIBOLD);
        let preedit_font = make_font(PREEDIT_FONT, FW_NORMAL);

        if let Some(preedit) = &state.preedit {
            let top = PADDING_Y;
            let left = PADDING_X;
            let mut rect = RECT {
                left,
                top,
                right: client.right - PADDING_X,
                bottom: top + PREEDIT_HEIGHT - 4,
            };
            let old = SelectObject(hdc, preedit_font as HGDIOBJ);
            SetTextColor(hdc, rgb(state.theme.text));
            let wpreedit = wide(preedit);
            DrawTextW(
                hdc,
                wpreedit.as_ptr(),
                preedit.encode_utf16().count() as i32,
                &mut rect,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            );
            // Measure the prefix with the same font that drew the preedit so
            // the caret bar sits exactly between the right two letters.
            let prefix: String = preedit.chars().take(state.preedit_caret).collect();
            let wprefix: Vec<u16> = prefix.encode_utf16().collect();
            let mut size = SIZE { cx: 0, cy: 0 };
            if wprefix.is_empty() {
                let _ = GetTextExtentPoint32W(
                    hdc,
                    std::ptr::null(),
                    0,
                    &mut size,
                );
            } else {
                let _ = GetTextExtentPoint32W(
                    hdc,
                    wprefix.as_ptr(),
                    wprefix.len() as i32,
                    &mut size,
                );
            }
            let caret_x = (left + size.cx).clamp(left, client.right - PADDING_X - 4);
            let caret_top = top + 5;
            let caret_bottom = top + PREEDIT_HEIGHT - 9;
            if caret_bottom > caret_top {
                let caret = RECT {
                    left: caret_x - 1,
                    top: caret_top,
                    right: caret_x + 2,
                    bottom: caret_bottom,
                };
                let brush = CreateSolidBrush(rgb(state.theme.accent));
                FillRect(hdc, &caret, brush);
                DeleteObject(brush as HGDIOBJ);
            }
            SelectObject(hdc, old);
            // Subtle divider between the composing line and candidates.
            let divider = RECT {
                left: 1,
                top: top + PREEDIT_HEIGHT - 2,
                right: client.right - 1,
                bottom: top + PREEDIT_HEIGHT - 1,
            };
            let line = CreateSolidBrush(rgb(state.theme.border));
            FillRect(hdc, &divider, line);
            DeleteObject(line as HGDIOBJ);
        }

        let mut y = PADDING_Y + state.preedit_height;
        for (row_index, row) in state.rows.iter().enumerate() {
            let mut x = PADDING_X;
            if row_index == 0 {
                if let Some(label) = &state.label {
                    let old = SelectObject(hdc, normal_font as HGDIOBJ);
                    SetTextColor(hdc, rgb(state.theme.muted));
                    let mut rect = RECT {
                        left: x,
                        top: y,
                        right: x + state.label_width,
                        bottom: y + ITEM_HEIGHT,
                    };
                    let wlabel = wide(label);
                    DrawTextW(
                        hdc,
                        wlabel.as_ptr(),
                        label.encode_utf16().count() as i32,
                        &mut rect,
                        DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                    );
                    SelectObject(hdc, old);
                    x += state.label_width;
                }
            }
            for item in &row.items {
                let rect = RECT {
                    left: x,
                    top: y,
                    right: x + item.width,
                    bottom: y + ITEM_HEIGHT,
                };
                if item.selected {
                    let region = CreateRoundRectRgn(
                        rect.left,
                        rect.top,
                        rect.right,
                        rect.bottom,
                        16,
                        16,
                    );
                    let accent = CreateSolidBrush(rgb(state.theme.accent));
                    FillRgn(hdc, region, accent);
                    DeleteObject(accent as HGDIOBJ);
                    DeleteObject(region as HGDIOBJ);
                }
                let font = if item.selected {
                    bold_font
                } else {
                    normal_font
                };
                let old = SelectObject(hdc, font as HGDIOBJ);
                let color = if item.selected {
                    state.theme.accent_ink
                } else {
                    state.theme.text
                };
                SetTextColor(hdc, rgb(color));
                let wtext = wide(&item.text);
                let mut text_rect = rect;
                DrawTextW(
                    hdc,
                    wtext.as_ptr(),
                    item.text.encode_utf16().count() as i32,
                    &mut text_rect,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                );
                SelectObject(hdc, old);
                x += item.width;
            }
            y += ITEM_HEIGHT + ROW_GAP;
        }
        DeleteObject(normal_font as HGDIOBJ);
        DeleteObject(bold_font as HGDIOBJ);
        DeleteObject(preedit_font as HGDIOBJ);
        EndPaint(hwnd, &ps);
    }
}

// ---------------------------------------------------------------------------
// Floating status bar (Z badge + 中/英 mode indicator, draggable)
// ---------------------------------------------------------------------------

const STATUS_CLASS: &str = "ZimStatusBarWindow";
const STATUS_WIDTH: i32 = 284;
const STATUS_HEIGHT: i32 = 40;
const STATUS_GRIP_LEFT: i32 = 6;
const STATUS_GRIP_RIGHT: i32 = 20;
const WM_MOUSELEAVE: u32 = 0x02A3;

struct StatusState {
    theme: Theme,
    chinese: bool,
    full_width: bool,
    hovered: Option<ToolbarButton>,
}

static STATUS: Lazy<Mutex<Option<StatusState>>> = Lazy::new(|| Mutex::new(None));
static STATUS_POSITIONED_HANDLE: AtomicIsize = AtomicIsize::new(0);

fn status_class() -> Vec<u16> {
    scoped_class(
        STATUS_CLASS,
        create_status_bar as fn() -> Result<isize, String> as usize,
    )
}

thread_local! {
    /// Optional guard polled while the toolbar is alive; returning false hides
    /// it (used by TSF to disappear as soon as another input method is active).
    static STATUS_VISIBILITY_CHECK: RefCell<Option<Box<dyn Fn() -> bool>>> =
        const { RefCell::new(None) };
}

pub fn set_status_bar_visibility_check(handler: impl Fn() -> bool + 'static) {
    STATUS_VISIBILITY_CHECK.with(|slot| {
        *slot.borrow_mut() = Some(Box::new(handler));
    });
}

pub fn create_status_bar() -> Result<isize, String> {
    unsafe {
        let hinstance = GetModuleHandleW(std::ptr::null());
        let class = status_class();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(status_wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: std::ptr::null_mut(),
            hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: class.as_ptr(),
            hIconSm: std::ptr::null_mut(),
        };
        if RegisterClassExW(&wc) == 0 && GetLastError() != 1410 {
            return Err("RegisterClassExW failed".into());
        }
        let title = wide("Zim 状态栏");
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            0,
            0,
            STATUS_WIDTH,
            STATUS_HEIGHT,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinstance,
            std::ptr::null_mut(),
        );
        if hwnd.is_null() {
            return Err("CreateWindowExW failed".into());
        }
        install_status_tooltips(hwnd);
        Ok(hwnd as isize)
    }
}

fn toolbar_tooltip(button: ToolbarButton) -> &'static str {
    match button {
        ToolbarButton::Menu => "输入法菜单",
        ToolbarButton::Language => "切换中/英文",
        ToolbarButton::FullWidth => "切换全角/半角",
        ToolbarButton::Symbols => "符号表",
        ToolbarButton::SoftKeyboard => "软键盘",
        ToolbarButton::Voice => "语音输入（点击开始/停止；按住 Shift+Win 说话）",
        ToolbarButton::Settings => "输入法设置",
    }
}

/// Tooltip controls may keep reading `lpszText` after `TTM_ADDTOOLW`, so
/// every tool string lives for the whole process instead of on the stack.
static STATUS_TOOLTIP_TEXTS: Lazy<Vec<Vec<u16>>> = Lazy::new(|| {
    TOOLBAR_ITEMS
        .iter()
        .map(|(_, button)| {
            toolbar_tooltip(*button)
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect()
        })
        .collect()
});

/// Attach one native tooltip region to each toolbar icon so hovering shows
/// the equivalent text label.
fn install_status_tooltips(hwnd: HWND) {
    unsafe {
        let icc = INITCOMMONCONTROLSEX {
            dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_WIN95_CLASSES,
        };
        let _ = InitCommonControlsEx(&icc);
        let class = wide("tooltips_class32");
        let tip = CreateWindowExW(
            WS_EX_TOPMOST,
            class.as_ptr(),
            std::ptr::null(),
            WS_POPUP | TTS_ALWAYSTIP | TTS_NOPREFIX,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            hwnd,
            std::ptr::null_mut(),
            GetModuleHandleW(std::ptr::null()),
            std::ptr::null_mut(),
        );
        if tip.is_null() {
            return;
        }
        let _ = SendMessageW(tip, TTM_SETMAXTIPWIDTH, 0, 240);
        for (index, (bx, by, bw, bh, _button)) in toolbar_buttons().into_iter().enumerate() {
            let mut info = TTTOOLINFOW::default();
            info.cbSize = std::mem::size_of::<TTTOOLINFOW>() as u32;
            info.uFlags = TTF_SUBCLASS;
            info.hwnd = hwnd;
            info.uId = index + 1;
            info.rect = RECT {
                left: bx,
                top: by,
                right: bx + bw,
                bottom: by + bh,
            };
            if let Some(text) = STATUS_TOOLTIP_TEXTS.get(index) {
                info.lpszText = text.as_ptr() as *mut u16;
            }
            let _ = SendMessageW(tip, TTM_ADDTOOLW, 0, &info as *const _ as LPARAM);
        }
    }
}

/// Store theme/mode and arm the 200ms visibility timer without showing the
/// window yet. TSF calls this on every focus/activation so the timer keeps
/// polling even when the toolbar starts hidden (for example while the IME
/// switcher overlay is still the foreground window during Activate).
pub fn prepare_status_bar(handle: isize, theme: Theme, chinese: bool, full_width: bool) {
    if handle == 0 || !is_window(handle) {
        return;
    }
    if let Ok(mut guard) = STATUS.lock() {
        if let Some(state) = guard.as_mut() {
            state.theme = theme;
            state.chinese = chinese;
            state.full_width = full_width;
        } else {
            *guard = Some(StatusState {
                theme,
                chinese,
                full_width,
                hovered: None,
            });
        }
    }
    unsafe {
        SetTimer(handle as HWND, 1, 200, None);
    }
}

pub fn show_status_bar(handle: isize, theme: Theme, chinese: bool, full_width: bool) {
    if handle == 0 || !is_window(handle) {
        return;
    }
    prepare_status_bar(handle, theme, chinese, full_width);
    unsafe {
        let hwnd = handle as HWND;
        if STATUS_POSITIONED_HANDLE.load(Ordering::Relaxed) != handle {
            let mut work: RECT = std::mem::zeroed();
            SystemParametersInfoW(
                SPI_GETWORKAREA,
                0,
                &mut work as *mut RECT as *mut c_void,
                0,
            );
            let (right, bottom) = if work.right > work.left && work.bottom > work.top {
                (work.right, work.bottom)
            } else {
                (1920, 1040)
            };
            let x = (right - STATUS_WIDTH - 16).max(8);
            let y = (bottom - STATUS_HEIGHT - 16).max(8);
            SetWindowPos(
                hwnd,
                windows_sys::Win32::UI::WindowsAndMessaging::HWND_TOPMOST,
                x,
                y,
                STATUS_WIDTH,
                STATUS_HEIGHT,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            STATUS_POSITIONED_HANDLE.store(handle, Ordering::Relaxed);
        } else {
            SetWindowPos(
                hwnd,
                windows_sys::Win32::UI::WindowsAndMessaging::HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
        InvalidateRect(hwnd, std::ptr::null(), 1);
        UpdateWindow(hwnd);
    }
}

pub fn hide_status_bar(handle: isize) {
    if handle != 0 && is_window(handle) {
        unsafe {
            ShowWindow(handle as HWND, SW_HIDE);
        }
        if let Ok(mut guard) = STATUS.lock() {
            if let Some(state) = guard.as_mut() {
                state.hovered = None;
            }
        }
    }
}

/// Destroy one toolbar window and stop its visibility timer. Must run on the
/// window's owning thread (TSF Deactivate does this for each activation).
pub fn destroy_status_bar(handle: isize) {
    if handle == 0 || !is_window(handle) {
        return;
    }
    unsafe {
        KillTimer(handle as HWND, 1);
        DestroyWindow(handle as HWND);
    }
    if STATUS_POSITIONED_HANDLE.load(Ordering::Relaxed) == handle {
        STATUS_POSITIONED_HANDLE.store(0, Ordering::Relaxed);
    }
    if let Ok(mut guard) = STATUS.lock() {
        if let Some(state) = guard.as_mut() {
            state.hovered = None;
        }
    }
}

struct StatusCleanupCtx {
    self_pid: u32,
    keep: isize,
    keep_class: Vec<u16>,
    closed: usize,
}

unsafe extern "system" fn enum_old_status_windows(hwnd: HWND, lparam: LPARAM) -> i32 {
    let ctx = &mut *(lparam as *mut StatusCleanupCtx);
    if hwnd as isize == ctx.keep {
        return 1;
    }
    let mut pid = 0u32;
    GetWindowThreadProcessId(hwnd, &mut pid);
    if pid != ctx.self_pid {
        return 1;
    }
    let mut name = [0u16; 128];
    let len = GetClassNameW(hwnd, name.as_mut_ptr(), name.len() as i32);
    if len <= 0 {
        return 1;
    }
    let name = &name[..len as usize];
    let prefix: Vec<u16> = STATUS_CLASS.encode_utf16().collect();
    if !name.starts_with(&prefix) {
        return 1;
    }
    // Other threads using this same DLL build keep their own status window;
    // windows from older DLL versions loaded in this process are stale.
    if name == ctx.keep_class.as_slice() {
        return 1;
    }
    if PostMessageW(hwnd, WM_CLOSE, 0, 0) != 0 {
        ctx.closed += 1;
    }
    1
}

/// Ask windows belonging to older Zim TSF DLL builds in this process to close.
/// A long-lived host can keep an old DLL loaded after an upgrade; its leaked
/// toolbars would otherwise overlap the new toolbar forever.
pub fn close_old_status_bars_except(keep: isize) -> usize {
    let class = status_class();
    let keep_class = class[..class.len().saturating_sub(1)].to_vec();
    let mut ctx = StatusCleanupCtx {
        self_pid: std::process::id(),
        keep,
        keep_class,
        closed: 0,
    };
    unsafe {
        EnumWindows(Some(enum_old_status_windows), &mut ctx as *mut _ as LPARAM);
    }
    ctx.closed
}

fn process_image_path(pid: u32) -> Option<String> {
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return None;
        }
        let mut buffer = [0u16; 1024];
        let mut len = buffer.len() as u32;
        let ok = QueryFullProcessImageNameW(process, 0, buffer.as_mut_ptr(), &mut len);
        CloseHandle(process);
        if ok != 0 {
            Some(String::from_utf16_lossy(&buffer[..len as usize]))
        } else {
            None
        }
    }
}

struct StaleStatusCtx {
    fg_pid: u32,
    fg_tid: u32,
    closed: usize,
}

unsafe extern "system" fn enum_stale_status_windows(hwnd: HWND, lparam: LPARAM) -> i32 {
    let ctx = &mut *(lparam as *mut StaleStatusCtx);
    if IsWindowVisible(hwnd) == 0 {
        return 1;
    }
    let mut name = [0u16; 128];
    let len = GetClassNameW(hwnd, name.as_mut_ptr(), name.len() as i32);
    if len <= 0 {
        return 1;
    }
    let prefix: Vec<u16> = STATUS_CLASS.encode_utf16().collect();
    if !name[..len as usize].starts_with(&prefix) {
        return 1;
    }
    let mut pid = 0u32;
    let tid = GetWindowThreadProcessId(hwnd, &mut pid);
    if pid == ctx.fg_pid && tid == ctx.fg_tid {
        return 1;
    }
    // The standalone hook host owns its toolbar for the whole session; it is
    // not attached to the foreground window's TSF thread.
    if let Some(path) = process_image_path(pid) {
        let lower = path.to_ascii_lowercase();
        if lower.ends_with("\\zim-ime.exe") || lower.ends_with("/zim-ime.exe") {
            return 1;
        }
        if PostMessageW(hwnd, WM_CLOSE, 0, 0) != 0 {
            ctx.closed += 1;
        }
    }
    1
}

/// Close visible Zim status bars whose owning thread is not the foreground
/// thread. Called periodically by the voice daemon to remove toolbars leaked
/// by older TSF builds in long-lived host processes.
pub fn close_stale_status_bars() -> usize {
    let fg = unsafe { GetForegroundWindow() };
    let mut fg_pid = 0u32;
    let fg_tid = if fg.is_null() {
        0
    } else {
        unsafe { GetWindowThreadProcessId(fg, &mut fg_pid) }
    };
    let mut ctx = StaleStatusCtx {
        fg_pid,
        fg_tid,
        closed: 0,
    };
    unsafe {
        EnumWindows(Some(enum_stale_status_windows), &mut ctx as *mut _ as LPARAM);
    }
    ctx.closed
}

thread_local! {
    static STATUS_HANDLER: RefCell<Option<Box<dyn Fn(StatusAction)>>> = const { RefCell::new(None) };
    static SYMBOL_HANDLER: RefCell<Option<Box<dyn Fn(&str)>>> = const { RefCell::new(None) };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusAction {
    ToggleLanguage,
    OpenSettings,
    OpenSymbols,
    OpenSoftKeyboard,
    OpenVoice,
    OpenVoiceDesk,
    ToggleFullWidth,
    CycleTheme,
    SetTheme(ThemeName),
    ShowAbout,
    ReloadConfig,
}

static CONFIG_CHANGED_MSG: Lazy<u32> = Lazy::new(|| {
    let name = wide("ZimConfigChanged");
    unsafe { RegisterWindowMessageW(name.as_ptr()) }
});

/// Ask every running Zim toolbar (in all host processes) to reload config
/// immediately after the settings window saves it.
pub fn notify_config_changed() {
    unsafe {
        let _ = PostMessageW(HWND_BROADCAST, *CONFIG_CHANGED_MSG, 0, 0);
    }
}

/// Register a callback for items chosen from the status bar menu. The
/// callback runs on the thread that owns the status bar window.
pub fn set_status_bar_handler(handler: impl Fn(StatusAction) + 'static) {
    STATUS_HANDLER.with(|slot| {
        *slot.borrow_mut() = Some(Box::new(handler));
    });
}

pub fn clear_status_bar_handler() {
    STATUS_HANDLER.with(|slot| {
        *slot.borrow_mut() = None;
    });
}

/// Register a callback invoked when a symbol is chosen in the symbol palette.
pub fn set_symbol_handler(handler: impl Fn(&str) + 'static) {
    SYMBOL_HANDLER.with(|slot| {
        *slot.borrow_mut() = Some(Box::new(handler));
    });
}

pub fn clear_symbol_handler() {
    SYMBOL_HANDLER.with(|slot| {
        *slot.borrow_mut() = None;
    });
}

fn dispatch_status_action(action: StatusAction) {
    let handled = STATUS_HANDLER.with(|slot| {
        if let Some(handler) = slot.borrow().as_ref() {
            handler(action);
            true
        } else {
            false
        }
    });
    if handled {
        return;
    }
    match action {
        StatusAction::OpenSettings => {
            if !launch_desktop_app(false, false) {
                show_info_message("Zim 输入法", "未找到 Zim 设置程序，请重新运行安装脚本。");
            }
        }
        StatusAction::OpenVoice => {
            if !toggle_voice_toggle() {
                show_info_message("Zim 输入法", "未找到语音输入程序，请重新运行安装脚本。");
            }
        }
        StatusAction::OpenVoiceDesk => {
            if !launch_desktop_app(true, false) {
                show_info_message("Zim 输入法", "未找到语音转写程序，请重新运行安装脚本。");
            }
        }
        StatusAction::ShowAbout => {
            let _ = launch_desktop_app(false, true);
        }
        StatusAction::OpenSoftKeyboard => {}
        _ => {}
    }
}

fn desktop_candidates() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(path) = std::env::var_os("ZIM_DESKTOP_EXE") {
        out.push(PathBuf::from(path));
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        out.push(PathBuf::from(local).join("zim").join("zim-desktop.exe"));
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            out.push(dir.join("zim-desktop.exe"));
            if let Some(target) = dir.parent() {
                out.push(target.join("debug").join("zim-desktop.exe"));
                out.push(target.join("release").join("zim-desktop.exe"));
            }
        }
    }
    out
}

/// Launch the desktop app (settings / voice transcription window).
pub fn launch_desktop_app(voice: bool, about: bool) -> bool {
    for path in desktop_candidates() {
        if !path.is_file() {
            continue;
        }
        let mut command = Command::new(&path);
        if voice {
            command.arg("--voice");
        }
        if about {
            command.arg("--about");
        }
        if command.spawn().is_ok() {
            return true;
        }
    }
    false
}

fn voice_exe_candidates() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(path) = std::env::var_os("ZIM_VOICE_EXE") {
        out.push(PathBuf::from(path));
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        out.push(PathBuf::from(local).join("zim").join("zim-voice.exe"));
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            out.push(dir.join("zim-voice.exe"));
            if let Some(target) = dir.parent() {
                out.push(target.join("debug").join("zim-voice.exe"));
                out.push(target.join("release").join("zim-voice.exe"));
            }
        }
    }
    out
}

fn launch_voice_with_args(args: &[&str]) -> bool {
    for path in voice_exe_candidates() {
        if !path.is_file() {
            continue;
        }
        if Command::new(&path).args(args).spawn().is_ok() {
            return true;
        }
    }
    false
}

/// Start the single-instance background Shift+Win push-to-talk monitor.
pub fn launch_voice_daemon() -> bool {
    launch_voice_with_args(&["--ptt-daemon"])
}

/// Push-to-talk voice input: records while Shift+Win are held and transcribes
/// as soon as either key is released.
pub fn launch_voice_hold_keys() -> bool {
    launch_voice_with_args(&["--hold-keys"])
}

/// Toolbar/menu voice button: click once to start recording, click again to
/// stop and submit. Coordinates with the running toggle helper through a named
/// event so no second microphone recorder is started.
pub fn toggle_voice_toggle() -> bool {
    let mutex_name = wide("Local\\ZimVoiceToggle");
    let event_name = wide("Local\\ZimVoiceToggleStop");
    unsafe {
        // SYNCHRONIZE = 0x00100000
        let existing = OpenMutexW(0x0010_0000, 0, mutex_name.as_ptr());
        if !existing.is_null() {
            let event = OpenEventW(EVENT_MODIFY_STATE, 0, event_name.as_ptr());
            if !event.is_null() {
                let _ = SetEvent(event);
                CloseHandle(event);
            }
            CloseHandle(existing);
            return true;
        }
    }
    launch_voice_with_args(&["--toggle"])
}

/// Send a single physical-style key press/release (for Backspace, Enter, Esc
/// when the soft keyboard is not composing). Injected keys bypass the hook
/// host's low-level hook and reach the focused control normally.
pub fn send_virtual_key(vk: u16) {
    let scan = unsafe { MapVirtualKeyW(u32::from(vk), MAPVK_VK_TO_VSC) as u16 };
    let event = |flags: u32| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    let events = [event(0), event(KEYEVENTF_KEYUP)];
    unsafe {
        SendInput(
            events.len() as u32,
            events.as_ptr(),
            std::mem::size_of::<INPUT>() as i32,
        );
    }
}

pub fn show_info_message(title: &str, text: &str) {
    unsafe {
        let t = wide(title);
        let m = wide(text);
        MessageBoxW(
            std::ptr::null_mut(),
            m.as_ptr(),
            t.as_ptr(),
            MB_OK | MB_ICONINFORMATION,
        );
    }
}

/// Keep a popup window inside the work area of its current monitor, so it can
/// never be moved into the taskbar or off-screen.
unsafe fn clamp_windowpos(pos: *mut WINDOWPOS) {
    if pos.is_null() {
        return;
    }
    let p = &mut *pos;
    if p.flags & SWP_NOMOVE != 0 {
        return;
    }
    let width = if p.cx > 0 { p.cx } else { STATUS_WIDTH.max(160) };
    let height = if p.cy > 0 { p.cy } else { STATUS_HEIGHT.max(38) };
    let center = POINT {
        x: p.x + width / 2,
        y: p.y + height / 2,
    };
    let monitor = MonitorFromPoint(center, MONITOR_DEFAULTTONEAREST);
    if monitor.is_null() {
        return;
    }
    let mut info: MONITORINFO = std::mem::zeroed();
    info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
    if GetMonitorInfoW(monitor, &mut info) == 0 {
        return;
    }
    let work = info.rcWork;
    let max_x = (work.right - width).max(work.left);
    let max_y = (work.bottom - height).max(work.top);
    p.x = p.x.clamp(work.left, max_x);
    p.y = p.y.clamp(work.top, max_y);
}

const ID_TOGGLE_MODE: u32 = 1;
const ID_SYMBOLS: u32 = 2;
const ID_SOFT_KEYBOARD: u32 = 3;
const ID_VOICE: u32 = 4;
const ID_SETTINGS: u32 = 5;
const ID_ABOUT: u32 = 6;
const ID_VOICE_DESK: u32 = 7;
const ID_FULL_WIDTH: u32 = 8;
const ID_THEME_BASE: u32 = 100;

unsafe fn append_menu(menu: isize, flags: u32, id: usize, label: &str) {
    let text = wide(label);
    AppendMenuW(menu as _, flags, id, text.as_ptr());
}

unsafe fn show_status_menu(hwnd: HWND) {
    let (chinese, full_width, current_theme) = {
        let guard = match STATUS.lock() {
            Ok(g) => g,
            Err(_) => return,
        };
        match guard.as_ref() {
            Some(state) => (state.chinese, state.full_width, state.theme.name),
            None => (true, false, ThemeName::Green),
        }
    };
    let menu = CreatePopupMenu();
    if menu.is_null() {
        return;
    }
    append_menu(
        menu as isize,
        MF_STRING,
        ID_TOGGLE_MODE as usize,
        if chinese {
            "切换为英文模式"
        } else {
            "切换为中文模式"
        },
    );
    append_menu(menu as isize, MF_STRING, ID_SYMBOLS as usize, "符号表");
    append_menu(
        menu as isize,
        MF_STRING,
        ID_SOFT_KEYBOARD as usize,
        "软键盘",
    );
    append_menu(
        menu as isize,
        MF_STRING,
        ID_VOICE as usize,
        "语音输入（点击开始/停止）",
    );
    append_menu(
        menu as isize,
        MF_STRING,
        ID_VOICE_DESK as usize,
        "会议录音转写工作台",
    );
    append_menu(
        menu as isize,
        MF_STRING,
        ID_FULL_WIDTH as usize,
        if full_width {
            "切换为半角"
        } else {
            "切换为全角"
        },
    );
    append_menu(menu as isize, MF_STRING, ID_SETTINGS as usize, "输入法设置");

    let theme_menu = CreatePopupMenu();
    if !theme_menu.is_null() {
        for (index, name) in ThemeName::ALL.iter().enumerate() {
            let flags = MF_STRING | if *name == current_theme { MF_CHECKED } else { 0 };
            append_menu(
                theme_menu as isize,
                flags,
                (ID_THEME_BASE as usize) + index,
                name.label(),
            );
        }
        let label = wide("主题颜色");
        AppendMenuW(menu, MF_POPUP, theme_menu as usize, label.as_ptr());
    }

    AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
    append_menu(menu as isize, MF_STRING, ID_ABOUT as usize, "关于 Zim 输入法");

    let mut pt = POINT { x: 0, y: 0 };
    GetCursorPos(&mut pt);
    // Do not call SetForegroundWindow on the toolbar here: stealing
    // foreground from the host makes TSF report focus loss and can hide the
    // toolbar. The host is already foreground when the user clicks it.
    let command = TrackPopupMenu(
        menu,
        TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY,
        pt.x,
        pt.y,
        0,
        hwnd,
        std::ptr::null(),
    ) as u32;
    let _ = DestroyMenu(menu);

    if command == 0 {
        return;
    }
    let action = if command >= ID_THEME_BASE {
        ThemeName::ALL
            .get((command - ID_THEME_BASE) as usize)
            .copied()
            .map(StatusAction::SetTheme)
    } else {
        match command {
            ID_TOGGLE_MODE => Some(StatusAction::ToggleLanguage),
            ID_SYMBOLS => Some(StatusAction::OpenSymbols),
            ID_SOFT_KEYBOARD => Some(StatusAction::OpenSoftKeyboard),
            ID_VOICE => Some(StatusAction::OpenVoice),
            ID_VOICE_DESK => Some(StatusAction::OpenVoiceDesk),
            ID_FULL_WIDTH => Some(StatusAction::ToggleFullWidth),
            ID_SETTINGS => Some(StatusAction::OpenSettings),
            ID_ABOUT => Some(StatusAction::ShowAbout),
            _ => None,
        }
    };
    if let Some(action) = action {
        dispatch_status_action(action);
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ToolbarButton {
    Menu,
    Language,
    FullWidth,
    Symbols,
    SoftKeyboard,
    Voice,
    Settings,
}

const TOOLBAR_ITEMS: &[(i32, ToolbarButton)] = &[
    (30, ToolbarButton::Menu),
    (34, ToolbarButton::Language),
    (34, ToolbarButton::FullWidth),
    (34, ToolbarButton::Symbols),
    (36, ToolbarButton::SoftKeyboard),
    (34, ToolbarButton::Voice),
    (34, ToolbarButton::Settings),
];

fn toolbar_buttons() -> Vec<(i32, i32, i32, i32, ToolbarButton)> {
    let mut out = Vec::with_capacity(TOOLBAR_ITEMS.len());
    let mut x = STATUS_GRIP_RIGHT + 4;
    let y = 6;
    let height = STATUS_HEIGHT - 12;
    for &(width, button) in TOOLBAR_ITEMS {
        out.push((x, y, width, height, button));
        x += width + 4;
    }
    out
}

fn toolbar_hit(x: i32, y: i32) -> Option<ToolbarButton> {
    for (bx, by, bw, bh, button) in toolbar_buttons() {
        if x >= bx && x <= bx + bw && y >= by && y <= by + bh {
            return Some(button);
        }
    }
    None
}

fn update_status_hover(hwnd: HWND, hovered: Option<ToolbarButton>) {
    let changed = if let Ok(mut guard) = STATUS.lock() {
        if let Some(state) = guard.as_mut() {
            if state.hovered != hovered {
                state.hovered = hovered;
                true
            } else {
                false
            }
        } else {
            false
        }
    } else {
        false
    };
    if changed {
        unsafe {
            InvalidateRect(hwnd, std::ptr::null(), 1);
        }
    }
}

unsafe extern "system" fn status_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == *CONFIG_CHANGED_MSG {
        dispatch_status_action(StatusAction::ReloadConfig);
        return 0;
    }
    match msg {
        WM_TIMER => {
            let visible = STATUS_VISIBILITY_CHECK.with(|slot| {
                slot.borrow().as_ref().map_or(true, |check| check())
            });
            let shown = IsWindowVisible(hwnd) != 0;
            if !visible {
                if shown {
                    ShowWindow(hwnd, SW_HIDE);
                }
            } else if !shown {
                let state = STATUS.lock().ok().and_then(|guard| {
                    guard
                        .as_ref()
                        .map(|status| (status.theme, status.chinese, status.full_width))
                });
                if let Some((theme, chinese, full_width)) = state {
                    show_status_bar(hwnd as isize, theme, chinese, full_width);
                }
            }
            0
        }
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        WM_MOUSEMOVE => {
            let x = (lparam & 0xFFFF) as i16 as i32;
            let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
            update_status_hover(hwnd, toolbar_hit(x, y));
            let mut tme = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: hwnd,
                dwHoverTime: 0,
            };
            let _ = TrackMouseEvent(&mut tme);
            0
        }
        WM_MOUSELEAVE => {
            update_status_hover(hwnd, None);
            0
        }
        WM_NCHITTEST => {
            // The grip on the left drags the toolbar; buttons are clickable.
            let mut pt = POINT { x: 0, y: 0 };
            GetCursorPos(&mut pt);
            let mut rect: RECT = std::mem::zeroed();
            let _ = GetWindowRect(hwnd, &mut rect);
            let x = pt.x - rect.left;
            if x >= STATUS_GRIP_LEFT - 2 && x <= STATUS_GRIP_RIGHT + 2 {
                2 // HTCAPTION (drag)
            } else {
                1 // HTCLIENT
            }
        }
        WM_LBUTTONUP => {
            let x = (lparam & 0xFFFF) as i16 as i32;
            let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
            match toolbar_hit(x, y) {
                Some(ToolbarButton::Menu) => show_status_menu(hwnd),
                Some(ToolbarButton::Language) => dispatch_status_action(StatusAction::ToggleLanguage),
                Some(ToolbarButton::FullWidth) => dispatch_status_action(StatusAction::ToggleFullWidth),
                Some(ToolbarButton::Symbols) => dispatch_status_action(StatusAction::OpenSymbols),
                Some(ToolbarButton::SoftKeyboard) => {
                    dispatch_status_action(StatusAction::OpenSoftKeyboard)
                }
                Some(ToolbarButton::Voice) => dispatch_status_action(StatusAction::OpenVoice),
                Some(ToolbarButton::Settings) => dispatch_status_action(StatusAction::OpenSettings),
                None => {}
            }
            0
        }
        WM_RBUTTONUP => {
            // Global input-method menu on right click.
            show_status_menu(hwnd);
            0
        }
        WM_WINDOWPOSCHANGING => {
            clamp_windowpos(lparam as *mut WINDOWPOS);
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            paint_status_bar(hwnd);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn paint_status_bar(hwnd: HWND) {
    let guard = match STATUS.lock() {
        Ok(g) => g,
        Err(_) => return,
    };
    let Some(state) = guard.as_ref() else {
        return;
    };
    let theme = state.theme;
    let chinese = state.chinese;
    let full_width = state.full_width;
    unsafe {
        let mut ps: PAINTSTRUCT = std::mem::zeroed();
        let hdc: HDC = BeginPaint(hwnd, &mut ps);
        let mut client: RECT = std::mem::zeroed();
        windows_sys::Win32::UI::WindowsAndMessaging::GetClientRect(hwnd, &mut client);

        let bg = CreateSolidBrush(rgb(theme.surface));
        FillRect(hdc, &client, bg);
        DeleteObject(bg as HGDIOBJ);
        let border = CreateSolidBrush(rgb(theme.border));
        let edges = [
            RECT { left: 0, top: 0, right: client.right, bottom: 1 },
            RECT { left: 0, top: client.bottom - 1, right: client.right, bottom: client.bottom },
            RECT { left: 0, top: 0, right: 1, bottom: client.bottom },
            RECT { left: client.right - 1, top: 0, right: client.right, bottom: client.bottom },
        ];
        for edge in &edges {
            FillRect(hdc, edge, border);
        }
        DeleteObject(border as HGDIOBJ);

        SetBkMode(hdc, TRANSPARENT as i32);

        // Drag grip (three dots).
        let grip = CreateSolidBrush(rgb(theme.muted));
        for offset in [0, 4, 8] {
            let dot = RECT {
                left: STATUS_GRIP_LEFT + 2,
                top: 13 + offset,
                right: STATUS_GRIP_LEFT + 5,
                bottom: 16 + offset,
            };
            FillRect(hdc, &dot, grip);
        }
        DeleteObject(grip as HGDIOBJ);

        let z_font = make_font_face("Microsoft YaHei UI", 16, FW_SEMIBOLD);
        let cjk_font = make_font_face("Microsoft YaHei UI", 13, FW_SEMIBOLD);
        let symbol_font =
            make_font_face_quality("Segoe UI Symbol", 16, FW_NORMAL, ANTIALIASED_QUALITY as u32);
        let icon_font =
            make_font_face_quality("Segoe MDL2 Assets", 16, FW_NORMAL, ANTIALIASED_QUALITY as u32);

        let hovered = state.hovered;
        for (bx, by, bw, bh, button) in toolbar_buttons() {
            let base = RECT { left: bx, top: by, right: bx + bw, bottom: by + bh };
            let is_menu = button == ToolbarButton::Menu;
            let is_active = (button == ToolbarButton::FullWidth && full_width)
                || (button == ToolbarButton::Language && chinese);
            let is_hovered = hovered == Some(button);
            // Raise the hovered button by 1px with a soft drop shadow.
            let rect = if is_hovered {
                RECT {
                    left: base.left,
                    top: base.top - 1,
                    right: base.right,
                    bottom: base.bottom - 1,
                }
            } else {
                base
            };
            if is_hovered {
                let shadow = if theme.is_dark {
                    0x08090A
                } else {
                    blend_hex(theme.border, theme.muted, 0.38)
                };
                fill_icon_round(
                    hdc,
                    base.left,
                    base.top + 2,
                    base.right,
                    base.bottom + 2,
                    12,
                    shadow,
                );
            }
            let bg_color = if is_menu {
                if is_hovered {
                    theme.accent_hover
                } else {
                    theme.accent
                }
            } else if is_active || is_hovered {
                theme.selection
            } else {
                theme.surface_alt
            };
            fill_icon_round(
                hdc,
                rect.left,
                rect.top,
                rect.right,
                rect.bottom,
                12,
                bg_color,
            );

            let color = if button == ToolbarButton::Menu {
                theme.accent_ink
            } else if is_active {
                theme.accent
            } else {
                theme.text
            };
            match button {
                ToolbarButton::Menu => draw_centered_text(hdc, rect, "Z", z_font, color),
                ToolbarButton::Language => {
                    draw_centered_text(hdc, rect, if chinese { "中" } else { "英" }, cjk_font, color)
                }
                ToolbarButton::FullWidth => {
                    // Full-width = full moon, half-width = half moon.
                    draw_centered_text(
                        hdc,
                        rect,
                        if full_width { "●" } else { "◐" },
                        symbol_font,
                        color,
                    )
                }
                ToolbarButton::Symbols => draw_icon_glyph(hdc, rect, 0xE8C1, icon_font, color),
                ToolbarButton::SoftKeyboard => draw_icon_glyph(hdc, rect, 0xE765, icon_font, color),
                ToolbarButton::Voice => draw_icon_glyph(hdc, rect, 0xE720, icon_font, color),
                ToolbarButton::Settings => draw_icon_glyph(hdc, rect, 0xE713, icon_font, color),
            }
        }

        DeleteObject(z_font as HGDIOBJ);
        DeleteObject(cjk_font as HGDIOBJ);
        DeleteObject(symbol_font as HGDIOBJ);
        DeleteObject(icon_font as HGDIOBJ);
        EndPaint(hwnd, &ps);
    }
}

unsafe fn fill_icon_round(
    hdc: HDC,
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
    radius: i32,
    color: u32,
) {
    if right <= left || bottom <= top {
        return;
    }
    let region = CreateRoundRectRgn(left, top, right, bottom, radius, radius);
    let brush = CreateSolidBrush(rgb(color));
    FillRgn(hdc, region, brush);
    DeleteObject(brush as HGDIOBJ);
    DeleteObject(region as HGDIOBJ);
}

unsafe fn draw_centered_text(hdc: HDC, rect: RECT, text: &str, font: HFONT, color: u32) {
    let old = SelectObject(hdc, font as HGDIOBJ);
    SetTextColor(hdc, rgb(color));
    let units: Vec<u16> = text.encode_utf16().collect();
    let mut text_rect = rect;
    DrawTextW(
        hdc,
        units.as_ptr(),
        units.len() as i32,
        &mut text_rect,
        DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
    );
    SelectObject(hdc, old);
}

unsafe fn draw_icon_glyph(hdc: HDC, rect: RECT, code: u32, font: HFONT, color: u32) {
    let Some(character) = char::from_u32(code) else {
        return;
    };
    let glyph = character.to_string();
    draw_centered_text(hdc, rect, &glyph, font, color);
}

// ---------------------------------------------------------------------------
// Symbol palette (clickable grid; inserts the chosen symbol via callback)
// ---------------------------------------------------------------------------

const PALETTE_CLASS: &str = "ZimSymbolPaletteWindow";
const PALETTE_WIDTH: i32 = 392;
const PALETTE_HEIGHT: i32 = 248;
const PALETTE_TAB_TOP: i32 = 5;
const PALETTE_TAB_HEIGHT: i32 = 24;
const PALETTE_GRID_TOP: i32 = 38;
const PALETTE_CELL_HEIGHT: i32 = 30;
const PALETTE_GAP: i32 = 5;
const PALETTE_MARGIN: i32 = 8;

#[derive(Clone)]
struct PaletteState {
    theme: Theme,
    category: usize,
}

static PALETTE: Lazy<Mutex<Option<PaletteState>>> = Lazy::new(|| Mutex::new(None));
static PALETTE_POSITIONED: AtomicBool = AtomicBool::new(false);

fn text_width_approx(text: &str, px: i32) -> i32 {
    text.chars()
        .map(|c| if c.is_ascii() { px * 8 / 16 } else { px })
        .sum()
}

fn palette_tabs() -> Vec<(i32, i32, &'static str)> {
    let mut out = Vec::new();
    let mut x = PALETTE_MARGIN;
    for category in CATEGORIES {
        let width = text_width_approx(category.name, 13) + 18;
        out.push((x, width, category.name));
        x += width + 4;
    }
    out
}

fn palette_cells(category: usize) -> Vec<(i32, i32, i32, i32, &'static str)> {
    let Some(cat) = CATEGORIES.get(category) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut x = PALETTE_MARGIN;
    let mut y = PALETTE_GRID_TOP;
    let max_x = PALETTE_WIDTH - PALETTE_MARGIN;
    for symbol in cat.symbols {
        let width = (text_width_approx(symbol, 14) + 16).max(34);
        if x + width > max_x && x > PALETTE_MARGIN {
            x = PALETTE_MARGIN;
            y += PALETTE_CELL_HEIGHT + PALETTE_GAP;
        }
        out.push((x, y, width, PALETTE_CELL_HEIGHT, *symbol));
        x += width + PALETTE_GAP;
    }
    out
}

fn palette_needed_height(category: usize) -> i32 {
    let bottom = palette_cells(category)
        .iter()
        .map(|(_, y, _, h, _)| y + h)
        .max()
        .unwrap_or(PALETTE_GRID_TOP - PALETTE_CELL_HEIGHT)
        + PALETTE_MARGIN;
    bottom.max(PALETTE_HEIGHT)
}

unsafe fn resize_palette_for_category(hwnd: HWND, category: usize) {
    let height = palette_needed_height(category);
    let mut rect: RECT = std::mem::zeroed();
    let _ = GetWindowRect(hwnd, &mut rect);
    let old_height = rect.bottom - rect.top;
    let y = if old_height > 0 {
        rect.top - (height - old_height)
    } else {
        rect.top
    };
    SetWindowPos(
        hwnd,
        windows_sys::Win32::UI::WindowsAndMessaging::HWND_TOPMOST,
        rect.left,
        y,
        PALETTE_WIDTH,
        height,
        SWP_NOACTIVATE,
    );
}

pub fn create_symbol_palette() -> Result<isize, String> {
    unsafe {
        let hinstance = GetModuleHandleW(std::ptr::null());
        let class = scoped_class(
            PALETTE_CLASS,
            create_symbol_palette as fn() -> Result<isize, String> as usize,
        );
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(palette_wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: std::ptr::null_mut(),
            hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: class.as_ptr(),
            hIconSm: std::ptr::null_mut(),
        };
        if RegisterClassExW(&wc) == 0 && GetLastError() != 1410 {
            return Err("RegisterClassExW failed".into());
        }
        let title = wide("Zim 符号表");
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            0,
            0,
            PALETTE_WIDTH,
            PALETTE_HEIGHT,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinstance,
            std::ptr::null_mut(),
        );
        if hwnd.is_null() {
            return Err("CreateWindowExW failed".into());
        }
        Ok(hwnd as isize)
    }
}

pub fn show_symbol_palette(handle: isize, theme: Theme) {
    if handle == 0 {
        return;
    }
    let category = {
        let mut guard = match PALETTE.lock() {
            Ok(g) => g,
            Err(_) => return,
        };
        if let Some(state) = guard.as_mut() {
            state.theme = theme;
        } else {
            *guard = Some(PaletteState { theme, category: 0 });
        }
        guard.as_ref().map(|state| state.category).unwrap_or(0)
    };
    let height = palette_needed_height(category);
    unsafe {
        let hwnd = handle as HWND;
        if !PALETTE_POSITIONED.load(Ordering::Relaxed) {
            let mut work: RECT = std::mem::zeroed();
            SystemParametersInfoW(
                SPI_GETWORKAREA,
                0,
                &mut work as *mut RECT as *mut c_void,
                0,
            );
            let (right, bottom) = if work.right > work.left && work.bottom > work.top {
                (work.right, work.bottom)
            } else {
                (1920, 1040)
            };
            let x = (right - PALETTE_WIDTH - 16).max(8);
            let y = (bottom - height - STATUS_HEIGHT - 32).max(8);
            SetWindowPos(
                hwnd,
                windows_sys::Win32::UI::WindowsAndMessaging::HWND_TOPMOST,
                x,
                y,
                PALETTE_WIDTH,
                height,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            PALETTE_POSITIONED.store(true, Ordering::Relaxed);
        } else {
            SetWindowPos(
                hwnd,
                windows_sys::Win32::UI::WindowsAndMessaging::HWND_TOPMOST,
                0,
                0,
                PALETTE_WIDTH,
                height,
                SWP_NOMOVE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
        InvalidateRect(hwnd, std::ptr::null(), 1);
        UpdateWindow(hwnd);
    }
}

pub fn hide_symbol_palette(handle: isize) {
    if handle != 0 {
        unsafe {
            ShowWindow(handle as HWND, SW_HIDE);
        }
    }
}

unsafe extern "system" fn palette_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        WM_WINDOWPOSCHANGING => {
            clamp_windowpos(lparam as *mut WINDOWPOS);
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            paint_symbol_palette(hwnd);
            0
        }
        WM_LBUTTONUP => {
            let x = (lparam & 0xFFFF) as i16 as i32;
            let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
            if x >= PALETTE_WIDTH - 30 && x <= PALETTE_WIDTH - 6 && y >= 4 && y <= 28 {
                ShowWindow(hwnd, SW_HIDE);
                return 0;
            }
            let state = match PALETTE.lock() {
                Ok(g) => g.clone(),
                Err(_) => None,
            };
            let Some(state) = state else {
                return 0;
            };
            for (tab_index, (tab_x, width, _)) in palette_tabs().into_iter().enumerate() {
                if x >= tab_x
                    && x <= tab_x + width
                    && y >= PALETTE_TAB_TOP
                    && y <= PALETTE_TAB_TOP + PALETTE_TAB_HEIGHT
                {
                    if let Ok(mut guard) = PALETTE.lock() {
                        if let Some(current) = guard.as_mut() {
                            current.category = tab_index;
                        }
                    }
                    resize_palette_for_category(hwnd, tab_index);
                    InvalidateRect(hwnd, std::ptr::null(), 1);
                    UpdateWindow(hwnd);
                    return 0;
                }
            }
            for (cx, cy, cw, ch, symbol) in palette_cells(state.category) {
                if x >= cx && x <= cx + cw && y >= cy && y <= cy + ch {
                    // Keep the palette open so several symbols can be
                    // inserted and tabs switched without reopening it.
                    SYMBOL_HANDLER.with(|slot| {
                        if let Some(handler) = slot.borrow().as_ref() {
                            handler(symbol);
                        }
                    });
                    return 0;
                }
            }
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn paint_symbol_palette(hwnd: HWND) {
    let guard = match PALETTE.lock() {
        Ok(g) => g,
        Err(_) => return,
    };
    let Some(state) = guard.as_ref() else {
        return;
    };
    let theme = state.theme;
    let category = state.category.min(CATEGORIES.len().saturating_sub(1));
    unsafe {
        let mut ps: PAINTSTRUCT = std::mem::zeroed();
        let hdc: HDC = BeginPaint(hwnd, &mut ps);
        let mut client: RECT = std::mem::zeroed();
        windows_sys::Win32::UI::WindowsAndMessaging::GetClientRect(hwnd, &mut client);

        let bg = CreateSolidBrush(rgb(theme.surface));
        FillRect(hdc, &client, bg);
        DeleteObject(bg as HGDIOBJ);
        let border = CreateSolidBrush(rgb(theme.border));
        let edges = [
            RECT { left: 0, top: 0, right: client.right, bottom: 1 },
            RECT { left: 0, top: client.bottom - 1, right: client.right, bottom: client.bottom },
            RECT { left: 0, top: 0, right: 1, bottom: client.bottom },
            RECT { left: client.right - 1, top: 0, right: client.right, bottom: client.bottom },
            RECT { left: 0, top: 33, right: client.right, bottom: 34 },
        ];
        for edge in &edges {
            FillRect(hdc, edge, border);
        }
        DeleteObject(border as HGDIOBJ);

        SetBkMode(hdc, TRANSPARENT as i32);
        let font = make_font(13, FW_NORMAL);
        let bold = make_font(13, FW_SEMIBOLD);

        for (index, (tab_x, width, name)) in palette_tabs().into_iter().enumerate() {
            let active = index == category;
            let rect = RECT {
                left: tab_x,
                top: PALETTE_TAB_TOP,
                right: tab_x + width,
                bottom: PALETTE_TAB_TOP + PALETTE_TAB_HEIGHT,
            };
            if active {
                let region = CreateRoundRectRgn(rect.left, rect.top, rect.right, rect.bottom, 10, 10);
                let accent = CreateSolidBrush(rgb(theme.accent));
                FillRgn(hdc, region, accent);
                DeleteObject(accent as HGDIOBJ);
                DeleteObject(region as HGDIOBJ);
            }
            let old = SelectObject(hdc, if active { bold } else { font } as HGDIOBJ);
            SetTextColor(hdc, rgb(if active { theme.accent_ink } else { theme.muted }));
            let wname = wide(name);
            let mut text_rect = rect;
            DrawTextW(
                hdc,
                wname.as_ptr(),
                name.encode_utf16().count() as i32,
                &mut text_rect,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            );
            SelectObject(hdc, old);
        }

        let old = SelectObject(hdc, bold as HGDIOBJ);
        SetTextColor(hdc, rgb(theme.muted));
        let mut close_rect = RECT {
            left: PALETTE_WIDTH - 30,
            top: 4,
            right: PALETTE_WIDTH - 6,
            bottom: 30,
        };
        let close = wide("×");
        DrawTextW(
            hdc,
            close.as_ptr(),
            1,
            &mut close_rect,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
        SelectObject(hdc, old);

        for (cx, cy, cw, ch, symbol) in palette_cells(category) {
            let rect = RECT { left: cx, top: cy, right: cx + cw, bottom: cy + ch };
            let region = CreateRoundRectRgn(rect.left, rect.top, rect.right, rect.bottom, 8, 8);
            let cell_bg = CreateSolidBrush(rgb(theme.surface_alt));
            FillRgn(hdc, region, cell_bg);
            DeleteObject(cell_bg as HGDIOBJ);
            DeleteObject(region as HGDIOBJ);
            let old = SelectObject(hdc, font as HGDIOBJ);
            SetTextColor(hdc, rgb(theme.text));
            let wsymbol = wide(symbol);
            let mut text_rect = rect;
            DrawTextW(
                hdc,
                wsymbol.as_ptr(),
                symbol.encode_utf16().count() as i32,
                &mut text_rect,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            );
            SelectObject(hdc, old);
        }

        DeleteObject(font as HGDIOBJ);
        DeleteObject(bold as HGDIOBJ);
        EndPaint(hwnd, &ps);
    }
}

// ---------------------------------------------------------------------------
// Built-in compact soft keyboard (Zim-owned window, no external osk.exe)
// ---------------------------------------------------------------------------

const SOFT_KB_CLASS: &str = "ZimSoftKeyboardWindow";
const SOFT_KB_WIDTH: i32 = 600;
const SOFT_KB_HEIGHT: i32 = 220;
const SOFT_KB_TOPBAR: i32 = 26;
const SOFT_KB_MARGIN: i32 = 8;
const SOFT_KB_GAP: i32 = 3;
const SOFT_KB_KEY_H: i32 = 34;
const SOFT_KB_COLS: i32 = 12;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SoftKey {
    Char(char),
    Backspace,
    Space,
    Enter,
    Escape,
    ToggleLanguage,
    Close,
}

#[derive(Clone)]
struct SoftKeyboardState {
    theme: Theme,
    chinese: bool,
    pressed: Option<usize>,
}

static SOFT_KEYBOARD_STATE: Lazy<Mutex<Option<SoftKeyboardState>>> =
    Lazy::new(|| Mutex::new(None));
static SOFT_KEYBOARD_POSITIONED_HANDLE: AtomicIsize = AtomicIsize::new(0);

thread_local! {
    static SOFT_KEY_HANDLER: RefCell<Option<Box<dyn Fn(SoftKey)>>> = const { RefCell::new(None) };
}

pub fn set_soft_key_handler(handler: impl Fn(SoftKey) + 'static) {
    SOFT_KEY_HANDLER.with(|slot| *slot.borrow_mut() = Some(Box::new(handler)));
}

pub fn clear_soft_key_handler() {
    SOFT_KEY_HANDLER.with(|slot| *slot.borrow_mut() = None);
}

fn soft_keyboard_layout() -> Vec<(RECT, &'static str, SoftKey)> {
    let rows: Vec<Vec<(&'static str, SoftKey, i32)>> = vec![
        vec![
            ("1", SoftKey::Char('1'), 1),
            ("2", SoftKey::Char('2'), 1),
            ("3", SoftKey::Char('3'), 1),
            ("4", SoftKey::Char('4'), 1),
            ("5", SoftKey::Char('5'), 1),
            ("6", SoftKey::Char('6'), 1),
            ("7", SoftKey::Char('7'), 1),
            ("8", SoftKey::Char('8'), 1),
            ("9", SoftKey::Char('9'), 1),
            ("0", SoftKey::Char('0'), 1),
            ("-", SoftKey::Char('-'), 1),
            ("⌫", SoftKey::Backspace, 1),
        ],
        vec![
            ("Q", SoftKey::Char('q'), 1),
            ("W", SoftKey::Char('w'), 1),
            ("E", SoftKey::Char('e'), 1),
            ("R", SoftKey::Char('r'), 1),
            ("T", SoftKey::Char('t'), 1),
            ("Y", SoftKey::Char('y'), 1),
            ("U", SoftKey::Char('u'), 1),
            ("I", SoftKey::Char('i'), 1),
            ("O", SoftKey::Char('o'), 1),
            ("P", SoftKey::Char('p'), 1),
            ("[", SoftKey::Char('['), 1),
            ("]", SoftKey::Char(']'), 1),
        ],
        vec![
            ("A", SoftKey::Char('a'), 1),
            ("S", SoftKey::Char('s'), 1),
            ("D", SoftKey::Char('d'), 1),
            ("F", SoftKey::Char('f'), 1),
            ("G", SoftKey::Char('g'), 1),
            ("H", SoftKey::Char('h'), 1),
            ("J", SoftKey::Char('j'), 1),
            ("K", SoftKey::Char('k'), 1),
            ("L", SoftKey::Char('l'), 1),
            (";", SoftKey::Char(';'), 1),
            ("'", SoftKey::Char('\''), 1),
            ("回车", SoftKey::Enter, 1),
        ],
        vec![
            ("Z", SoftKey::Char('z'), 1),
            ("X", SoftKey::Char('x'), 1),
            ("C", SoftKey::Char('c'), 1),
            ("V", SoftKey::Char('v'), 1),
            ("B", SoftKey::Char('b'), 1),
            ("N", SoftKey::Char('n'), 1),
            ("M", SoftKey::Char('m'), 1),
            (",", SoftKey::Char(','), 1),
            (".", SoftKey::Char('.'), 1),
            ("?", SoftKey::Char('?'), 1),
            ("!", SoftKey::Char('!'), 1),
            ("/", SoftKey::Char('/'), 1),
        ],
        vec![
            ("中/英", SoftKey::ToggleLanguage, 2),
            ("空格", SoftKey::Space, 8),
            ("隐藏", SoftKey::Close, 2),
        ],
    ];

    let usable = SOFT_KB_WIDTH - 2 * SOFT_KB_MARGIN - (SOFT_KB_COLS - 1) * SOFT_KB_GAP;
    let col_w = usable / SOFT_KB_COLS;
    let leftover = usable - col_w * SOFT_KB_COLS;
    let x0 = SOFT_KB_MARGIN + leftover / 2;
    let mut out = Vec::new();
    for (row_index, row) in rows.iter().enumerate() {
        let y = SOFT_KB_TOPBAR
            + 6
            + row_index as i32 * (SOFT_KB_KEY_H + SOFT_KB_GAP);
        let mut x = x0;
        for (label, key, span) in row {
            let width = span * col_w + (span - 1) * SOFT_KB_GAP;
            out.push((
                RECT {
                    left: x,
                    top: y,
                    right: x + width,
                    bottom: y + SOFT_KB_KEY_H,
                },
                *label,
                *key,
            ));
            x += width + SOFT_KB_GAP;
        }
    }
    out
}

fn soft_keyboard_hit(x: i32, y: i32) -> Option<usize> {
    soft_keyboard_layout().into_iter().position(|(rect, _, _)| {
        x >= rect.left && x <= rect.right && y >= rect.top && y <= rect.bottom
    })
}

pub fn create_soft_keyboard() -> Result<isize, String> {
    unsafe {
        let hinstance = GetModuleHandleW(std::ptr::null());
        let class = scoped_class(
            SOFT_KB_CLASS,
            create_soft_keyboard as fn() -> Result<isize, String> as usize,
        );
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(soft_keyboard_wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: std::ptr::null_mut(),
            hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: class.as_ptr(),
            hIconSm: std::ptr::null_mut(),
        };
        if RegisterClassExW(&wc) == 0 && GetLastError() != 1410 {
            return Err("RegisterClassExW failed".into());
        }
        let title = wide("Zim 软键盘");
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            0,
            0,
            SOFT_KB_WIDTH,
            SOFT_KB_HEIGHT,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinstance,
            std::ptr::null_mut(),
        );
        if hwnd.is_null() {
            return Err("CreateWindowExW failed".into());
        }
        Ok(hwnd as isize)
    }
}

pub fn show_soft_keyboard(handle: isize, theme: Theme, chinese: bool) {
    if handle == 0 {
        return;
    }
    if let Ok(mut guard) = SOFT_KEYBOARD_STATE.lock() {
        if let Some(state) = guard.as_mut() {
            state.theme = theme;
            state.chinese = chinese;
            state.pressed = None;
        } else {
            *guard = Some(SoftKeyboardState {
                theme,
                chinese,
                pressed: None,
            });
        }
    }
    unsafe {
        let hwnd = handle as HWND;
        if SOFT_KEYBOARD_POSITIONED_HANDLE.load(Ordering::Relaxed) != handle {
            let mut work: RECT = std::mem::zeroed();
            SystemParametersInfoW(
                SPI_GETWORKAREA,
                0,
                &mut work as *mut RECT as *mut c_void,
                0,
            );
            let (left, top, right, bottom) =
                if work.right > work.left && work.bottom > work.top {
                    (work.left, work.top, work.right, work.bottom)
                } else {
                    (0, 0, 1920, 1040)
                };
            let x = left + ((right - left - SOFT_KB_WIDTH) / 2).max(8);
            let y = (bottom - SOFT_KB_HEIGHT - 16).max(top + 8);
            SetWindowPos(
                hwnd,
                windows_sys::Win32::UI::WindowsAndMessaging::HWND_TOPMOST,
                x,
                y,
                SOFT_KB_WIDTH,
                SOFT_KB_HEIGHT,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            SOFT_KEYBOARD_POSITIONED_HANDLE.store(handle, Ordering::Relaxed);
        } else {
            SetWindowPos(
                hwnd,
                windows_sys::Win32::UI::WindowsAndMessaging::HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
        InvalidateRect(hwnd, std::ptr::null(), 1);
        UpdateWindow(hwnd);
    }
}

pub fn hide_soft_keyboard(handle: isize) {
    if handle != 0 {
        unsafe {
            ShowWindow(handle as HWND, SW_HIDE);
        }
    }
}

/// Keep an already-open soft keyboard in sync with the current theme and
/// Chinese/English mode (e.g. after Shift tap or clicking 中/英).
pub fn update_soft_keyboard(handle: isize, theme: Theme, chinese: bool) {
    if handle == 0 {
        return;
    }
    let mut changed = false;
    if let Ok(mut guard) = SOFT_KEYBOARD_STATE.lock() {
        if let Some(state) = guard.as_mut() {
            if state.theme != theme || state.chinese != chinese {
                state.theme = theme;
                state.chinese = chinese;
                changed = true;
            }
        }
    }
    if changed {
        unsafe {
            InvalidateRect(handle as HWND, std::ptr::null(), 1);
        }
    }
}

unsafe extern "system" fn soft_keyboard_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        WM_NCHITTEST => {
            let mut pt = POINT { x: 0, y: 0 };
            GetCursorPos(&mut pt);
            let mut rect: RECT = std::mem::zeroed();
            let _ = GetWindowRect(hwnd, &mut rect);
            let x = pt.x - rect.left;
            // The close button lives in the top strip but must receive client
            // clicks; the rest of the strip drags the keyboard.
            if pt.y - rect.top < SOFT_KB_TOPBAR && x < SOFT_KB_WIDTH - 32 {
                2 // HTCAPTION: drag by the top strip
            } else {
                1 // HTCLIENT
            }
        }
        WM_LBUTTONDOWN => {
            let x = (lparam & 0xFFFF) as i16 as i32;
            let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
            if y < SOFT_KB_TOPBAR && x >= SOFT_KB_WIDTH - 32 {
                ShowWindow(hwnd, SW_HIDE);
                return 0;
            }
            if let Some(index) = soft_keyboard_hit(x, y) {
                if let Ok(mut guard) = SOFT_KEYBOARD_STATE.lock() {
                    if let Some(state) = guard.as_mut() {
                        state.pressed = Some(index);
                    }
                }
                SetCapture(hwnd);
                InvalidateRect(hwnd, std::ptr::null(), 1);
            }
            0
        }
        WM_LBUTTONUP => {
            let x = (lparam & 0xFFFF) as i16 as i32;
            let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
            let hit = soft_keyboard_hit(x, y);
            // Take the pressed key BEFORE releasing capture: ReleaseCapture
            // synchronously sends WM_CAPTURECHANGED, which clears `pressed`.
            let pressed = SOFT_KEYBOARD_STATE
                .lock()
                .ok()
                .and_then(|mut guard| guard.as_mut().and_then(|state| state.pressed.take()));
            ReleaseCapture();
            if let (Some(pressed), Some(hit)) = (pressed, hit) {
                if pressed == hit {
                    let key = soft_keyboard_layout()
                        .get(hit)
                        .map(|(_, _, key)| *key);
                    if let Some(key) = key {
                        if key == SoftKey::Close {
                            ShowWindow(hwnd, SW_HIDE);
                        } else {
                            SOFT_KEY_HANDLER.with(|slot| {
                                if let Some(handler) = slot.borrow().as_ref() {
                                    handler(key);
                                }
                            });
                        }
                    }
                }
            }
            InvalidateRect(hwnd, std::ptr::null(), 1);
            0
        }
        WM_CAPTURECHANGED => {
            if let Ok(mut guard) = SOFT_KEYBOARD_STATE.lock() {
                if let Some(state) = guard.as_mut() {
                    state.pressed = None;
                }
            }
            InvalidateRect(hwnd, std::ptr::null(), 1);
            0
        }
        WM_WINDOWPOSCHANGING => {
            clamp_windowpos(lparam as *mut WINDOWPOS);
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            paint_soft_keyboard(hwnd);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn paint_soft_keyboard(hwnd: HWND) {
    let Some((theme, chinese, pressed)) = SOFT_KEYBOARD_STATE.lock().ok().and_then(|guard| {
        guard
            .as_ref()
            .map(|state| (state.theme, state.chinese, state.pressed))
    }) else {
        return;
    };
    unsafe {
        let mut ps: PAINTSTRUCT = std::mem::zeroed();
        let hdc: HDC = BeginPaint(hwnd, &mut ps);
        let mut client: RECT = std::mem::zeroed();
        windows_sys::Win32::UI::WindowsAndMessaging::GetClientRect(hwnd, &mut client);

        let bg = CreateSolidBrush(rgb(theme.surface));
        FillRect(hdc, &client, bg);
        DeleteObject(bg as HGDIOBJ);
        let border = CreateSolidBrush(rgb(theme.border));
        let edges = [
            RECT { left: 0, top: 0, right: client.right, bottom: 1 },
            RECT { left: 0, top: client.bottom - 1, right: client.right, bottom: client.bottom },
            RECT { left: 0, top: 0, right: 1, bottom: client.bottom },
            RECT { left: client.right - 1, top: 0, right: client.right, bottom: client.bottom },
            RECT { left: 0, top: SOFT_KB_TOPBAR - 1, right: client.right, bottom: SOFT_KB_TOPBAR },
        ];
        for edge in &edges {
            FillRect(hdc, edge, border);
        }
        DeleteObject(border as HGDIOBJ);
        SetBkMode(hdc, TRANSPARENT as i32);

        let title_font = make_font(11, FW_NORMAL);
        let key_font = make_font(13, FW_NORMAL);
        let close_font = make_font(14, FW_SEMIBOLD);
        let mut title_rect = RECT {
            left: 12,
            top: 0,
            right: SOFT_KB_WIDTH - 36,
            bottom: SOFT_KB_TOPBAR,
        };
        draw_centered_text_left(hdc, &mut title_rect, "软键盘", title_font, theme.muted);
        let close_rect = RECT {
            left: SOFT_KB_WIDTH - 30,
            top: 0,
            right: SOFT_KB_WIDTH - 6,
            bottom: SOFT_KB_TOPBAR,
        };
        draw_centered_text(hdc, close_rect, "×", close_font, theme.muted);

        for (index, (rect, label, key)) in soft_keyboard_layout().into_iter().enumerate() {
            let active = pressed == Some(index);
            let is_special = matches!(
                key,
                SoftKey::Backspace
                    | SoftKey::Space
                    | SoftKey::Enter
                    | SoftKey::ToggleLanguage
                    | SoftKey::Close
            );
            let key_bg = if key == SoftKey::ToggleLanguage {
                theme.selection
            } else if active {
                theme.accent
            } else if is_special {
                theme.selection
            } else {
                theme.surface_alt
            };
            let text_color = if active {
                theme.accent_ink
            } else if is_special && key == SoftKey::ToggleLanguage {
                theme.accent
            } else {
                theme.text
            };
            fill_icon_round(
                hdc,
                rect.left,
                rect.top,
                rect.right,
                rect.bottom,
                8,
                key_bg,
            );
            if key == SoftKey::ToggleLanguage {
                // Split the toggle key into 中 | 英 and cover the active side
                // with an accent block so the current mode is obvious.
                let mid = (rect.left + rect.right) / 2;
                let inner_top = rect.top + 2;
                let inner_bottom = rect.bottom - 2;
                let left_rect = RECT {
                    left: rect.left + 2,
                    top: inner_top,
                    right: mid - 1,
                    bottom: inner_bottom,
                };
                let right_rect = RECT {
                    left: mid + 1,
                    top: inner_top,
                    right: rect.right - 2,
                    bottom: inner_bottom,
                };
                let active_color = if active {
                    theme.accent_hover
                } else {
                    theme.accent
                };
                let active_rect = if chinese { left_rect } else { right_rect };
                fill_icon_round(
                    hdc,
                    active_rect.left,
                    active_rect.top,
                    active_rect.right,
                    active_rect.bottom,
                    6,
                    active_color,
                );
                draw_centered_text(hdc, left_rect, "中", key_font, if chinese {
                    theme.accent_ink
                } else {
                    theme.muted
                });
                draw_centered_text(hdc, right_rect, "英", key_font, if chinese {
                    theme.muted
                } else {
                    theme.accent_ink
                });
            } else {
                draw_centered_text(hdc, rect, label, key_font, text_color);
            }
        }

        DeleteObject(title_font as HGDIOBJ);
        DeleteObject(key_font as HGDIOBJ);
        DeleteObject(close_font as HGDIOBJ);
        EndPaint(hwnd, &ps);
    }
}

unsafe fn draw_centered_text_left(
    hdc: HDC,
    rect: &mut RECT,
    text: &str,
    font: HFONT,
    color: u32,
) {
    let old = SelectObject(hdc, font as HGDIOBJ);
    SetTextColor(hdc, rgb(color));
    let units: Vec<u16> = text.encode_utf16().collect();
    DrawTextW(
        hdc,
        units.as_ptr(),
        units.len() as i32,
        rect,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
    );
    SelectObject(hdc, old);
}

// ---------------------------------------------------------------------------
// Floating recording bar for quick voice input (no focus stealing)
// ---------------------------------------------------------------------------

const CARET_MARKER_CLASS: &str = "ZimCaretMarkerWindow";
const CARET_MARKER_WIDTH: i32 = 8;

pub fn create_caret_marker() -> Result<isize, String> {
    unsafe {
        let hinstance = GetModuleHandleW(std::ptr::null());
        let class = wide(CARET_MARKER_CLASS);
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(caret_marker_wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: std::ptr::null_mut(),
            hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: class.as_ptr(),
            hIconSm: std::ptr::null_mut(),
        };
        if RegisterClassExW(&wc) == 0 && GetLastError() != 1410 {
            return Err("RegisterClassExW failed".into());
        }
        let title = wide("Zim 输入光标");
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST
                | WS_EX_TOOLWINDOW
                | WS_EX_NOACTIVATE
                | WS_EX_LAYERED
                | windows_sys::Win32::UI::WindowsAndMessaging::WS_EX_TRANSPARENT,
            class.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            0,
            0,
            CARET_MARKER_WIDTH,
            24,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinstance,
            std::ptr::null_mut(),
        );
        if hwnd.is_null() {
            return Err("CreateWindowExW failed".into());
        }
        Ok(hwnd as isize)
    }
}

pub fn hide_caret_marker(handle: isize) {
    if handle != 0 {
        unsafe {
            ShowWindow(handle as HWND, SW_HIDE);
        }
    }
}

/// Draw a thin accent bar at (`x`, `y`) with the given text-line height.
pub fn show_caret_marker(handle: isize, x: i32, y: i32, height: i32, color: u32) {
    if handle == 0 {
        return;
    }
    let height = height.clamp(12, 64);
    unsafe {
        let _token = *GDIPLUS_TOKEN;
        let screen_dc = GetDC(std::ptr::null_mut());
        if screen_dc.is_null() {
            return;
        }
        let mem_dc = CreateCompatibleDC(screen_dc);
        if mem_dc.is_null() {
            ReleaseDC(std::ptr::null_mut(), screen_dc);
            return;
        }
        let mut bmi: BITMAPINFO = std::mem::zeroed();
        bmi.bmiHeader = BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: CARET_MARKER_WIDTH,
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            biSizeImage: 0,
            biXPelsPerMeter: 0,
            biYPelsPerMeter: 0,
            biClrUsed: 0,
            biClrImportant: 0,
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        let bitmap = CreateDIBSection(
            mem_dc,
            &bmi,
            DIB_RGB_COLORS,
            &mut bits,
            std::ptr::null_mut(),
            0,
        );
        if bitmap.is_null() {
            DeleteDC(mem_dc);
            ReleaseDC(std::ptr::null_mut(), screen_dc);
            return;
        }
        let old = SelectObject(mem_dc, bitmap as HGDIOBJ);
        if !bits.is_null() {
            std::ptr::write_bytes(
                bits as *mut u8,
                0,
                (CARET_MARKER_WIDTH * height * 4) as usize,
            );
        }
        let mut graphics: *mut GpGraphics = std::ptr::null_mut();
        if GdipCreateFromHDC(mem_dc, &mut graphics) == 0 {
            let _ = GdipSetSmoothingMode(graphics, SmoothingModeAntiAlias);
            let _ = GdipSetPixelOffsetMode(graphics, PixelOffsetModeHighQuality);
            let _ = GdipGraphicsClear(graphics, 0x00000000);
            let bar_w = 2.5f32;
            gdip_fill_round(
                graphics,
                (CARET_MARKER_WIDTH as f32 - bar_w) / 2.0,
                0.0,
                bar_w,
                height as f32,
                bar_w / 2.0,
                gdiplus_argb(color, 255),
            );
            GdipDeleteGraphics(graphics);
        }
        let pt_dst = POINT {
            x: x - CARET_MARKER_WIDTH / 2,
            y,
        };
        let size = SIZE {
            cx: CARET_MARKER_WIDTH,
            cy: height,
        };
        let pt_src = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        UpdateLayeredWindow(
            handle as HWND,
            screen_dc,
            &pt_dst,
            &size,
            mem_dc,
            &pt_src,
            0,
            &blend,
            ULW_ALPHA,
        );
        SelectObject(mem_dc, old);
        DeleteObject(bitmap as HGDIOBJ);
        DeleteDC(mem_dc);
        ReleaseDC(std::ptr::null_mut(), screen_dc);
    }
}

unsafe extern "system" fn caret_marker_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        WM_NCHITTEST => -1, // HTTRANSPARENT
        WM_ERASEBKGND => 1,
        WM_PAINT => 0,
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

const VOICE_BAR_CLASS: &str = "ZimVoiceBarWindow";
// Canvas is slightly larger than the 132x42 pill so the anti-aliased rounded
// corners and a subtle shadow have transparent breathing room.
const VOICE_BAR_WIDTH: i32 = 140;
const VOICE_BAR_HEIGHT: i32 = 48;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum VoiceBarState {
    Recording,
    Transcribing,
    Done,
    Error,
}

#[derive(Clone)]
struct VoiceBarUi {
    theme: Theme,
    state: VoiceBarState,
    elapsed: f32,
    level: f32,
    message: String,
}

static VOICE_BAR: Lazy<Mutex<Option<VoiceBarUi>>> = Lazy::new(|| Mutex::new(None));
static VOICE_BAR_POSITION: Lazy<Mutex<Option<(i32, i32)>>> = Lazy::new(|| Mutex::new(None));
static GDIPLUS_TOKEN: Lazy<usize> = Lazy::new(|| unsafe {
    let input = GdiplusStartupInput {
        GdiplusVersion: 1,
        DebugEventCallback: 0,
        SuppressBackgroundThread: 0,
        SuppressExternalCodecs: 0,
    };
    let mut token = 0usize;
    let _ = GdiplusStartup(&mut token, &input, std::ptr::null_mut());
    token
});

thread_local! {
    static VOICE_BAR_TICK: RefCell<Option<Box<dyn Fn()>>> = const { RefCell::new(None) };
}

pub fn set_voice_bar_tick_handler(tick: impl Fn() + 'static) {
    VOICE_BAR_TICK.with(|slot| *slot.borrow_mut() = Some(Box::new(tick)));
}

pub fn clear_voice_bar_tick_handler() {
    VOICE_BAR_TICK.with(|slot| *slot.borrow_mut() = None);
}

pub fn create_voice_bar() -> Result<isize, String> {
    unsafe {
        let hinstance = GetModuleHandleW(std::ptr::null());
        let class = scoped_class(
            VOICE_BAR_CLASS,
            create_voice_bar as fn() -> Result<isize, String> as usize,
        );
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(voice_bar_wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: std::ptr::null_mut(),
            hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: class.as_ptr(),
            hIconSm: std::ptr::null_mut(),
        };
        if RegisterClassExW(&wc) == 0 && GetLastError() != 1410 {
            return Err("RegisterClassExW failed".into());
        }
        let title = wide("Zim 语音输入");
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED,
            class.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            0,
            0,
            VOICE_BAR_WIDTH,
            VOICE_BAR_HEIGHT,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinstance,
            std::ptr::null_mut(),
        );
        if hwnd.is_null() {
            return Err("CreateWindowExW failed".into());
        }
        Ok(hwnd as isize)
    }
}

pub fn show_voice_bar(
    handle: isize,
    theme: Theme,
    state: VoiceBarState,
    elapsed: f32,
    level: f32,
    message: &str,
) {
    if handle == 0 {
        return;
    }
    if let Ok(mut guard) = VOICE_BAR.lock() {
        *guard = Some(VoiceBarUi {
            theme,
            state,
            elapsed,
            level,
            message: message.to_owned(),
        });
    }
    let position = {
        let mut guard = VOICE_BAR_POSITION
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if guard.is_none() {
            let mut work: RECT = unsafe { std::mem::zeroed() };
            unsafe {
                SystemParametersInfoW(
                    SPI_GETWORKAREA,
                    0,
                    &mut work as *mut RECT as *mut c_void,
                    0,
                );
            }
            let (left, top, right, bottom) = if work.right > work.left && work.bottom > work.top {
                (work.left, work.top, work.right, work.bottom)
            } else {
                (0, 0, 1920, 1040)
            };
            let x = left + ((right - left - VOICE_BAR_WIDTH) / 2).max(8);
            let y = (bottom - VOICE_BAR_HEIGHT - 68).max(top + 8);
            *guard = Some((x, y));
        }
        *guard
    };
    paint_voice_bar(handle as HWND, position);
}

pub fn hide_voice_bar(handle: isize) {
    if handle != 0 {
        unsafe {
            ShowWindow(handle as HWND, SW_HIDE);
        }
    }
}

unsafe extern "system" fn voice_bar_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        // The whole bar is a drag handle; there is no click-to-record or
        // click-to-stop button — recording ends when the hold key is released.
        WM_NCHITTEST => 2, // HTCAPTION
        WM_TIMER => {
            VOICE_BAR_TICK.with(|slot| {
                if let Some(handler) = slot.borrow().as_ref() {
                    handler();
                }
            });
            0
        }
        WM_WINDOWPOSCHANGING => {
            clamp_windowpos(lparam as *mut WINDOWPOS);
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_ERASEBKGND => 1,
        WM_PAINT => 0,
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn gdiplus_argb(hex: u32, alpha: u8) -> u32 {
    ((alpha as u32) << 24) | (hex & 0x00FF_FFFF)
}

unsafe fn gdip_round_path(x: f32, y: f32, w: f32, h: f32, r: f32) -> *mut GpPath {
    let r = r.min(w / 2.0).min(h / 2.0).max(0.0);
    let d = r * 2.0;
    let mut path: *mut GpPath = std::ptr::null_mut();
    if GdipCreatePath(FillModeWinding, &mut path) != 0 {
        return path;
    }
    GdipAddPathArc(path, x, y, d, d, 180.0, 90.0);
    GdipAddPathArc(path, x + w - d, y, d, d, 270.0, 90.0);
    GdipAddPathArc(path, x + w - d, y + h - d, d, d, 0.0, 90.0);
    GdipAddPathArc(path, x, y + h - d, d, d, 90.0, 90.0);
    GdipClosePathFigure(path);
    path
}

unsafe fn gdip_fill_round(
    graphics: *mut GpGraphics,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    color: u32,
) {
    let path = gdip_round_path(x, y, w, h, r);
    if path.is_null() {
        return;
    }
    let mut brush: *mut GpSolidFill = std::ptr::null_mut();
    if GdipCreateSolidFill(color, &mut brush) == 0 {
        GdipFillPath(graphics, brush as *mut GpBrush, path);
        GdipDeleteBrush(brush as *mut GpBrush);
    }
    GdipDeletePath(path);
}

unsafe fn gdip_stroke_round(
    graphics: *mut GpGraphics,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    pen_width: f32,
    color: u32,
) {
    let path = gdip_round_path(x, y, w, h, r);
    if path.is_null() {
        return;
    }
    let mut pen: *mut GpPen = std::ptr::null_mut();
    if GdipCreatePen1(color, pen_width, UnitPixel, &mut pen) == 0 {
        GdipDrawPath(graphics, pen, path);
        GdipDeletePen(pen);
    }
    GdipDeletePath(path);
}

unsafe fn gdip_text_center(
    graphics: *mut GpGraphics,
    text: &str,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    size: f32,
    color: u32,
) {
    let family_name: Vec<u16> = "Microsoft YaHei UI"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut family: *mut GpFontFamily = std::ptr::null_mut();
    if GdipCreateFontFamilyFromName(family_name.as_ptr(), std::ptr::null_mut(), &mut family) != 0 {
        return;
    }
    let mut font: *mut GpFont = std::ptr::null_mut();
    if GdipCreateFont(
        family,
        size,
        FontStyleRegular,
        UnitPixel,
        &mut font,
    ) != 0
    {
        GdipDeleteFontFamily(family);
        return;
    }
    let mut format: *mut GpStringFormat = std::ptr::null_mut();
    let _ = GdipCreateStringFormat(0, 0, &mut format);
    let _ = GdipSetStringFormatAlign(format, StringAlignmentCenter);
    let _ = GdipSetStringFormatLineAlign(format, StringAlignmentCenter);
    let mut brush: *mut GpSolidFill = std::ptr::null_mut();
    let _ = GdipCreateSolidFill(color, &mut brush);
    let units: Vec<u16> = text.encode_utf16().collect();
    let rect = RectF {
        X: x,
        Y: y,
        Width: w,
        Height: h,
    };
    let _ = GdipDrawString(
        graphics,
        units.as_ptr(),
        units.len() as i32,
        font,
        &rect,
        format,
        brush as *const GpBrush,
    );
    if !brush.is_null() {
        GdipDeleteBrush(brush as *mut GpBrush);
    }
    if !format.is_null() {
        GdipDeleteStringFormat(format);
    }
    GdipDeleteFont(font);
    GdipDeleteFontFamily(family);
}

fn paint_voice_bar(hwnd: HWND, position: Option<(i32, i32)>) {
    let (theme, state, elapsed, level, _message) = match VOICE_BAR.lock() {
        Ok(guard) => match guard.as_ref() {
            Some(ui) => (ui.theme, ui.state, ui.elapsed, ui.level, ui.message.clone()),
            None => return,
        },
        Err(_) => return,
    };
    unsafe {
        let _token = *GDIPLUS_TOKEN;
        let screen_dc = GetDC(std::ptr::null_mut());
        if screen_dc.is_null() {
            return;
        }
        let mem_dc = CreateCompatibleDC(screen_dc);
        if mem_dc.is_null() {
            ReleaseDC(std::ptr::null_mut(), screen_dc);
            return;
        }
        let mut bmi: BITMAPINFO = std::mem::zeroed();
        bmi.bmiHeader = BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: VOICE_BAR_WIDTH,
            biHeight: -VOICE_BAR_HEIGHT,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            biSizeImage: 0,
            biXPelsPerMeter: 0,
            biYPelsPerMeter: 0,
            biClrUsed: 0,
            biClrImportant: 0,
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        let bitmap = CreateDIBSection(
            mem_dc,
            &bmi,
            DIB_RGB_COLORS,
            &mut bits,
            std::ptr::null_mut(),
            0,
        );
        if bitmap.is_null() {
            DeleteDC(mem_dc);
            ReleaseDC(std::ptr::null_mut(), screen_dc);
            return;
        }
        let old = SelectObject(mem_dc, bitmap as HGDIOBJ);
        if !bits.is_null() {
            std::ptr::write_bytes(
                bits as *mut u8,
                0,
                (VOICE_BAR_WIDTH * VOICE_BAR_HEIGHT * 4) as usize,
            );
        }

        let mut graphics: *mut GpGraphics = std::ptr::null_mut();
        if GdipCreateFromHDC(mem_dc, &mut graphics) == 0 {
            let _ = GdipSetSmoothingMode(graphics, SmoothingModeAntiAlias);
            let _ = GdipSetPixelOffsetMode(graphics, PixelOffsetModeHighQuality);
            let _ = GdipSetCompositingQuality(graphics, CompositingQualityHighQuality);
            let _ = GdipSetTextRenderingHint(graphics, TextRenderingHintAntiAliasGridFit);
            let _ = GdipGraphicsClear(graphics, 0x00000000);

            let pill_x = 4.0f32;
            let pill_y = 3.0f32;
            let pill_w = 132.0f32;
            let pill_h = 42.0f32;
            let pill_r = 21.0f32;
            let cx = (VOICE_BAR_WIDTH / 2) as f32;
            let cy = (VOICE_BAR_HEIGHT / 2) as f32;

            // Soft drop shadow, anti-aliased stadium pill, hairline border.
            gdip_fill_round(
                graphics,
                pill_x,
                pill_y + 1.3,
                pill_w,
                pill_h,
                pill_r,
                gdiplus_argb(0x000000, 30),
            );
            gdip_fill_round(
                graphics,
                pill_x,
                pill_y,
                pill_w,
                pill_h,
                pill_r,
                gdiplus_argb(theme.surface, 255),
            );
            gdip_stroke_round(
                graphics,
                pill_x + 0.5,
                pill_y + 0.5,
                pill_w - 1.0,
                pill_h - 1.0,
                pill_r - 0.5,
                1.0,
                gdiplus_argb(theme.border, 255),
            );

            match state {
                VoiceBarState::Recording => {
                    // Vector microphone: capsule + U-shaped holder + stem/base.
                    gdip_fill_round(
                        graphics,
                        cx - 3.7,
                        cy - 12.2,
                        7.4,
                        14.2,
                        3.7,
                        gdiplus_argb(theme.accent, 255),
                    );
                    let mut pen: *mut GpPen = std::ptr::null_mut();
                    if GdipCreatePen1(
                        gdiplus_argb(theme.accent, 255),
                        1.7,
                        UnitPixel,
                        &mut pen,
                    ) == 0
                    {
                        let _ = GdipSetPenStartCap(pen, LineCapRound);
                        let _ = GdipSetPenEndCap(pen, LineCapRound);
                        let _ = GdipDrawArc(graphics, pen, cx - 7.3, cy - 6.0, 14.6, 15.0, 0.0, 180.0);
                        let _ = GdipDrawLine(graphics, pen, cx, cy + 9.0, cx, cy + 12.0);
                        let _ = GdipDrawLine(graphics, pen, cx - 4.5, cy + 12.0, cx + 4.5, cy + 12.0);
                        GdipDeletePen(pen);
                    }
                    let amp = level.clamp(0.0, 1.0).sqrt();
                    let active = level > 0.01;
                    let bar_color = if active { theme.accent } else { theme.muted };
                    for side in [-1.0f32, 1.0f32] {
                        for index in 0..4i32 {
                            let phase = elapsed * 9.0
                                + (index as f32) * 1.35
                                + if side > 0.0 { 1.7 } else { 0.0 };
                            let wave = 0.35 + 0.65 * phase.sin().abs();
                            let height = (4.0 + amp * 18.0 * wave).clamp(3.0, 20.0);
                            let bx = cx + side * (17.0 + index as f32 * 6.2);
                            gdip_fill_round(
                                graphics,
                                bx - 1.7,
                                cy - height / 2.0,
                                3.4,
                                height,
                                1.7,
                                gdiplus_argb(bar_color, 255),
                            );
                        }
                    }
                }
                VoiceBarState::Transcribing => gdip_text_center(
                    graphics,
                    "文字整理中…",
                    pill_x,
                    pill_y,
                    pill_w,
                    pill_h,
                    12.5,
                    gdiplus_argb(theme.muted, 255),
                ),
                VoiceBarState::Error => gdip_text_center(
                    graphics,
                    "识别失败",
                    pill_x,
                    pill_y,
                    pill_w,
                    pill_h,
                    12.5,
                    gdiplus_argb(theme.danger, 255),
                ),
                VoiceBarState::Done => {}
            }
            GdipDeleteGraphics(graphics);
        }

        let pt_dst = POINT {
            x: position.map(|p| p.0).unwrap_or(0),
            y: position.map(|p| p.1).unwrap_or(0),
        };
        let size = SIZE {
            cx: VOICE_BAR_WIDTH,
            cy: VOICE_BAR_HEIGHT,
        };
        let pt_src = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let dst_ptr = if position.is_some() {
            &pt_dst as *const POINT
        } else {
            std::ptr::null()
        };
        UpdateLayeredWindow(
            hwnd,
            screen_dc,
            dst_ptr,
            &size,
            mem_dc,
            &pt_src,
            0,
            &blend,
            ULW_ALPHA,
        );
        // UpdateLayeredWindow updates content/position but does not make a
        // hidden layered window visible. Show it without activating.
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);

        SelectObject(mem_dc, old);
        DeleteObject(bitmap as HGDIOBJ);
        DeleteDC(mem_dc);
        ReleaseDC(std::ptr::null_mut(), screen_dc);
    }
}
