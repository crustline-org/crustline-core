//! One window of Windows with one page in it.

#![allow(unsafe_code)]

use std::cell::RefCell;
use std::collections::VecDeque;
use std::io;
use std::ptr::{null, null_mut};

use anyhow::{Context, Result};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    COLOR_BTNFACE, COLOR_WINDOW, COLOR_WINDOWTEXT, CreateFontW, DEFAULT_CHARSET, DT_CALCRECT,
    DT_NOPREFIX, DT_WORDBREAK, DrawTextW, FillRect, GetDC, GetSysColor, GetSysColorBrush, HDC,
    HFONT, InvalidateRect, ReleaseDC, SelectObject, SetBkColor, SetTextColor,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::GetDpiForSystem;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRectEx, BN_CLICKED, BS_DEFPUSHBUTTON, CreateWindowExW, DefWindowProcW,
    DestroyWindow, DispatchMessageW, EN_CHANGE, ES_AUTOVSCROLL, ES_MULTILINE, GW_CHILD,
    GetClientRect, GetDlgCtrlID, GetMessageW, GetSystemMetrics, GetWindow, GetWindowTextLengthW,
    GetWindowTextW, IDC_ARROW, IDI_APPLICATION, IsDialogMessageW, LoadCursorW, LoadIconW,
    MB_ICONERROR, MB_OK, MSG, MessageBoxW, PostMessageW, RegisterClassW, SM_CXSCREEN, SM_CYSCREEN,
    SW_SHOWNORMAL, SendMessageW, SetForegroundWindow, SetTimer, SetWindowDisplayAffinity,
    SetWindowTextW, ShowWindow, TranslateMessage, WDA_EXCLUDEFROMCAPTURE, WDA_MONITOR, WDA_NONE,
    WM_APP, WM_CLOSE, WM_COMMAND, WM_CTLCOLORBTN, WM_CTLCOLORSTATIC, WM_ERASEBKGND, WM_SETFONT,
    WM_TIMER, WNDCLASSW, WS_CAPTION, WS_CHILD, WS_EX_CLIENTEDGE, WS_MINIMIZEBOX, WS_OVERLAPPED,
    WS_SYSMENU, WS_TABSTOP, WS_VISIBLE, WS_VSCROLL,
};
use zeroize::Zeroizing;

use super::super::wide;

const CLASS: &str = "CrustlinePlayer";
const STYLE: u32 = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
const TICK_MS: u32 = 300;

// Sizes for a screen of 96 dots per inch.
const WIDTH: i32 = 600;
const HEIGHT: i32 = 460;
const MARGIN: i32 = 28;
const FOOTER: i32 = 64;
const BUTTON: i32 = 34;
const FIELD: i32 = 110;
const COLUMNS: i32 = 4;
const ROW: i32 = 30;

// `IsDialogMessageW` sends 1 for the Enter key and 2 for Escape.
const PRIMARY: i32 = 1;
const CANCEL: i32 = 2;
const OTHER: i32 = 3;
const WORDS: i32 = 4;
const NOTE: i32 = 5;
const NOTE_BAD: i32 = 6;
/// For everything that needs no name.
const TEXT: i32 = 7;

/// What is in the window. Everything is optional but the title and the text.
#[derive(Default)]
pub struct Page<'a> {
    pub title: &'a str,
    pub text: &'a str,
    /// Shown with their numbers, and kept out of screenshots.
    pub words: Option<&'a str>,
    /// A field for words, also kept out of screenshots.
    pub has_field: bool,
    pub note: &'a str,
    /// The button for the Enter key.
    pub primary: Option<&'a str>,
    /// The button for the Escape key.
    pub cancel: Option<&'a str>,
    pub other: Option<&'a str>,
}

/// What the player has done.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Primary,
    Cancel,
    Other,
    /// The text in the field has changed.
    Typed,
    /// Some time has passed.
    Tick,
    /// The cross of the window.
    Closed,
}

thread_local! {
    /// Windows calls [`procedure`] from inside other calls. So it only takes
    /// notes, and [`Frame::next`] hands them out.
    static EVENTS: RefCell<VecDeque<Event>> = const { RefCell::new(VecDeque::new()) };
}

pub struct Frame {
    window: HWND,
    dpi: i32,
    text: HFONT,
    title: HFONT,
    field: HWND,
    note: HWND,
}

