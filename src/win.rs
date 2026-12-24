//! Win32: cari jendela uxplay, tangkap layar untuk kalibrasi, dan hook mouse untuk kontrol.
//! Klik di area video jendela mirror ditangkap (tidak diteruskan ke jendela) lalu dikirim ke ESP32.
use crate::phone::Cmd;
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::SeqCst};
use std::sync::mpsc::Sender;
use std::sync::{Mutex, OnceLock};
use std::thread;
use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// Setelan Windows "Efek animasi" (Aksesibilitas > Efek visual), dibaca sekali saat mulai.
pub fn animations_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let mut v: BOOL = 1;
        let ok = unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&mut v as *mut BOOL).cast(), 0) };
        ok == 0 || v != 0
    })
}

pub fn windows_of_pid(pid: u32) -> Vec<HWND> {
    unsafe extern "system" fn cb(hwnd: HWND, lp: LPARAM) -> BOOL {
        let data = &mut *(lp as *mut (u32, Vec<HWND>));
        let mut p = 0u32;
        GetWindowThreadProcessId(hwnd, &mut p);
        if p == data.0 && IsWindowVisible(hwnd) != 0 {
            data.1.push(hwnd);
        }
        1
    }
    let mut data: (u32, Vec<HWND>) = (pid, Vec::new());
    unsafe { EnumWindows(Some(cb), &mut data as *mut _ as LPARAM) };
    data.1
}

/// Area konten jendela (x, y, w, h) dalam piksel layar.
pub fn client_rect_screen(hwnd: HWND) -> (i32, i32, i32, i32) {
    unsafe {
        let mut r: RECT = zeroed();
        GetClientRect(hwnd, &mut r);
        let mut pt = POINT { x: 0, y: 0 };
        ClientToScreen(hwnd, &mut pt);
        (pt.x, pt.y, r.right - r.left, r.bottom - r.top)
    }
}

/// Persegi video (aspect = lebar/tinggi) yang ditampilkan di tengah area w x h.
pub fn fit_rect(x: f64, y: f64, w: f64, h: f64, aspect: f64) -> [f64; 4] {
    if w <= 0.0 || h <= 0.0 {
        return [x, y, 0.0, 0.0];
    }
    let (vw, vh) = if w / h > aspect { (h * aspect, h) } else { (w, w / aspect) };
    [x + (w - vw) / 2.0, y + (h - vh) / 2.0, vw, vh]
}

/// Persegi video iPhone di jendela uxplay terbesar milik `pid`.
pub fn video_rect(pid: u32, aspect: f64) -> Option<[f64; 4]> {
    let best = windows_of_pid(pid)
        .into_iter()
        .map(client_rect_screen)
        .filter(|r| r.2 > 100 && r.3 > 100)
        .max_by_key(|r| r.2 as i64 * r.3 as i64)?;
    Some(fit_rect(best.0 as f64, best.1 as f64, best.2 as f64, best.3 as f64, aspect))
}

/// Tangkap area layar sebagai grayscale (w*h byte).
pub fn capture_gray(x: i32, y: i32, w: i32, h: i32) -> Option<Vec<u8>> {
    if w <= 0 || h <= 0 {
        return None;
    }
    unsafe {
        let screen = GetDC(null_mut());
        let mem = CreateCompatibleDC(screen);
        let bmp = CreateCompatibleBitmap(screen, w, h);
        let old = SelectObject(mem, bmp);
        let ok = BitBlt(mem, 0, 0, w, h, screen, x, y, SRCCOPY) != 0;
        let mut bi: BITMAPINFO = zeroed();
        bi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        bi.bmiHeader.biWidth = w;
        bi.bmiHeader.biHeight = -h; // top-down
        bi.bmiHeader.biPlanes = 1;
        bi.bmiHeader.biBitCount = 32;
        bi.bmiHeader.biCompression = BI_RGB;
        let mut buf = vec![0u8; (w * h * 4) as usize];
        let lines = GetDIBits(mem, bmp, 0, h as u32, buf.as_mut_ptr().cast(), &mut bi, DIB_RGB_COLORS);
        SelectObject(mem, old);
        DeleteObject(bmp);
        DeleteDC(mem);
        ReleaseDC(null_mut(), screen);
        if !ok || lines == 0 {
            return None;
        }
        Some(
            buf.chunks_exact(4)
                .map(|p| (0.114 * p[0] as f32 + 0.587 * p[1] as f32 + 0.299 * p[2] as f32) as u8)
                .collect(),
        )
    }
}

