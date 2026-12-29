use std::{
    cell::Cell,
    io,
    mem::size_of,
    ptr::{null, null_mut},
    time::Instant,
};

use windows_sys::Win32::{
    Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM},
    System::{Console::GetConsoleProcessList, LibraryLoader::GetModuleHandleW},
    UI::{
        Input::KeyboardAndMouse::GetDoubleClickTime,
        Shell::{
            NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
            Shell_NotifyIconW,
        },
        WindowsAndMessaging::*,
    },
};

use super::Control;

/// 非表示ウィンドウのクラス名。2 つ目の起動が既存の常駐を探すのにも使う。
const CLASS_NAME: &str = "ScripturaTrayWindow";
/// 通知アイコンからのマウス操作。
const ICON_MESSAGE: u32 = WM_APP + 1;
/// 2 つ目の起動からの「管理画面を開く」。
const OPEN_MESSAGE: u32 = WM_APP + 2;
const STOP_TIMER: usize = 1;
const MENU_OPEN: usize = 1;
const MENU_CHECK_UPDATES: usize = 2;
const MENU_QUIT: usize = 3;

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(Some(0)).collect()
}

fn last_error() -> String {
    io::Error::last_os_error().to_string()
}

/// このプロセスだけがコンソールを持っているか（Explorer・スタートメニュー・更新器から起動され、専用の
/// コンソール窓が開いた状態）。端末から起動されたときは、シェルも同じコンソールにいるので false。
pub fn owns_console_alone() -> bool {
    let mut pids = [0u32; 2];
    unsafe { GetConsoleProcessList(pids.as_mut_ptr(), pids.len() as u32) == 1 }
}

/// 既に常駐している Scriptura があれば true。`open` なら、その常駐に管理画面を開くよう頼む。
pub fn notify_existing(open: bool) -> bool {
    let class = wide(CLASS_NAME);
    let window = unsafe { FindWindowW(class.as_ptr(), null()) };
    if window.is_null() {
        return false;
    }
    if open {
        unsafe { PostMessageW(window, OPEN_MESSAGE, 0, 0) };
    }
    true
}

/// 同梱のアイコン（16・20・24・32・48・64・128・256px の 32bpp BMP 形式）。実行ファイルに埋め込むので、
/// 起動時に画像ファイルの配置は要らない。
const ICON: &[u8] = include_bytes!("../../../assets/icons/scriptura.ico");

/// ICO から、`target` ピクセルに最も近い（同じ距離なら大きい方の）画像のバイト列を返す。
fn pick_frame(ico: &[u8], target: i32) -> Result<&[u8], String> {
    let count = match ico {
        [0, 0, 1, 0, lo, hi, ..] => u16::from_le_bytes([*lo, *hi]) as usize,
        _ => return Err("the bundled icon is not an ICO file".to_string()),
    };
    let entries = ico
        .get(6..6 + 16 * count)
        .ok_or("the bundled icon has a truncated directory")?;
    let entry = entries
        .as_chunks::<16>()
        .0
        .iter()
        .min_by_key(|entry| {
            let size = if entry[0] == 0 {
                256
            } else {
                i32::from(entry[0])
            };
            ((size - target).abs(), -size)
        })
        .ok_or("the bundled icon has no image")?;
    let length = u32::from_le_bytes([entry[8], entry[9], entry[10], entry[11]]) as usize;
    let offset = u32::from_le_bytes([entry[12], entry[13], entry[14], entry[15]]) as usize;
    ico.get(
        offset
            ..offset
                .checked_add(length)
                .ok_or("the bundled icon has an invalid size")?,
    )
    .ok_or_else(|| "the bundled icon has an image outside the file".to_string())
}

struct Icon(HICON);

impl Drop for Icon {
    fn drop(&mut self) {
        unsafe { DestroyIcon(self.0) };
    }
}