impl Frame {
    /// An empty window in the middle of the screen. One for each thread.
    pub fn open(title: &str) -> Result<Self> {
        EVENTS.with_borrow_mut(VecDeque::clear);
        let (class, title) = (wide(CLASS), wide(title));
        // SAFETY: the texts have an end and live during the calls, and
        // `procedure` is a function of the kind that the class needs. A second
        // registration fails without harm. The other pointers may be null.
        unsafe {
            let dpi = GetDpiForSystem() as i32;
            let instance = GetModuleHandleW(null());
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(procedure),
                hInstance: instance,
                hIcon: LoadIconW(null_mut(), IDI_APPLICATION),
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                lpszClassName: class.as_ptr(),
                ..Default::default()
            });
            let mut area = RECT {
                left: 0,
                top: 0,
                right: WIDTH * dpi / 96,
                bottom: HEIGHT * dpi / 96,
            };
            AdjustWindowRectEx(&raw mut area, STYLE, 0, 0);
            let (width, height) = (area.right - area.left, area.bottom - area.top);
            let window = CreateWindowExW(
                0,
                class.as_ptr(),
                title.as_ptr(),
                STYLE,
                ((GetSystemMetrics(SM_CXSCREEN) - width) / 2).max(0),
                ((GetSystemMetrics(SM_CYSCREEN) - height) / 2).max(0),
                width,
                height,
                null_mut(),
                null_mut(),
                instance,
                null(),
            );
            if window.is_null() {
                return Err(io::Error::last_os_error()).context("cannot open the window");
            }
            SetTimer(window, 1, TICK_MS, None);
            Ok(Self {
                window,
                dpi,
                text: font(15 * dpi / 96, 400),
                title: font(24 * dpi / 96, 600),
                field: null_mut(),
                note: null_mut(),
            })
        }
    }

    /// Puts this page in the place of the one before.
    pub fn show(&mut self, page: &Page<'_>) -> Result<()> {
        (self.field, self.note) = (null_mut(), null_mut());
        // SAFETY: the window belongs to this thread and is open as long as
        // `self` lives.
        unsafe {
            loop {
                let child = GetWindow(self.window, GW_CHILD);
                if child.is_null() || DestroyWindow(child) == 0 {
                    break;
                }
            }
            let is_secret = page.words.is_some() || page.has_field;
            let is_hidden =
                is_secret && SetWindowDisplayAffinity(self.window, WDA_EXCLUDEFROMCAPTURE) != 0;
            if !is_hidden {
                // Before Windows 10 of 2020, a black area is in the picture.
                let affinity = if is_secret { WDA_MONITOR } else { WDA_NONE };
                SetWindowDisplayAffinity(self.window, affinity);
            }
        }
        let width = WIDTH - 2 * MARGIN;
        let mut top = MARGIN;
        for (text, font) in [(page.title, self.title), (page.text, self.text)] {
            let height = self.height(text, font, width);
            self.label(text, font, TEXT, (MARGIN, top, width, height))?;
            top += height + 14;
        }
        if let Some(words) = page.words {
            let column = width / COLUMNS;
            for (index, word) in (0..).zip(words.split(' ')) {
                let (left, top) = (index % COLUMNS * column, top + index / COLUMNS * ROW);
                let number = format!("{}.", index + 1);
                let number_place = (MARGIN + left, top, 26, ROW);
                self.label(&number, self.text, TEXT, number_place)?;
                let word_place = (MARGIN + left + 28, top, column - 30, ROW);
                self.label(word, self.text, WORDS, word_place)?;
            }
        }
        if page.has_field {
            let style = WS_TABSTOP | WS_VSCROLL | (ES_MULTILINE | ES_AUTOVSCROLL) as u32;
            let place = (MARGIN, top, width, FIELD);
            self.field = self.control("EDIT", "", style, WORDS, self.text, place)?;
            top += FIELD + 10;
            self.note = self.label(page.note, self.text, NOTE, (MARGIN, top, width, 44))?;
        }
        self.buttons(page)?;
        // SAFETY: as above. The first call may take over how this program was
        // started, which is hidden, so there is a second one.
        unsafe {
            InvalidateRect(self.window, null(), 1);
            ShowWindow(self.window, SW_SHOWNORMAL);
            ShowWindow(self.window, SW_SHOWNORMAL);
            SetForegroundWindow(self.window);
            if !self.field.is_null() {
                SetFocus(self.field);
            }
        }
        Ok(())
    }

    /// From the right: the button for Enter, the one for Escape. The third is
    /// on the left.
    fn buttons(&self, page: &Page<'_>) -> Result<()> {
        let top = HEIGHT - FOOTER + (FOOTER - BUTTON) / 2;
        let mut right = WIDTH - MARGIN;
        let mut first: HWND = null_mut();
        for (text, id) in [(page.primary, PRIMARY), (page.cancel, CANCEL)] {
            let Some(text) = text else { continue };
            let width = self.button_width(text);
            let style = WS_TABSTOP
                | if id == PRIMARY {
                    BS_DEFPUSHBUTTON as u32
                } else {
                    0
                };
            let place = (right - width, top, width, BUTTON);
            let button = self.control("BUTTON", text, style, id, self.text, place)?;
            right -= width + 10;
            if first.is_null() {
                first = button;
            }
        }
        if let Some(text) = page.other {
            let place = (MARGIN, top, self.button_width(text), BUTTON);
            self.control("BUTTON", text, WS_TABSTOP, OTHER, self.text, place)?;
        }
        // SAFETY: the button was just made by this thread, or is null, which
        // takes the focus away.
        unsafe { SetFocus(first) };
        Ok(())
    }

    fn button_width(&self, text: &str) -> i32 {
        let area = self.measure(text, self.text, WIDTH);
        ((area.right - area.left) * 96 / self.dpi + 36).max(100)
    }

    fn height(&self, text: &str, font: HFONT, width: i32) -> i32 {
        let area = self.measure(text, font, width);
        // Rounded up, so that the last line is not cut off.
        ((area.bottom - area.top) * 96 + self.dpi - 1) / self.dpi + 1
    }

    /// The space that a text takes, in dots of this screen.
    fn measure(&self, text: &str, font: HFONT, width: i32) -> RECT {
        let text = wide(text);
        let mut area = RECT {
            right: self.scale(width),
            ..Default::default()
        };
        // SAFETY: the text has an end, and all values live during the calls.
        // The font before is put back, and the context is given back.
        unsafe {
            let context = GetDC(self.window);
            let before = SelectObject(context, font);
            let format = DT_CALCRECT | DT_WORDBREAK | DT_NOPREFIX;
            DrawTextW(context, text.as_ptr(), -1, &raw mut area, format);
            SelectObject(context, before);
            ReleaseDC(self.window, context);
        }
        area
    }

    fn label(&self, text: &str, font: HFONT, id: i32, place: (i32, i32, i32, i32)) -> Result<HWND> {
        // An ampersand is an ampersand.
        const SS_NOPREFIX: u32 = 0x80;
        self.control("STATIC", text, SS_NOPREFIX, id, font, place)
    }

    /// `place` is left, top, width and height.
    fn control(
        &self,
        class: &str,
        text: &str,
        style: u32,
        id: i32,
        font: HFONT,
        (left, top, width, height): (i32, i32, i32, i32),
    ) -> Result<HWND> {
        // Text for the window may be one of the 24 words.
        let (class, text) = (wide(class), Zeroizing::new(wide(text)));
        let border = if style & WS_VSCROLL == 0 {
            0
        } else {
            WS_EX_CLIENTEDGE
        };
        // SAFETY: the texts have an end and live during the call. For a child,
        // the menu is its number. The font lives as long as the window.
        unsafe {
            let control = CreateWindowExW(
                border,
                class.as_ptr(),
                text.as_ptr(),
                WS_CHILD | WS_VISIBLE | style,
                self.scale(left),
                self.scale(top),
                self.scale(width),
                self.scale(height),
                self.window,
                id as usize as _,
                GetModuleHandleW(null()),
                null(),
            );
            if control.is_null() {
                return Err(io::Error::last_os_error()).context("cannot fill the window");
            }
            SendMessageW(control, WM_SETFONT, font as usize, 0);
            Ok(control)
        }
    }

    fn scale(&self, size: i32) -> i32 {
        size * self.dpi / 96
    }

    /// Changes the note below the field.
    pub fn note(&self, text: &str, is_bad: bool) {
        use windows_sys::Win32::UI::WindowsAndMessaging::{GWLP_ID, SetWindowLongPtrW};

        let text = wide(text);
        let id = if is_bad { NOTE_BAD } else { NOTE };
        // SAFETY: the text has an end, and Windows refuses a window that is
        // null.
        unsafe {
            // The number of the control decides about its colour.
            SetWindowLongPtrW(self.note, GWLP_ID, id as isize);
            SetWindowTextW(self.note, text.as_ptr());
            InvalidateRect(self.note, null(), 1);
        }
    }

    /// What is in the field.
    pub fn typed(&self) -> Zeroizing<String> {
        // SAFETY: the buffer has the length that Windows is told, and Windows
        // refuses a window that is null.
        let text = unsafe {
            let len = GetWindowTextLengthW(self.field).max(0) + 1;
            let mut text = Zeroizing::new(vec![0_u16; len as usize]);
            let copied = GetWindowTextW(self.field, text.as_mut_ptr(), len);
            text.truncate(copied.max(0) as usize);
            text
        };
        Zeroizing::new(String::from_utf16_lossy(&text))
    }

    /// Waits for the player. `None` if Windows ends the program.
    pub fn next(&mut self) -> Result<Option<Event>> {
        loop {
            if let Some(event) = EVENTS.with_borrow_mut(VecDeque::pop_front) {
                return Ok(Some(event));
            }
            let mut message = MSG::default();
            // SAFETY: the message is a value of this call, and the window
            // belongs to this thread.
            unsafe {
                match GetMessageW(&raw mut message, null_mut(), 0, 0) {
                    0 => return Ok(None),
                    -1 => return Err(io::Error::last_os_error()).context("the window has failed"),
                    _ => {}
                }
                if IsDialogMessageW(self.window, &raw const message) == 0 {
                    TranslateMessage(&raw const message);
                    DispatchMessageW(&raw const message);
                }
            }
        }
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        // SAFETY: the window belongs to this thread, and nothing uses it after
        // this. The two fonts end with the program.
        unsafe { DestroyWindow(self.window) };
    }
}