// ---------- hook mouse global ----------
pub struct HookShared {
    pub enabled: AtomicBool,
    pub rect: Mutex<Option<[f64; 4]>>,
    pub pid: AtomicU32,
    dragging: AtomicBool,
    tx: Mutex<Sender<Cmd>>,
}

static HOOK: OnceLock<HookShared> = OnceLock::new();

pub fn install_hook(tx: Sender<Cmd>) -> &'static HookShared {
    HOOK.get_or_init(|| {
        thread::spawn(|| unsafe {
            SetWindowsHookExW(WH_MOUSE_LL, Some(hook_proc), GetModuleHandleW(null()), 0);
            let mut msg: MSG = zeroed();
            while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {}
        });
        HookShared {
            enabled: AtomicBool::new(false),
            rect: Mutex::new(None),
            pid: AtomicU32::new(0),
            dragging: AtomicBool::new(false),
            tx: Mutex::new(tx),
        }
    })
}

unsafe fn owned_by(pt: POINT, pid: u32) -> bool {
    let w = WindowFromPoint(pt);
    if w.is_null() {
        return false;
    }
    let root = GetAncestor(w, GA_ROOT);
    let mut p = 0u32;
    GetWindowThreadProcessId(if root.is_null() { w } else { root }, &mut p);
    p == pid
}

unsafe extern "system" fn hook_proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        if let Some(s) = HOOK.get() {
            if s.enabled.load(SeqCst) {
                let ms = &*(lp as *const MSLLHOOKSTRUCT);
                let rect = *s.rect.lock().unwrap();
                if let Some(r) = rect.filter(|r| r[2] > 0.0 && r[3] > 0.0) {
                    let (x, y) = (ms.pt.x as f64, ms.pt.y as f64);
                    let (fx, fy) = ((x - r[0]) / r[2], (y - r[1]) / r[3]);
                    let inside = (0.0..1.0).contains(&fx) && (0.0..1.0).contains(&fy);
                    let send = |c: Cmd| {
                        let _ = s.tx.lock().unwrap().send(c);
                    };
                    match wp as u32 {
                        WM_LBUTTONDOWN if inside && owned_by(ms.pt, s.pid.load(SeqCst)) => {
                            s.dragging.store(true, SeqCst);
                            send(Cmd::Press(fx, fy));
                            return 1;
                        }
                        WM_MOUSEMOVE if s.dragging.load(SeqCst) => {
                            send(Cmd::DragTo(fx.clamp(0.0, 1.0), fy.clamp(0.0, 1.0)));
                        }
                        WM_LBUTTONUP if s.dragging.load(SeqCst) => {
                            s.dragging.store(false, SeqCst);
                            send(Cmd::DragTo(fx.clamp(0.0, 1.0), fy.clamp(0.0, 1.0)));
                            send(Cmd::Release);
                            return 1;
                        }
                        WM_MOUSEWHEEL if inside && owned_by(ms.pt, s.pid.load(SeqCst)) => {
                            let delta = (ms.mouseData >> 16) as u16 as i16;
                            send(Cmd::Scroll(if delta > 0 { 1 } else { -1 }));
                            return 1;
                        }
                        _ => {}
                    }
                }
            }
        }
    }
    CallNextHookEx(null_mut(), code, wp, lp)
}