/// 同梱の ICO から、`size` ピクセル四方のアイコンを作る。
fn icon_of_size(size: i32) -> Result<Icon, String> {
    let image = pick_frame(ICON, size)?;
    let icon = unsafe {
        CreateIconFromResourceEx(
            image.as_ptr(),
            image.len() as u32,
            1,
            0x0003_0000,
            size,
            size,
            0,
        )
    };
    if icon.is_null() {
        return Err(last_error());
    }
    Ok(Icon(icon))
}

fn load_icon() -> Result<Icon, String> {
    let size = unsafe { GetSystemMetrics(SM_CXSMICON) }.clamp(16, 256);
    icon_of_size(size)
}

struct WindowClass {
    name: Vec<u16>,
    instance: HINSTANCE,
}

impl Drop for WindowClass {
    fn drop(&mut self) {
        unsafe { UnregisterClassW(self.name.as_ptr(), self.instance) };
    }
}

struct Menu(HMENU);

impl Drop for Menu {
    fn drop(&mut self) {
        unsafe { DestroyMenu(self.0) };
    }
}

struct TrayState<'a> {
    icon: Icon,
    control: &'a Control,
    taskbar_created: u32,
    last_click: Cell<Option<Instant>>,
    /// アイコンを登録できたか。登録できないあいだは、停止の確認と同じタイマーで再試行する。
    added: Cell<bool>,
}

impl TrayState<'_> {
    fn notification(&self, window: HWND) -> NOTIFYICONDATAW {
        let mut data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: window,
            uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: ICON_MESSAGE,
            hIcon: self.icon.0,
            ..Default::default()
        };
        for (target, value) in data
            .szTip
            .iter_mut()
            .take(127)
            .zip(crate::t!("ui.tray.tooltip").encode_utf16())
        {
            *target = value;
        }
        data
    }

    /// アイコンを登録する。ログオン直後はタスクバーの準備前で失敗することがあるため、失敗しても常駐は
    /// 続け、タイマー（200ms ごと）と `TaskbarCreated` で登録し直す。
    fn add_icon(&self, window: HWND) {
        let data = self.notification(window);
        let mut added = unsafe { Shell_NotifyIconW(NIM_ADD, &data) } != 0;
        if !added {
            added = unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) } != 0;
        }
        self.added.set(added);
    }

    fn show_menu(&self, window: HWND) {
        let handle = unsafe { CreatePopupMenu() };
        if handle.is_null() {
            return;
        }
        let menu = Menu(handle);
        let mut items = vec![(MENU_OPEN, crate::t!("ui.tray.open"), MF_STRING)];
        if self.control.can_check_updates() {
            items.push((
                MENU_CHECK_UPDATES,
                crate::t!("ui.tray.check_updates"),
                MF_STRING,
            ));
        }
        items.push((0, "", MF_SEPARATOR));
        items.push((MENU_QUIT, crate::t!("ui.tray.quit"), MF_STRING));
        for (id, label, flags) in items {
            if unsafe { AppendMenuW(menu.0, flags, id, wide(label).as_ptr()) } == 0 {
                return;
            }
        }
        let mut position = POINT::default();
        if unsafe { GetCursorPos(&mut position) } == 0 {
            return;
        }
        let selected = unsafe {
            SetForegroundWindow(window);
            let selected = TrackPopupMenu(
                menu.0,
                TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
                position.x,
                position.y,
                0,
                window,
                null(),
            );
            PostMessageW(window, WM_NULL, 0, 0);
            selected as usize
        };
        match selected {
            MENU_OPEN => self.control.open(),
            MENU_CHECK_UPDATES => self.control.check_updates(),
            MENU_QUIT => self.control.quit(),
            _ => {}
        }
    }
}

struct TrayWindow<'a> {
    handle: HWND,
    state: &'a TrayState<'a>,
}

impl Drop for TrayWindow<'_> {
    fn drop(&mut self) {
        unsafe {
            Shell_NotifyIconW(NIM_DELETE, &self.state.notification(self.handle));
            KillTimer(self.handle, STOP_TIMER);
            DestroyWindow(self.handle);
        }
    }
}

