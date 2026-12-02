// language: Rust, file: src/main.rs, target: Windows 10/11
// SysHud — отдельная программа: прозрачный оверлей FPS / CPU / RAM поверх всех окон.
// Настройки — в меню иконки в системном трее.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod sys;
mod win;

use std::ffi::c_void;
use std::mem::size_of;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use win::*;

const TRAY_ID: u32 = 1;
const TRAY_MSG: UINT = WM_APP + 1;
const TIMER_STATS: usize = 1;
const TIMER_FPS: usize = 2;
const TIMER_MOVE: usize = 3;

const ID_SHOW: usize = 1;
const ID_FPS: usize = 10;
const ID_CPU: usize = 11;
const ID_RAM: usize = 12;
const ID_BG: usize = 13;
const ID_POS_TL: usize = 20;
const ID_POS_TR: usize = 21;
const ID_POS_BL: usize = 22;
const ID_POS_BR: usize = 23;
const ID_POS_CUSTOM: usize = 24;
const ID_OP_BASE: usize = 30; // 30..=39 → 10%..100% с шагом 10
const ID_AUTOSTART: usize = 40;
const ID_EXIT: usize = 99;

const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";

static APP: Mutex<Option<App>> = Mutex::new(None);
static FPS: AtomicU32 = AtomicU32::new(0);

// ---------------------------------------------------------------- настройки

#[derive(Clone)]
struct Settings {
    visible: bool,
    show_fps: bool,
    show_cpu: bool,
    show_ram: bool,
    bg: bool,
    corner: u8,
    pos_x: i32,
    pos_y: i32,
    opacity: u8,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            visible: true,
            show_fps: true,
            show_cpu: true,
            show_ram: true,
            bg: true,
            corner: 0,
            pos_x: 0,
            pos_y: 0,
            opacity: 100,
        }
    }
}

fn config_path() -> PathBuf {
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("syshud")
        .join("config.ini")
}

impl Settings {
    fn load() -> Self {
        let mut s = Self::default();
        let Ok(text) = std::fs::read_to_string(config_path()) else { return s };
        for line in text.lines() {
            let Some((key, val)) = line.split_once('=') else { continue };
            let val = val.trim();
            match key.trim() {
                "visible" => s.visible = val == "1",
                "fps" => s.show_fps = val == "1",
                "cpu" => s.show_cpu = val == "1",
                "ram" => s.show_ram = val == "1",
                "bg" => s.bg = val != "0",
                "corner" => s.corner = val.parse::<u8>().unwrap_or(0).min(4),
                "pos_x" => s.pos_x = val.parse::<i32>().unwrap_or(0),
                "pos_y" => s.pos_y = val.parse::<i32>().unwrap_or(0),
                "opacity" => {
                    // только шаг 10: 10, 20, … 100
                    let v = val.parse::<i32>().unwrap_or(100).clamp(10, 100);
                    s.opacity = (((v + 5) / 10) * 10).clamp(10, 100) as u8;
                }
                _ => {}
            }
        }
        s
    }

    fn save(&self) {
        let path = config_path();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let text = format!(
            "visible={}\nfps={}\ncpu={}\nram={}\nbg={}\ncorner={}\npos_x={}\npos_y={}\nopacity={}\n",
            self.visible as u8,
            self.show_fps as u8,
            self.show_cpu as u8,
            self.show_ram as u8,
            self.bg as u8,
            self.corner,
            self.pos_x,
            self.pos_y,
            self.opacity
        );
        let _ = std::fs::write(path, text);
    }
}

// ---------------------------------------------------------------- приложение

struct Segment {
    label: Vec<u16>,
    value: Vec<u16>,
    color: u32,
}

struct App {
    settings: Settings,
    overlay: HWND,
    tray: HWND,
    icon: HICON,
    font_label: HFONT,
    font_value: HFONT,
    dpi: i32,
    width: i32,
    height: i32,
    stats: sys::Stats,
    fps: u32,
    moving: bool,
    drag_offset: Option<(i32, i32)>,
}

impl App {
    fn px(&self, v: i32) -> i32 {
        unsafe { MulDiv(v, self.dpi, 96) }
    }

    fn pad(&self) -> i32 {
        self.px(10)
    }

    fn gap(&self) -> i32 {
        self.px(8)
    }

    fn lv_gap(&self) -> i32 {
        self.px(4)
    }

    fn sep_w(&self) -> i32 {
        self.px(1).max(1)
    }

    fn init_gdi(&mut self) {
        let d = unsafe { GetDpiForWindow(self.overlay) };
        self.dpi = if d == 0 { 96 } else { d as i32 };
        self.font_label = unsafe { create_font(self.px(9), 400) };
        self.font_value = unsafe { create_font(self.px(11), 600) };
    }

    fn set_dpi(&mut self, dpi: i32) {
        self.dpi = if dpi > 0 { dpi } else { 96 };
        unsafe {
            DeleteObject(self.font_label);
            DeleteObject(self.font_value);
        }
        self.font_label = unsafe { create_font(self.px(9), 400) };
        self.font_value = unsafe { create_font(self.px(11), 600) };
        self.relayout();
    }

