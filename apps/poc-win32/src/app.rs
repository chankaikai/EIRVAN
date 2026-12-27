use std::cell::RefCell;

use eirvan_ui_adapter::{
    shell::Shell,
    theme::{Rgba, Theme},
};
use windows::core::{w, Result, BOOL, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::*;
use windows::Win32::UI::Controls::RichEdit::*;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_numerics::Vector2;

const CMD_NEW: u16 = 1;
const CMD_CLOSE: u16 = 2;
const CMD_LEFT: u16 = 3;
const CMD_RIGHT: u16 = 4;
const CMD_THEME: u16 = 5;
const CMD_EXIT: u16 = 6;
const CMD_TAB: u16 = 100;
const WM_TRAY: u32 = WM_APP + 1;

// 以下尺寸单位为 DIP
const ROW: f32 = 36.0;
const HEADER: f32 = ROW * 3.0;
const STATUS: f32 = 26.0;
const LEFT: f32 = 200.0;
const RIGHT: f32 = 220.0;

struct Button {
    rect: D2D_RECT_F,
    label: String,
    command: u16,
    on: bool,
}

struct State {
    shell: Shell,
    // 与标签一一对应，各自保留撤销记录和光标
    editors: Vec<HWND>,
    theme: Theme,
    dark: bool,
    d2d: ID2D1Factory,
    format: IDWriteTextFormat,
    target: Option<ID2D1HwndRenderTarget>,
    font: HFONT,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

/// 借不到状态时（系统在我们的调用里重入窗口过程）直接跳过，不 panic。
fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.with(|s| s.try_borrow_mut().ok()?.as_mut().map(f))
}

fn d2d_color(c: Rgba) -> D2D1_COLOR_F {
    let f = |v: u8| f32::from(v) / 255.0;
    D2D1_COLOR_F {
        r: f(c.r),
        g: f(c.g),
        b: f(c.b),
        a: f(c.a),
    }
}

fn colorref(c: Rgba) -> COLORREF {
    COLORREF(u32::from(c.r) | u32::from(c.g) << 8 | u32::from(c.b) << 16)
}

fn rect(left: f32, top: f32, right: f32, bottom: f32) -> D2D_RECT_F {
    D2D_RECT_F {
        left,
        top,
        right,
        bottom,
    }
}

fn scale(hwnd: HWND) -> f32 {
    unsafe { GetDpiForWindow(hwnd) as f32 / 96.0 }
}

fn client_dips(hwnd: HWND) -> (f32, f32) {
    let mut r = RECT::default();
    unsafe {
        let _ = GetClientRect(hwnd, &mut r);
    }
    let s = scale(hwnd);
    (r.right as f32 / s, r.bottom as f32 / s)
}

/// 绘制与点击判定共用同一份布局。
fn buttons(s: &State) -> Vec<Button> {
    let mut out = Vec::new();
    let mut add = |x: &mut f32, row: f32, label: String, command: u16, on: bool| {
        let width: f32 = label
            .chars()
            .map(|c| if c.is_ascii() { 7.5 } else { 14.0 })
            .sum::<f32>()
            + 20.0;
        out.push(Button {
            rect: rect(*x, row * ROW + 4.0, *x + width, row * ROW + ROW - 4.0),
            label,
            command,
            on,
        });
        *x += width + 6.0;
    };
    let mut x = 6.0;
    add(&mut x, 0.0, "左侧栏".into(), CMD_LEFT, s.shell.left_open);
    add(&mut x, 0.0, "右侧栏".into(), CMD_RIGHT, s.shell.right_open);
    add(&mut x, 0.0, "深色/亮色".into(), CMD_THEME, false);
    x = 6.0;
    add(&mut x, 1.0, "新建  Ctrl+N".into(), CMD_NEW, false);
    add(&mut x, 1.0, "关闭  Ctrl+W".into(), CMD_CLOSE, false);
    x = 6.0;
    for (i, tab) in s.shell.tabs().iter().enumerate() {
        let mark = if tab.dirty { "  ●" } else { "" };
        add(
            &mut x,
            2.0,
            format!("{}{mark}", tab.title),
            CMD_TAB + i as u16,
            i == s.shell.active(),
        );
    }
    out
}

unsafe fn draw_text(
    target: &ID2D1HwndRenderTarget,
    format: &IDWriteTextFormat,
    text: &str,
    r: D2D_RECT_F,
    brush: &ID2D1SolidColorBrush,
) {
    let wide: Vec<u16> = text.encode_utf16().collect();
    target.DrawText(
        &wide,
        format,
        &r,
        brush,
        D2D1_DRAW_TEXT_OPTIONS_CLIP,
        DWRITE_MEASURING_MODE_NATURAL,
    );
}

unsafe fn paint(hwnd: HWND, s: &mut State) -> Result<()> {
    let mut px = RECT::default();
    GetClientRect(hwnd, &mut px)?;
    let size = D2D_SIZE_U {
        width: px.right as u32,
        height: px.bottom as u32,
    };
    if s.target.is_none() {
        let dpi = GetDpiForWindow(hwnd) as f32;
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            dpiX: dpi,
            dpiY: dpi,
            ..Default::default()
        };
        let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
            hwnd,
            pixelSize: size,
            ..Default::default()
        };
        s.target = Some(s.d2d.CreateHwndRenderTarget(&props, &hwnd_props)?);
    }
    let Some(target) = s.target.clone() else {
        return Ok(());
    };
    target.Resize(&size)?;

    let c = &s.theme.color;
    let (width, height) = client_dips(hwnd);
    target.BeginDraw();
    target.Clear(Some(&d2d_color(c.surface.primary)));
    let fill = target.CreateSolidColorBrush(&d2d_color(c.surface.elevated), None)?;
    let ink = target.CreateSolidColorBrush(&d2d_color(c.text.primary), None)?;
    let dim = target.CreateSolidColorBrush(&d2d_color(c.text.secondary), None)?;

    for b in buttons(s) {
        if b.on {
            let radius = s.theme.radius.control;
            target.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: b.rect,
                    radiusX: radius,
                    radiusY: radius,
                },
                &fill,
            );
        }
        let r = rect(
            b.rect.left + 10.0,
            b.rect.top + 4.0,
            b.rect.right,
            b.rect.bottom,
        );
        draw_text(&target, &s.format, &b.label, r, &ink);
    }
    if s.shell.left_open {
        let r = rect(8.0, HEADER + 8.0, LEFT, HEADER + 32.0);
        draw_text(&target, &s.format, "文件（占位）", r, &dim);
    }
    if s.shell.right_open {
        let r = rect(width - RIGHT + 8.0, HEADER + 8.0, width, HEADER + 32.0);
        draw_text(&target, &s.format, "大纲（占位）", r, &dim);
    }
    let state = if s.shell.current().dirty {
        "未保存"
    } else {
        "无改动"
    };
    let status = format!("{state}    {} 字", s.shell.char_count());
    let r = rect(8.0, height - STATUS + 3.0, width, height);
    draw_text(&target, &s.format, &status, r, &dim);
    target.DrawLine(
        Vector2 { X: 0.0, Y: HEADER },
        Vector2 {
            X: width,
            Y: HEADER,
        },
        &fill,
        1.0,
        None,
    );

    if target.EndDraw(None, None).is_err() {
        // 设备丢失：下次绘制重建
        s.target = None;
    }
    Ok(())
}