/// トレイのアイコンを出し、サーバーが止まるまでメッセージを処理する。呼び出したスレッドを占有する。
/// 失敗は OS のエラーの文で返す。
pub fn run(control: &Control) -> Result<(), String> {
    if control.is_stopped() {
        return Ok(());
    }
    let instance = unsafe { GetModuleHandleW(null()) };
    if instance.is_null() {
        return Err(last_error());
    }
    let name = wide(CLASS_NAME);
    let definition = WNDCLASSW {
        lpfnWndProc: Some(window_proc),
        hInstance: instance,
        lpszClassName: name.as_ptr(),
        ..Default::default()
    };
    if unsafe { RegisterClassW(&definition) } == 0 {
        return Err(last_error());
    }
    let class = WindowClass { name, instance };
    let taskbar_message = wide("TaskbarCreated");
    let taskbar_created = unsafe { RegisterWindowMessageW(taskbar_message.as_ptr()) };
    if taskbar_created == 0 {
        return Err(last_error());
    }
    let state = TrayState {
        icon: load_icon()?,
        control,
        taskbar_created,
        last_click: Cell::new(None),
        added: Cell::new(false),
    };
    let handle = unsafe {
        CreateWindowExW(
            0,
            class.name.as_ptr(),
            class.name.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            instance,
            (&state as *const TrayState).cast(),
        )
    };
    if handle.is_null() {
        return Err(last_error());
    }
    let window = TrayWindow {
        handle,
        state: &state,
    };
    state.add_icon(window.handle);
    if unsafe { SetTimer(window.handle, STOP_TIMER, 200, None) } == 0 {
        return Err(last_error());
    }
    let mut message = MSG::default();
    loop {
        let result = unsafe { GetMessageW(&mut message, null_mut(), 0, 0) };
        if result == -1 {
            return Err(last_error());
        }
        if result == 0 {
            return Ok(());
        }
        unsafe {
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}

unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        if message == WM_NCCREATE {
            let creation = &*(lparam as *const CREATESTRUCTW);
            SetWindowLongPtrW(window, GWLP_USERDATA, creation.lpCreateParams as isize);
        }
        let pointer = GetWindowLongPtrW(window, GWLP_USERDATA) as *const TrayState;
        if !pointer.is_null() {
            let state = &*pointer;
            if message == state.taskbar_created {
                state.add_icon(window);
                return 0;
            }
            match message {
                ICON_MESSAGE if lparam as u32 == WM_LBUTTONUP => {
                    let now = Instant::now();
                    let interval = u128::from(GetDoubleClickTime());
                    if state
                        .last_click
                        .get()
                        .is_none_or(|last| now.duration_since(last).as_millis() > interval)
                    {
                        state.last_click.set(Some(now));
                        state.control.open();
                    }
                    return 0;
                }
                ICON_MESSAGE if matches!(lparam as u32, WM_RBUTTONUP | WM_CONTEXTMENU) => {
                    state.show_menu(window);
                    return 0;
                }
                OPEN_MESSAGE => {
                    state.control.open();
                    return 0;
                }
                WM_TIMER if wparam == STOP_TIMER => {
                    if state.control.is_stopped() {
                        EndMenu();
                        PostQuitMessage(0);
                    } else if !state.added.get() {
                        state.add_icon(window);
                    }
                    return 0;
                }
                WM_CLOSE => {
                    state.control.quit();
                    return 0;
                }
                WM_NCDESTROY => {
                    SetWindowLongPtrW(window, GWLP_USERDATA, 0);
                }
                _ => {}
            }
        }
        DefWindowProcW(window, message, wparam, lparam)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_small_icon_size_gets_a_frame_and_a_windows_icon() {
        for size in [16, 20, 24, 32, 48] {
            let frame = pick_frame(ICON, size).unwrap();
            assert_eq!(&frame[..4], &40u32.to_le_bytes(), "size {size}");
            assert_eq!(&frame[4..8], &size.to_le_bytes(), "size {size}");
            assert_eq!(&frame[8..12], &(size * 2).to_le_bytes(), "size {size}");
            assert!(icon_of_size(size).is_ok(), "size {size}");
        }
    }
}