    fn segments(&self) -> Vec<Segment> {
        let bg = self.settings.bg;
        let normal = if bg { rgb(213, 216, 221) } else { rgb(240, 242, 246) };
        let warn = if bg { rgb(227, 197, 103) } else { rgb(246, 214, 110) };
        let bad = if bg { rgb(229, 107, 107) } else { rgb(246, 130, 130) };
        let muted = if bg { rgb(138, 141, 149) } else { rgb(186, 189, 197) };
        let mut out = Vec::new();

        if self.settings.show_fps {
            let (text, color) = if self.fps == 0 {
                ("\u{2014}".to_owned(), muted)
            } else if self.fps < 30 {
                (self.fps.to_string(), bad)
            } else if self.fps < 50 {
                (self.fps.to_string(), warn)
            } else {
                (self.fps.to_string(), normal)
            };
            out.push(Segment { label: u("FPS"), value: u(&text), color });
        }

        if self.settings.show_cpu {
            let c = self.stats.cpu;
            let color = if c >= 85 { bad } else if c >= 60 { warn } else { normal };
            out.push(Segment { label: u("CPU"), value: u(&format!("{c}%")), color });
        }

        if self.settings.show_ram {
            let pct = if self.stats.total_gb > 0.0 {
                self.stats.used_gb / self.stats.total_gb * 100.0
            } else {
                0.0
            };
            let color = if pct >= 90.0 { bad } else if pct >= 75.0 { warn } else { normal };
            out.push(Segment { label: u("RAM"), value: u(&self.stats.ram_text()), color });
        }

        out
    }

    fn measure(&self) -> i32 {
        let segs = self.segments();
        if segs.is_empty() {
            return self.px(80);
        }
        let hdc = unsafe { GetDC(self.overlay) };
        if hdc == 0 {
            return self.px(80);
        }
        let mut total = self.pad() * 2 + self.px(2);
        let mut first = true;
        for s in &segs {
            if !first {
                total += self.gap() * 2 + self.sep_w();
            }
            first = false;
            let mut sz = SIZE::default();
            unsafe {
                SelectObject(hdc, self.font_label);
                GetTextExtentPoint32W(hdc, s.label.as_ptr(), s.label.len() as i32, &mut sz);
                total += sz.cx + self.lv_gap();
                SelectObject(hdc, self.font_value);
                GetTextExtentPoint32W(hdc, s.value.as_ptr(), s.value.len() as i32, &mut sz);
                total += sz.cx;
            }
        }
        unsafe { ReleaseDC(self.overlay, hdc); }
        total.max(self.px(80))
    }

    fn relayout(&mut self) {
        self.width = self.measure();
        self.height = self.px(30);
        self.place();
    }

    fn place(&mut self) {
        if self.overlay == 0 || self.width <= 0 || self.height <= 0 {
            return;
        }
        unsafe {
            let mon = MonitorFromWindow(self.overlay, MONITOR_DEFAULTTOPRIMARY);
            let mut mi = MONITORINFO::default();
            mi.cb_size = size_of::<MONITORINFO>() as u32;
            if GetMonitorInfoW(mon, &mut mi) == 0 {
                return;
            }
            let wa = mi.rc_work;
            let margin = self.px(12);
            let (x, y) = if self.settings.corner == 4 {
                (self.settings.pos_x, self.settings.pos_y)
            } else {
                let x = if self.settings.corner == 0 || self.settings.corner == 2 {
                    wa.left + margin
                } else {
                    wa.right - self.width - margin
                };
                let y = if self.settings.corner < 2 {
                    wa.top + margin
                } else {
                    wa.bottom - self.height - margin
                };
                (x, y)
            };
            // своя позиция не должна потеряться за краем экрана
            let max_x = (wa.right - self.width).max(wa.left);
            let max_y = (wa.bottom - self.height).max(wa.top);
            let x = x.clamp(wa.left, max_x);
            let y = y.clamp(wa.top, max_y);
            if self.settings.corner == 4 {
                self.settings.pos_x = x;
                self.settings.pos_y = y;
            }
            SetWindowPos(self.overlay, HWND_TOPMOST, x, y, self.width, self.height, SWP_NOACTIVATE);
            self.render();
        }
    }