unsafe fn style_editor(editor: HWND, theme: &Theme) {
    SendMessageW(
        editor,
        EM_SETBKGNDCOLOR,
        Some(WPARAM(0)),
        Some(LPARAM(colorref(theme.color.surface.base).0 as isize)),
    );
    let format = CHARFORMATW {
        cbSize: size_of::<CHARFORMATW>() as u32,
        dwMask: CFM_COLOR,
        crTextColor: colorref(theme.color.text.primary),
        ..Default::default()
    };
    for scope in [SCF_ALL, SCF_DEFAULT] {
        SendMessageW(
            editor,
            EM_SETCHARFORMAT,
            Some(WPARAM(scope as usize)),
            Some(LPARAM(&format as *const _ as isize)),
        );
    }
}

unsafe fn create_editor(parent: HWND) -> Result<HWND> {
    let style = WS_CHILD
        | WS_VSCROLL
        | WINDOW_STYLE((ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN) as u32);
    let editor = CreateWindowExW(
        WINDOW_EX_STYLE(0),
        w!("RICHEDIT50W"),
        PCWSTR::null(),
        style,
        0,
        0,
        0,
        0,
        Some(parent),
        None,
        None,
        None,
    )?;
    SendMessageW(
        editor,
        EM_SETTEXTMODE,
        Some(WPARAM(TM_PLAINTEXT.0 as usize)),
        None,
    );
    SendMessageW(editor, EM_EXLIMITTEXT, None, Some(LPARAM(0x7FFF_FFFE)));
    SendMessageW(
        editor,
        EM_SETEVENTMASK,
        None,
        Some(LPARAM(ENM_CHANGE as isize)),
    );
    Ok(editor)
}