/// Tells about an error that leaves no window to show it in.
pub fn fail(error: &anyhow::Error) {
    let text = wide(&format!("{error:#}"));
    let title = wide("Crustline");
    // SAFETY: the texts have an end and live during the call.
    unsafe {
        MessageBoxW(
            null_mut(),
            text.as_ptr(),
            title.as_ptr(),
            MB_OK | MB_ICONERROR,
        )
    };
}

/// # Safety
///
/// Only for Windows, or with values as Windows hands them over.
unsafe extern "system" fn procedure(
    window: HWND,
    message: u32,
    first: WPARAM,
    second: LPARAM,
) -> LRESULT {
    let event = match message {
        WM_CLOSE => Some(Event::Closed),
        WM_TIMER => Some(Event::Tick),
        WM_COMMAND => {
            let (id, what) = ((first & 0xFFFF) as i32, (first >> 16) as u32);
            match (id, what) {
                (PRIMARY, BN_CLICKED) => Some(Event::Primary),
                (CANCEL, BN_CLICKED) => Some(Event::Cancel),
                (OTHER, BN_CLICKED) => Some(Event::Other),
                (WORDS, EN_CHANGE) => Some(Event::Typed),
                _ => None,
            }
        }
        _ => None,
    };
    if let Some(event) = event {
        EVENTS.with_borrow_mut(|events| events.push_back(event));
        // SAFETY: the window is the one that Windows has named. The message
        // has no meaning but to wake `Frame::next`.
        unsafe { PostMessageW(window, WM_APP, 0, 0) };
        return 0;
    }
    // SAFETY: Windows hands over a context and a control that are valid during
    // the call. The brushes of the system need not be freed.
    unsafe {
        match message {
            WM_ERASEBKGND => {
                erase(window, first as HDC);
                1
            }
            WM_CTLCOLORSTATIC => {
                let color = match GetDlgCtrlID(second as HWND) {
                    // Dark red, unless the player has chosen dark colours.
                    NOTE_BAD if GetSysColor(COLOR_WINDOW) == 0x00FF_FFFF => 0x0020_20B0,
                    _ => GetSysColor(COLOR_WINDOWTEXT),
                };
                SetTextColor(first as HDC, color);
                SetBkColor(first as HDC, GetSysColor(COLOR_WINDOW));
                GetSysColorBrush(COLOR_WINDOW) as LRESULT
            }
            // What is around the round corners of a button.
            WM_CTLCOLORBTN => GetSysColorBrush(COLOR_BTNFACE) as LRESULT,
            _ => DefWindowProcW(window, message, first, second),
        }
    }
}

/// # Safety
///
/// The window and the context have to be valid.
unsafe fn erase(window: HWND, context: HDC) {
    let mut area = RECT::default();
    // SAFETY: the caller sees to it, and the areas are values of this call.
    unsafe {
        GetClientRect(window, &raw mut area);
        let footer = FOOTER * GetDpiForSystem() as i32 / 96;
        let (mut above, mut below) = (area, area);
        above.bottom -= footer;
        below.top = above.bottom;
        FillRect(context, &raw const above, GetSysColorBrush(COLOR_WINDOW));
        FillRect(context, &raw const below, GetSysColorBrush(COLOR_BTNFACE));
    }
}

fn font(height: i32, weight: i32) -> HFONT {
    let name = wide("Segoe UI");
    // SAFETY: the name has an end and lives during the call. Windows takes
    // another font if there is none of this name.
    unsafe {
        CreateFontW(
            -height,
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            0,
            0,
            // CLEARTYPE_QUALITY
            5,
            0,
            name.as_ptr(),
        )
    }
}