    fn apply_visible(&mut self) {
        if self.overlay == 0 {
            return;
        }
        unsafe {
            if self.settings.visible {
                ShowWindow(self.overlay, SW_SHOWNOACTIVATE);
                SetWindowPos(self.overlay, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
                self.render();
            } else {
                ShowWindow(self.overlay, SW_HIDE);
            }
        }
    }

    fn apply_opacity(&mut self) {
        self.render();
    }

    /// Режим «своя позиция»: оверлей становится перетаскиваемым мышью.
    fn begin_move(&mut self) {
        if self.overlay == 0 {
            return;
        }
        if !self.settings.visible {
            self.settings.visible = true;
            self.apply_visible();
        }
        self.settings.corner = 4;
        unsafe {
            let mut wr = RECT::default();
            if GetWindowRect(self.overlay, &mut wr) != 0 {
                self.settings.pos_x = wr.left;
                self.settings.pos_y = wr.top;
            }
            // убираем click-through, иначе окно не получит мышь
            let ex = GetWindowLongW(self.overlay, GWL_EXSTYLE) as DWORD;
            SetWindowLongW(self.overlay, GWL_EXSTYLE, (ex & !WS_EX_TRANSPARENT) as i32);
            SetWindowPos(
                self.overlay,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        }
        self.moving = true;
        self.drag_offset = None;
        self.render();
        unsafe {
            SetCursor(LoadCursorW(0, IDC_SIZEALL as *const u16));
            // если пользователь передумал — через 20 секунд режим выключится сам
            SetTimer(self.tray, TIMER_MOVE, 20000, std::ptr::null_mut());
        }
    }

    fn end_move(&mut self) {
        if !self.moving {
            return;
        }
        self.moving = false;
        self.drag_offset = None;
        unsafe {
            ReleaseCapture();
            KillTimer(self.tray, TIMER_MOVE);
            // возвращаем click-through
            let ex = GetWindowLongW(self.overlay, GWL_EXSTYLE) as DWORD;
            SetWindowLongW(self.overlay, GWL_EXSTYLE, (ex | WS_EX_TRANSPARENT) as i32);
            SetWindowPos(
                self.overlay,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        }
        self.settings.corner = 4;
        self.settings.save();
        self.place();
    }

    /// CPU и RAM измеряем раз в 2 секунды — не нужно драть систему по пустякам.
    fn tick_stats(&mut self) {
        self.stats.sample();
        if !self.settings.visible || self.overlay == 0 {
            return;
        }
        unsafe {
            SetWindowPos(self.overlay, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
        // ширина зависит от текста (9.4 → 13.9), пересчитываем при изменении статистики
        let w = self.measure();
        if w != self.width {
            self.width = w;
            self.place();
        } else {
            self.render();
        }
    }

    /// FPS читаем часто (5 раз в секунду), чтобы цифра не «скакала» рывками.
    fn tick_fps(&mut self) {
        self.fps = FPS.load(Ordering::Relaxed);
        if !self.settings.visible || self.overlay == 0 {
            return;
        }
        unsafe {
            SetWindowPos(self.overlay, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
        self.render();
    }

    /// Рисуем в 32-битный DIB с альфой и отдаём через UpdateLayeredWindow:
    /// фон можно выключить, и тогда на рабочем столе остаётся только текст.
    fn render(&mut self) {
        if self.overlay == 0 || !self.settings.visible {
            return;
        }
        let w = self.width.max(1);
        let h = self.height.max(1);
        unsafe {
            let screen = GetDC(0);
            if screen == 0 {
                return;
            }
            let mem = CreateCompatibleDC(screen);
            if mem == 0 {
                ReleaseDC(0, screen);
                return;
            }

            let mut bmi = BITMAPINFO::default();
            bmi.header.bi_size = size_of::<BITMAPINFOHEADER>() as u32;
            bmi.header.bi_width = w;
            bmi.header.bi_height = -h;
            bmi.header.bi_planes = 1;
            bmi.header.bi_bit_count = 32;
            bmi.header.bi_compression = BI_RGB;

            let mut bits: *mut c_void = std::ptr::null_mut();
            let bmp = CreateDIBSection(mem, &bmi, DIB_RGB_COLORS, &mut bits, 0, 0);
            if bmp == 0 || bits.is_null() {
                DeleteDC(mem);
                ReleaseDC(0, screen);
                return;
            }
            let old = SelectObject(mem, bmp);
            std::ptr::write_bytes(bits as *mut u8, 0, (w * h * 4) as usize);

            SetBkMode(mem, TRANSPARENT);
            if self.moving {
                // в режиме перетаскивания всегда показываем плашку с акцентной
                // рамкой: так окно видно даже при низкой прозрачности и по нему
                // легко попасть мышью
                self.fill_background(bits, w, h, rgb(124, 92, 255));
                self.draw_segments(mem, h, 0, 0, false);
            } else if self.settings.bg {
                self.fill_background(bits, w, h, rgb(42, 44, 49));
                self.draw_segments(mem, h, 0, 0, false);
            } else {
                // тень со сдвигом на 1 px: текст читается на любых обоях
                self.draw_segments(mem, h, 1, 1, true);
                let mut mask = vec![0u8; (w * h) as usize];
                let src = bits as *const u8;
                for i in 0..(w * h) as usize {
                    mask[i] = *src.add(i * 4 + 2);
                }
                std::ptr::write_bytes(bits as *mut u8, 0, (w * h * 4) as usize);
                let runs = self.draw_segments(mem, h, 0, 0, true);
                colorize(bits, w, h, &runs);
                apply_shadow(bits, &mask, w, h);
            }

            let mut wr = RECT::default();
            GetWindowRect(self.overlay, &mut wr);
            let mut dst = POINT { x: wr.left, y: wr.top };
            let mut size = SIZE { cx: w, cy: h };
            let src = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION {
                blend_op: AC_SRC_OVER,
                blend_flags: 0,
                source_constant_alpha: if self.moving {
                    255
                } else {
                    (self.settings.opacity as u32 * 255 / 100) as u8
                },
                alpha_format: AC_SRC_ALPHA,
            };
            UpdateLayeredWindow(self.overlay, screen, &mut dst, &mut size, mem, &src, 0, &blend, ULW_ALPHA);

            SelectObject(mem, old);
            DeleteObject(bmp);
            DeleteDC(mem);
            ReleaseDC(0, screen);
        }
    }

    /// Рисует текст сегментов в DC. `white` — для маски/тени, `ox/oy` — сдвиг.
    fn draw_segments(
        &self,
        mem: HDC,
        h: i32,
        ox: i32,
        oy: i32,
        white: bool,
    ) -> Vec<(i32, i32, u32)> {
        let segs = self.segments();
        let label_color = if self.settings.bg {
            rgb(110, 115, 125)
        } else {
            rgb(196, 199, 206)
        };
        let mut runs = Vec::new();
        let mut x = self.pad() + ox;
        let mut first = true;
        let mut sz = SIZE::default();
        unsafe {
            for s in &segs {
                if !first {
                    x += self.gap();
                    if self.settings.bg {
                        let sr = RECT {
                            left: x,
                            top: self.px(8) + oy,
                            right: x + self.sep_w(),
                            bottom: h - self.px(8) + oy,
                        };
                        let sep = CreateSolidBrush(rgb(38, 40, 46));
                        FillRect(mem, &sr, sep);
                        DeleteObject(sep);
                    }
                    x += self.sep_w() + self.gap();
                }
                first = false;

                SelectObject(mem, self.font_label);
                SetTextColor(mem, if white { 0x00FF_FFFF } else { label_color });
                GetTextExtentPoint32W(mem, s.label.as_ptr(), s.label.len() as i32, &mut sz);
                let mut r = RECT { left: x, top: oy, right: x + sz.cx + 2, bottom: h + oy };
                DrawTextW(mem, s.label.as_ptr(), s.label.len() as i32, &mut r, DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
                runs.push((x, x + sz.cx, label_color));
                x += sz.cx + self.lv_gap();

                SelectObject(mem, self.font_value);
                SetTextColor(mem, if white { 0x00FF_FFFF } else { s.color });
                GetTextExtentPoint32W(mem, s.value.as_ptr(), s.value.len() as i32, &mut sz);
                let mut r2 = RECT { left: x, top: oy, right: x + sz.cx + 2, bottom: h + oy };
                DrawTextW(mem, s.value.as_ptr(), s.value.len() as i32, &mut r2, DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
                runs.push((x, x + sz.cx, s.color));
                x += sz.cx;
            }
        }
        runs
    }

    /// Скруглённая плашка: заливка + рамка в 1 пиксель, с альфой.
    fn fill_background(&self, bits: *mut c_void, w: i32, h: i32, border: u32) {
        let px = bits as *mut u8;
        let r = self.px(8).max(1) as f32;
        let bg = rgb(20, 22, 26);
        unsafe {
            for y in 0..h {
                for x in 0..w {
                    let fx = x as f32 + 0.5;
                    let fy = y as f32 + 0.5;
                    if !in_round(fx, fy, 0.0, 0.0, w as f32, h as f32, r) {
                        continue;
                    }
                    let inner = in_round(
                        fx,
                        fy,
                        1.0,
                        1.0,
                        w as f32 - 1.0,
                        h as f32 - 1.0,
                        (r - 1.0).max(0.0),
                    );
                    let c = if inner { bg } else { border };
                    let i = ((y * w + x) * 4) as usize;
                    *px.add(i) = (c & 0xFF) as u8;
                    *px.add(i + 1) = ((c >> 8) & 0xFF) as u8;
                    *px.add(i + 2) = ((c >> 16) & 0xFF) as u8;
                    *px.add(i + 3) = 255;
                }
            }
        }
    }

    fn build_menu(&self) -> HMENU {
        unsafe {
            let menu = CreatePopupMenu();
            if menu == 0 {
                return 0;
            }
            menu_item(menu, MF_STRING | check(self.settings.visible), ID_SHOW, "Показывать оверлей");
            AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());

            menu_item(menu, MF_STRING | check(self.settings.show_fps), ID_FPS, "Показывать FPS");
            menu_item(menu, MF_STRING | check(self.settings.show_cpu), ID_CPU, "Показывать CPU");
            menu_item(menu, MF_STRING | check(self.settings.show_ram), ID_RAM, "Показывать память");
            menu_item(menu, MF_STRING | check(self.settings.bg), ID_BG, "Фон (квадрат)");
            AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());

            let pos = CreatePopupMenu();
            menu_item(pos, MF_STRING | check(self.settings.corner == 0), ID_POS_TL, "Сверху слева");
            menu_item(pos, MF_STRING | check(self.settings.corner == 1), ID_POS_TR, "Сверху справа");
            menu_item(pos, MF_STRING | check(self.settings.corner == 2), ID_POS_BL, "Снизу слева");
            menu_item(pos, MF_STRING | check(self.settings.corner == 3), ID_POS_BR, "Снизу справа");
            AppendMenuW(pos, MF_SEPARATOR, 0, std::ptr::null());
            menu_item(
                pos,
                MF_STRING | check(self.settings.corner == 4),
                ID_POS_CUSTOM,
                "Своя (перетащить мышью)",
            );
            AppendMenuW(menu, MF_POPUP | MF_STRING, pos as usize, wide("Позиция").as_ptr());

            let op = CreatePopupMenu();
            for step in 1..=10u32 {
                let value = (step * 10) as u8;
                let id = ID_OP_BASE + step as usize - 1;
                let label = format!("{value}%");
                menu_item(op, MF_STRING | check(self.settings.opacity == value), id, &label);
            }
            AppendMenuW(menu, MF_POPUP | MF_STRING, op as usize, wide("Прозрачность").as_ptr());

            AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
            menu_item(
                menu,
                MF_STRING | check(autostart_enabled()),
                ID_AUTOSTART,
                "Запускать с Windows",
            );
            AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
            menu_item(menu, MF_STRING, ID_EXIT, "Выход");
            menu
        }
    }

    fn apply(&mut self, id: usize) {
        match id {
            ID_SHOW => {
                if self.moving {
                    self.end_move();
                }
                self.settings.visible = !self.settings.visible;
                self.apply_visible();
            }
            ID_FPS => {
                self.settings.show_fps = !self.settings.show_fps;
                self.relayout();
            }
            ID_CPU => {
                self.settings.show_cpu = !self.settings.show_cpu;
                self.relayout();
            }
            ID_RAM => {
                self.settings.show_ram = !self.settings.show_ram;
                self.relayout();
            }
            ID_BG => {
                self.settings.bg = !self.settings.bg;
                self.render();
            }
            ID_POS_TL | ID_POS_TR | ID_POS_BL | ID_POS_BR => {
                if self.moving {
                    self.end_move();
                }
                self.settings.corner = (id - ID_POS_TL) as u8;
                self.place();
            }
            ID_POS_CUSTOM => {
                self.begin_move();
            }
            n if (ID_OP_BASE..ID_OP_BASE + 10).contains(&n) => {
                self.settings.opacity = ((n - ID_OP_BASE + 1) * 10) as u8;
                self.apply_opacity();
            }
            ID_AUTOSTART => set_autostart(!autostart_enabled()),
            ID_EXIT => unsafe { PostQuitMessage(0) },
            _ => {}
        }
        self.settings.save();
    }
}

// ---------------------------------------------------------------- Win32 цикл

unsafe extern "system" fn wndproc(hwnd: HWND, msg: UINT, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            // рисуем через UpdateLayeredWindow, WM_PAINT только подтверждаем
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            if hdc != 0 {
                EndPaint(hwnd, &ps);
            }
            0
        }
        WM_ERASEBKGND => 1,
        WM_TIMER => {
            if let Ok(mut guard) = APP.try_lock() {
                if let Some(app) = guard.as_mut() {
                    match wp {
                        TIMER_STATS => app.tick_stats(),
                        TIMER_FPS => app.tick_fps(),
                        TIMER_MOVE => app.end_move(),
                        _ => {}
                    }
                }
            }
            0
        }
        TRAY_MSG => {
            on_tray(hwnd, lp);
            0
        }
        WM_CLOSE | WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        WM_DPICHANGED => {
            if let Ok(mut guard) = APP.try_lock() {
                if let Some(app) = guard.as_mut() {
                    if hwnd == app.overlay {
                        app.set_dpi((wp & 0xFFFF) as i32);
                        return 0;
                    }
                }
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_DISPLAYCHANGE => {
            if let Ok(mut guard) = APP.try_lock() {
                if let Some(app) = guard.as_mut() {
                    if hwnd == app.overlay {
                        app.place();
                    }
                }
            }
            0
        }
        WM_NCHITTEST => {
            // в режиме перетаскивания окно должно ловить мышь по всей площади
            if let Ok(mut guard) = APP.try_lock() {
                if let Some(app) = guard.as_mut() {
                    if app.moving && hwnd == app.overlay {
                        return HTCLIENT;
                    }
                }
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_LBUTTONDOWN => {
            if let Ok(mut guard) = APP.try_lock() {
                if let Some(app) = guard.as_mut() {
                    if app.moving && hwnd == app.overlay {
                        let mut pt = POINT::default();
                        let mut wr = RECT::default();
                        GetCursorPos(&mut pt);
                        GetWindowRect(hwnd, &mut wr);
                        app.drag_offset = Some((pt.x - wr.left, pt.y - wr.top));
                        SetCapture(hwnd);
                        return 0;
                    }
                }
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_MOUSEMOVE => {
            if let Ok(mut guard) = APP.try_lock() {
                if let Some(app) = guard.as_mut() {
                    if app.moving && hwnd == app.overlay {
                        SetCursor(LoadCursorW(0, IDC_SIZEALL as *const u16));
                        if let Some((ox, oy)) = app.drag_offset {
                            let mut pt = POINT::default();
                            GetCursorPos(&mut pt);
                            let x = pt.x - ox;
                            let y = pt.y - oy;
                            app.settings.pos_x = x;
                            app.settings.pos_y = y;
                            SetWindowPos(
                                hwnd,
                                HWND_TOPMOST,
                                x,
                                y,
                                0,
                                0,
                                SWP_NOSIZE | SWP_NOACTIVATE,
                            );
                        }
                        return 0;
                    }
                }
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_LBUTTONUP => {
            if let Ok(mut guard) = APP.try_lock() {
                if let Some(app) = guard.as_mut() {
                    if app.moving && hwnd == app.overlay && app.drag_offset.is_some() {
                        app.end_move();
                        return 0;
                    }
                }
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_RBUTTONDOWN => {
            // ПКМ по оверлею завершает перетаскивание
            if let Ok(mut guard) = APP.try_lock() {
                if let Some(app) = guard.as_mut() {
                    if app.moving && hwnd == app.overlay {
                        app.end_move();
                        return 0;
                    }
                }
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_CAPTURECHANGED => {
            if let Ok(mut guard) = APP.try_lock() {
                if let Some(app) = guard.as_mut() {
                    app.drag_offset = None;
                }
            }
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

fn on_tray(hwnd: HWND, lp: LPARAM) {
    let event = loword(lp);
    if event != WM_LBUTTONUP && event != WM_RBUTTONUP && event != WM_CONTEXTMENU {
        return;
    }

    // меню строим под коротким замком; сам TrackPopupMenu — уже без него
    let menu = match APP.try_lock() {
        Ok(guard) => match guard.as_ref() {
            Some(app) => app.build_menu(),
            None => return,
        },
        Err(_) => return,
    };
    if menu == 0 {
        return;
    }

    unsafe {
        let mut pt = POINT::default();
        GetCursorPos(&mut pt);
        SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY,
            pt.x,
            pt.y,
            0,
            hwnd,
            std::ptr::null(),
        );
        PostMessageW(hwnd, WM_NULL, 0, 0);
        DestroyMenu(menu);
        if cmd > 0 {
            if let Ok(mut guard) = APP.lock() {
                if let Some(app) = guard.as_mut() {
                    app.apply(cmd as usize);
                }
            }
        }
    }
}

fn check(on: bool) -> UINT {
    if on {
        MF_CHECKED
    } else {
        0
    }
}

unsafe fn menu_item(menu: HMENU, flags: UINT, id: usize, text: &str) {
    let label = wide(text);
    AppendMenuW(menu, flags, id, label.as_ptr());
}

fn u(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// Точка внутри прямоугольника со скруглёнными углами.
fn in_round(x: f32, y: f32, left: f32, top: f32, right: f32, bottom: f32, r: f32) -> bool {
    if x < left || x > right || y < top || y > bottom {
        return false;
    }
    if r <= 0.0 {
        return true;
    }
    let cx = if x < left + r {
        left + r
    } else if x > right - r {
        right - r
    } else {
        x
    };
    let cy = if y < top + r {
        top + r
    } else if y > bottom - r {
        bottom - r
    } else {
        y
    };
    let dx = x - cx;
    let dy = y - cy;
    dx * dx + dy * dy <= r * r
}

/// Без фона текст рисуется белым, чтобы получить маску сглаживания;
/// затем красим её в цвет нужного сегмента (альфа = кроющая способность).
fn colorize(bits: *mut c_void, w: i32, h: i32, runs: &[(i32, i32, u32)]) {
    let px = bits as *mut u8;
    for y in 0..h {
        for x in 0..w {
            let i = ((y * w + x) * 4) as usize;
            unsafe {
                if *px.add(i + 3) != 0 {
                    continue;
                }
                let b = *px.add(i) as u32;
                let g = *px.add(i + 1) as u32;
                let r = *px.add(i + 2) as u32;
                let m = b.max(g).max(r);
                if m == 0 {
                    continue;
                }
                let color = runs
                    .iter()
                    .find(|(x0, x1, _)| x >= *x0 - 2 && x <= *x1 + 2)
                    .map(|(_, _, c)| *c)
                    .unwrap_or(0x00FF_FFFF);
                let cr = color & 0xFF;
                let cg = (color >> 8) & 0xFF;
                let cb = (color >> 16) & 0xFF;
                *px.add(i) = (cb * m / 255) as u8;
                *px.add(i + 1) = (cg * m / 255) as u8;
                *px.add(i + 2) = (cr * m / 255) as u8;
                *px.add(i + 3) = m as u8;
            }
        }
    }
}

/// Накладывает чёрную тень (маска) под уже нарисованный текст.
fn apply_shadow(bits: *mut c_void, mask: &[u8], w: i32, h: i32) {
    let px = bits as *mut u8;
    let n = (w * h) as usize;
    for i in 0..n {
        let s = mask[i] as u32;
        if s == 0 {
            continue;
        }
        unsafe {
            let a = *px.add(i * 4 + 3) as u32;
            let sa = s * 120 / 255;
            let na = a + sa * (255 - a) / 255;
            *px.add(i * 4 + 3) = na.min(255) as u8;
        }
    }
}

unsafe fn create_font(px: i32, weight: i32) -> HFONT {
    let face = wide("Segoe UI");
    CreateFontW(
        -px,
        0,
        0,
        0,
        weight,
        0,
        0,
        0,
        DEFAULT_CHARSET,
        0,
        0,
        ANTIALIASED_QUALITY,
        0,
        face.as_ptr(),
    )
}

// ---------------------------------------------------------------- трей / иконка

unsafe fn add_tray_icon(tray: HWND, icon: HICON) {
    let mut nid = NOTIFYICONDATAW::default();
    nid.cb_size = size_of::<NOTIFYICONDATAW>() as u32;
    nid.hwnd = tray;
    nid.u_id = TRAY_ID;
    nid.u_flags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    nid.u_callback_message = TRAY_MSG;
    nid.h_icon = icon;
    fill_wide(&mut nid.sz_tip, "SysHud — FPS / CPU / RAM");
    Shell_NotifyIconW(NIM_ADD, &nid);
}

unsafe fn remove_tray_icon(tray: HWND) {
    let mut nid = NOTIFYICONDATAW::default();
    nid.cb_size = size_of::<NOTIFYICONDATAW>() as u32;
    nid.hwnd = tray;
    nid.u_id = TRAY_ID;
    Shell_NotifyIconW(NIM_DELETE, &nid);
}

fn icon_pixel(x: i32, y: i32) -> (u8, u8, u8, u8) {
    let dx = x - 16;
    let dy = y - 16;
    if dx * dx + dy * dy > 15 * 15 {
        return (0, 0, 0, 0);
    }
    // три белые «шкалы» — узнаваемый значок статистики
    let bars = [(8, 18, 11, 24), (13, 14, 16, 24), (18, 10, 21, 24)];
    for (x0, y0, x1, y1) in bars {
        if x >= x0 && x < x1 && y >= y0 && y < y1 {
            return (255, 255, 255, 255);
        }
    }
    (124, 92, 255, 255)
}

unsafe fn make_icon() -> HICON {
    const S: i32 = 32;
    let mut bmi = BITMAPINFO::default();
    bmi.header.bi_size = size_of::<BITMAPINFOHEADER>() as u32;
    bmi.header.bi_width = S;
    bmi.header.bi_height = -S;
    bmi.header.bi_planes = 1;
    bmi.header.bi_bit_count = 32;
    bmi.header.bi_compression = BI_RGB;

    let mut bits: *mut c_void = std::ptr::null_mut();
    let color = CreateDIBSection(0, &bmi, DIB_RGB_COLORS, &mut bits, 0, 0);
    if color == 0 || bits.is_null() {
        return 0;
    }

    let px = bits as *mut u8;
    for y in 0..S {
        for x in 0..S {
            let (r, g, b, a) = icon_pixel(x, y);
            let i = ((y * S + x) * 4) as usize;
            *px.add(i) = b;
            *px.add(i + 1) = g;
            *px.add(i + 2) = r;
            *px.add(i + 3) = a;
        }
    }

    let mask_len = ((S as usize + 15) / 16) * 2 * S as usize;
    let mask_bits = vec![0u8; mask_len];
    let mask = CreateBitmap(S, S, 1, 1, mask_bits.as_ptr() as *const c_void);
    let info = ICONINFO { f_icon: 1, x_hotspot: 0, y_hotspot: 0, hbm_mask: mask, hbm_color: color };
    let icon = CreateIconIndirect(&info);

    DeleteObject(color);
    if mask != 0 {
        DeleteObject(mask);
    }
    icon
}

// ---------------------------------------------------------------- автозапуск

fn autostart_enabled() -> bool {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    Command::new("reg")
        .args(["query", RUN_KEY, "/v", "SysHud"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(0x08000000)
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn set_autostart(on: bool) {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    let exe = std::env::current_exe().unwrap_or_default();
    let mut cmd = Command::new("reg");
    if on {
        let value = format!("\"{}\"", exe.display());
        cmd.args(["add", RUN_KEY, "/v", "SysHud", "/t", "REG_SZ", "/d", &value, "/f"]);
    } else {
        cmd.args(["delete", RUN_KEY, "/v", "SysHud", "/f"]);
    }
    let _ = cmd
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(0x08000000)
        .status();
}

// ---------------------------------------------------------------- FPS

/// Тёмные системные меню (как в Windows 11): недокументированные ординалы uxtheme.
/// Если их нет — тихо пропускаем, меню просто останется светлым.
fn enable_dark_menus() {
    unsafe {
        let name = wide("uxtheme.dll");
        let lib = LoadLibraryW(name.as_ptr());
        if lib == 0 {
            return;
        }
        let set_mode: Option<unsafe extern "system" fn(i32) -> i32> =
            std::mem::transmute(GetProcAddress(lib, 135 as *const u8));
        if let Some(f) = set_mode {
            f(2); // PreferredAppMode::ForceDark
        }
        let flush: Option<unsafe extern "system" fn()> =
            std::mem::transmute(GetProcAddress(lib, 136 as *const u8));
        if let Some(f) = flush {
            f();
        }
    }
}

fn start_fps_thread() {
    std::thread::spawn(|| {
        use std::collections::VecDeque;
        // метки времени последних кадров — скользящее окно 1 секунда
        let mut stamps: VecDeque<Instant> = VecDeque::new();
        let mut last_publish = Instant::now();
        loop {
            let t0 = Instant::now();
            unsafe { DwmFlush(); }
            if t0.elapsed() < Duration::from_micros(500) {
                // страховка от холостого цикла, если DWM почему-то не ждёт кадр
                std::thread::sleep(Duration::from_millis(2));
            }
            stamps.push_back(t0);

            // удаляем кадры старше 1 секунды — остаётся только актуальное окно
            let cutoff = t0 - Duration::from_secs(1);
            while stamps.front().map(|s| *s < cutoff).unwrap_or(false) {
                stamps.pop_front();
            }

            // публикуем значение чаще, чем раз в секунду, чтобы цифра не «скакала» рывками
            if last_publish.elapsed() >= Duration::from_millis(150) {
                FPS.store(stamps.len() as u32, Ordering::Relaxed);
                last_publish = Instant::now();
            }
        }
    });
}

// ---------------------------------------------------------------- запуск

fn main() {
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    enable_dark_menus();

    let settings = Settings::load();
    let stats = sys::Stats::new();
    let icon = unsafe { make_icon() };

    *APP.lock().unwrap() = Some(App {
        settings,
        overlay: 0,
        tray: 0,
        icon,
        font_label: 0,
        font_value: 0,
        dpi: 96,
        width: 0,
        height: 0,
        stats,
        fps: 0,
        moving: false,
        drag_offset: None,
    });

    unsafe {
        let hinst = GetModuleHandleW(std::ptr::null());
        let class_name = wide("SysHudWnd");

        let mut wc = WNDCLASSEXW::default();
        wc.cb_size = size_of::<WNDCLASSEXW>() as u32;
        wc.lpfn_wnd_proc = Some(wndproc);
        wc.h_instance = hinst;
        wc.h_icon = icon;
        wc.h_icon_sm = icon;
        wc.h_cursor = LoadCursorW(0, IDC_ARROW as *const u16);
        wc.lpsz_class_name = class_name.as_ptr();
        if RegisterClassExW(&wc) == 0 {
            return;
        }

        let tray_title = wide("SysHudTray");
        let overlay_title = wide("SysHudOverlay");
        let tray = CreateWindowExW(
            0,
            class_name.as_ptr(),
            tray_title.as_ptr(),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            0,
            0,
            hinst,
            std::ptr::null_mut(),
        );
        let overlay = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class_name.as_ptr(),
            overlay_title.as_ptr(),
            WS_POPUP,
            0,
            0,
            260,
            30,
            0,
            0,
            hinst,
            std::ptr::null_mut(),
        );
        if tray == 0 || overlay == 0 {
            return;
        }

        {
            let mut guard = APP.lock().unwrap();
            let app = guard.as_mut().unwrap();
            app.tray = tray;
            app.overlay = overlay;
            app.init_gdi();
            app.relayout();
            app.apply_opacity();
            app.apply_visible();

            #[cfg(debug_assertions)]
            {
                // проверка, что меню корректно собирается
                let menu = app.build_menu();
                if menu != 0 {
                    DestroyMenu(menu);
                }
            }
        }

        add_tray_icon(tray, icon);
        // CPU/RAM — раз в 2 секунды; FPS — 5 раз в секунду (плавное обновление)
        SetTimer(tray, TIMER_STATS, 2000, std::ptr::null_mut());
        SetTimer(tray, TIMER_FPS, 200, std::ptr::null_mut());
        start_fps_thread();

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, 0, 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        remove_tray_icon(tray);
        KillTimer(tray, TIMER_STATS);
        KillTimer(tray, TIMER_FPS);
        DestroyWindow(overlay);
        DestroyWindow(tray);

        let mut guard = APP.lock().unwrap();
        if let Some(app) = guard.as_mut() {
            DeleteObject(app.font_label);
            DeleteObject(app.font_value);
            DestroyIcon(app.icon);
        }
    }
}