/// 按当前状态摆放控件并重绘。窗口调用放在状态借用之外，避免重入。
unsafe fn sync(hwnd: HWND) {
    let Some((editors, active, left, right, font, theme)) = with_state(|s| {
        (
            s.editors.clone(),
            s.shell.active(),
            s.shell.left_open,
            s.shell.right_open,
            s.font,
            s.theme.clone(),
        )
    }) else {
        return;
    };
    let (width, height) = client_dips(hwnd);
    let k = scale(hwnd);
    let x = if left { LEFT } else { 0.0 };
    let w = width - x - if right { RIGHT } else { 0.0 };
    for (i, editor) in editors.into_iter().enumerate() {
        if i != active {
            let _ = ShowWindow(editor, SW_HIDE);
            continue;
        }
        SendMessageW(
            editor,
            WM_SETFONT,
            Some(WPARAM(font.0 as usize)),
            Some(LPARAM(1)),
        );
        style_editor(editor, &theme);
        let _ = MoveWindow(
            editor,
            (x * k) as i32,
            ((HEADER + 1.0) * k) as i32,
            (w.max(0.0) * k) as i32,
            ((height - HEADER - STATUS - 1.0).max(0.0) * k) as i32,
            true,
        );
        let _ = ShowWindow(editor, SW_SHOW);
        let _ = SetFocus(Some(editor));
    }
    let _ = InvalidateRect(Some(hwnd), None, false);
}

unsafe fn make_font(dpi: u32) -> HFONT {
    CreateFontW(
        -(15 * dpi as i32 / 96),
        0,
        0,
        0,
        400,
        0,
        0,
        0,
        DEFAULT_CHARSET,
        OUT_DEFAULT_PRECIS,
        CLIP_DEFAULT_PRECIS,
        CLEARTYPE_QUALITY,
        0,
        w!("Microsoft YaHei UI"),
    )
}

unsafe fn set_dark_title(hwnd: HWND, dark: bool) {
    let value = BOOL::from(dark);
    let _ = DwmSetWindowAttribute(
        hwnd,
        DWMWA_USE_IMMERSIVE_DARK_MODE,
        &value as *const _ as *const _,
        size_of::<BOOL>() as u32,
    );
}

unsafe fn close_active(hwnd: HWND) {
    let Some(closed) = with_state(|s| {
        let i = s.shell.active();
        s.shell.close(i).then(|| (i, s.editors.remove(i)))
    }) else {
        return;
    };
    let (_, editor) = match closed {
        Some(v) => v,
        None => {
            let answer = MessageBoxW(
                Some(hwnd),
                w!("此标签有未保存内容。放弃并关闭吗？"),
                w!("EIRVAN"),
                MB_OKCANCEL | MB_ICONWARNING | MB_DEFBUTTON2,
            );
            if answer != IDOK {
                return;
            }
            let Some(v) = with_state(|s| {
                let i = s.shell.active();
                s.shell.discard(i);
                (i, s.editors.remove(i))
            }) else {
                return;
            };
            v
        }
    };
    let _ = DestroyWindow(editor);
    // 关掉最后一个标签时 Shell 会新建一个，这里补上编辑器
    if with_state(|s| s.editors.len() < s.shell.tabs().len()) == Some(true) {
        if let Ok(e) = create_editor(hwnd) {
            with_state(|s| s.editors.push(e));
        }
    }
}

unsafe fn command(hwnd: HWND, id: u16) {
    match id {
        CMD_NEW => {
            if let Ok(e) = create_editor(hwnd) {
                with_state(|s| {
                    s.shell.new_tab();
                    s.editors.push(e);
                });
            }
        }
        CMD_CLOSE => close_active(hwnd),
        CMD_LEFT => {
            with_state(|s| s.shell.left_open = !s.shell.left_open);
        }
        CMD_RIGHT => {
            with_state(|s| s.shell.right_open = !s.shell.right_open);
        }
        CMD_THEME => {
            if let Some(dark) = with_state(|s| {
                s.dark = !s.dark;
                s.theme = if s.dark {
                    Theme::dark()
                } else {
                    Theme::light()
                };
                s.dark
            }) {
                set_dark_title(hwnd, dark);
            }
        }
        CMD_EXIT => {
            let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
        i if i >= CMD_TAB => {
            with_state(|s| s.shell.select(usize::from(i - CMD_TAB)));
        }
        _ => return,
    }
    sync(hwnd);
}

unsafe fn build_menu() -> Result<HMENU> {
    let bar = CreateMenu()?;
    let file = CreatePopupMenu()?;
    AppendMenuW(file, MF_STRING, CMD_NEW.into(), w!("新建(&N)\tCtrl+N"))?;
    AppendMenuW(
        file,
        MF_STRING,
        CMD_CLOSE.into(),
        w!("关闭标签(&C)\tCtrl+W"),
    )?;
    AppendMenuW(file, MF_STRING, CMD_EXIT.into(), w!("退出(&X)"))?;
    let view = CreatePopupMenu()?;
    AppendMenuW(view, MF_STRING, CMD_LEFT.into(), w!("左侧栏(&L)"))?;
    AppendMenuW(view, MF_STRING, CMD_RIGHT.into(), w!("右侧栏(&R)"))?;
    AppendMenuW(view, MF_STRING, CMD_THEME.into(), w!("深色/亮色(&T)"))?;
    AppendMenuW(bar, MF_POPUP, file.0 as usize, w!("文件(&F)"))?;
    AppendMenuW(bar, MF_POPUP, view.0 as usize, w!("视图(&V)"))?;
    Ok(bar)
}

unsafe fn tray(hwnd: HWND, action: NOTIFY_ICON_MESSAGE) {
    let mut data = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
        uCallbackMessage: WM_TRAY,
        hIcon: LoadIconW(None, IDI_APPLICATION).unwrap_or_default(),
        ..Default::default()
    };
    for (d, s) in data.szTip.iter_mut().zip("EIRVAN".encode_utf16()) {
        *d = s;
    }
    let _ = Shell_NotifyIconW(action, &data);
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                BeginPaint(hwnd, &mut ps);
                with_state(|s| {
                    let _ = paint(hwnd, s);
                });
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_SIZE => {
                sync(hwnd);
                LRESULT(0)
            }
            WM_DPICHANGED => {
                let dpi = (wp.0 & 0xFFFF) as u32;
                with_state(|s| {
                    s.target = None;
                    let _ = DeleteObject(s.font.into());
                    s.font = make_font(dpi);
                });
                let r = &*(lp.0 as *const RECT);
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
                sync(hwnd);
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                let k = scale(hwnd);
                let x = f32::from((lp.0 & 0xFFFF) as u16 as i16) / k;
                let y = f32::from((lp.0 >> 16 & 0xFFFF) as u16 as i16) / k;
                let hit = with_state(|s| {
                    buttons(s).into_iter().find(|b| {
                        x >= b.rect.left && x < b.rect.right && y >= b.rect.top && y < b.rect.bottom
                    })
                });
                if let Some(Some(b)) = hit {
                    command(hwnd, b.command);
                }
                LRESULT(0)
            }
            WM_COMMAND => {
                let code = (wp.0 >> 16 & 0xFFFF) as u32;
                if lp.0 != 0 && code == EN_CHANGE {
                    let source = HWND(lp.0 as *mut _);
                    let mut buf = vec![0u16; GetWindowTextLengthW(source) as usize + 1];
                    let n = GetWindowTextW(source, &mut buf) as usize;
                    let text = String::from_utf16_lossy(&buf[..n]);
                    with_state(|s| {
                        if s.editors.get(s.shell.active()) == Some(&source) {
                            s.shell.edit(&text);
                        }
                    });
                    let _ = InvalidateRect(Some(hwnd), None, false);
                } else if lp.0 == 0 {
                    command(hwnd, (wp.0 & 0xFFFF) as u16);
                }
                LRESULT(0)
            }
            WM_TRAY => {
                if lp.0 as u32 == WM_LBUTTONUP {
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                    let _ = SetForegroundWindow(hwnd);
                }
                LRESULT(0)
            }
            WM_CLOSE => {
                let dirty = with_state(|s| s.shell.tabs().iter().any(|t| t.dirty));
                if dirty != Some(true)
                    || MessageBoxW(
                        Some(hwnd),
                        w!("有未保存内容。此原型不能保存，确定退出吗？"),
                        w!("EIRVAN"),
                        MB_OKCANCEL | MB_ICONWARNING | MB_DEFBUTTON2,
                    ) == IDOK
                {
                    let _ = DestroyWindow(hwnd);
                }
                LRESULT(0)
            }
            WM_DESTROY => {
                tray(hwnd, NIM_DELETE);
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

pub fn run() -> Result<()> {
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)?;
        LoadLibraryW(w!("Msftedit.dll"))?;
        let instance = GetModuleHandleW(None)?;
        let class = w!("EirvanPocWin32");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            lpszClassName: class,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            ..Default::default()
        };
        if RegisterClassW(&wc) == 0 {
            return Err(windows::core::Error::from_thread());
        }

        let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
        let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
        let format = dwrite.CreateTextFormat(
            w!("Microsoft YaHei UI"),
            None,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            14.0,
            w!("zh-CN"),
        )?;

        let menu = build_menu()?;
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            w!("EIRVAN POC (Win32)"),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            None,
            Some(menu),
            Some(instance.into()),
            None,
        )?;
        let editor = create_editor(hwnd)?;
        STATE.with(|s| {
            *s.borrow_mut() = Some(State {
                shell: Shell::default(),
                editors: vec![editor],
                theme: Theme::dark(),
                dark: true,
                d2d,
                format,
                target: None,
                font: make_font(GetDpiForWindow(hwnd)),
            });
        });
        set_dark_title(hwnd, true);
        tray(hwnd, NIM_ADD);
        let k = scale(hwnd);
        SetWindowPos(
            hwnd,
            None,
            0,
            0,
            (1100.0 * k) as i32,
            (720.0 * k) as i32,
            SWP_NOMOVE | SWP_NOZORDER,
        )?;
        let _ = ShowWindow(hwnd, SW_SHOW);
        sync(hwnd);

        let accels = [
            ACCEL {
                fVirt: FCONTROL | FVIRTKEY,
                key: u16::from(b'N'),
                cmd: CMD_NEW,
            },
            ACCEL {
                fVirt: FCONTROL | FVIRTKEY,
                key: u16::from(b'W'),
                cmd: CMD_CLOSE,
            },
        ];
        let table = CreateAcceleratorTableW(&accels)?;
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            if TranslateAcceleratorW(hwnd, table, &msg) == 0 {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        Ok(())
    }
}
