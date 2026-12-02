// language: Rust, file: src/sys.rs, target: Windows 10/11
// CPU и физическая память без внешних крейтов.

const GIB: f64 = 1024.0 * 1024.0 * 1024.0;

pub struct Stats {
    pub cpu: u32,
    pub used_gb: f64,
    pub total_gb: f64,
    prev_idle: u64,
    prev_total: u64,
    cpu_ready: bool,
}

impl Stats {
    pub fn new() -> Self {
        let mut s = Self {
            cpu: 0,
            used_gb: 0.0,
            total_gb: 0.0,
            prev_idle: 0,
            prev_total: 0,
            cpu_ready: false,
        };
        s.sample();
        // второй замер через короткую паузу, чтобы CPU% был осмысленным сразу
        std::thread::sleep(std::time::Duration::from_millis(120));
        s.sample();
        s
    }

    pub fn sample(&mut self) {
        if let Some((idle, total)) = cpu_times() {
            if self.prev_total != 0 {
                let d_total = total.saturating_sub(self.prev_total);
                let d_idle = idle.saturating_sub(self.prev_idle);
                if d_total > 0 {
                    let busy = d_total.saturating_sub(d_idle) as f64;
                    let inst = (busy * 100.0 / d_total as f64).clamp(0.0, 100.0);
                    // сглаживание: частые замеры (5 раз в секунду) не должны «дрожать»
                    self.cpu = if self.cpu_ready {
                        (self.cpu as f64 * 0.6 + inst * 0.4).round() as u32
                    } else {
                        inst.round() as u32
                    };
                    self.cpu_ready = true;
                }
            }
            self.prev_idle = idle;
            self.prev_total = total;
        }
        if let Some((used, total)) = memory() {
            self.used_gb = used as f64 / GIB;
            self.total_gb = (total as f64 / GIB).round();
        }
    }

    /// "13.3/16 GB" — как просил пользователь: занято/всего, в гигабайтах.
    pub fn ram_text(&self) -> String {
        if self.total_gb <= 0.0 {
            return "\u{2014}".to_owned();
        }
        format!("{:.1}/{:.0} GB", self.used_gb, self.total_gb)
    }
}

#[repr(C)]
#[derive(Default)]
struct FileTime {
    low: u32,
    high: u32,
}

impl FileTime {
    fn ticks(&self) -> u64 {
        ((self.high as u64) << 32) | self.low as u64
    }
}

#[repr(C)]
#[allow(dead_code)]
struct MemoryStatusEx {
    length: u32,
    memory_load: u32,
    total_phys: u64,
    avail_phys: u64,
    total_page_file: u64,
    avail_page_file: u64,
    total_virtual: u64,
    avail_virtual: u64,
    avail_extended_virtual: u64,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetSystemTimes(idle: *mut FileTime, kernel: *mut FileTime, user: *mut FileTime) -> i32;
    fn GlobalMemoryStatusEx(status: *mut MemoryStatusEx) -> i32;
    fn GetPhysicallyInstalledSystemMemory(total_kb: *mut u64) -> i32;
}

/// (idle, total) в 100-нс тактах; kernel уже включает idle.
fn cpu_times() -> Option<(u64, u64)> {
    let mut idle = FileTime::default();
    let mut kernel = FileTime::default();
    let mut user = FileTime::default();
    let ok = unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) };
    if ok == 0 {
        return None;
    }
    Some((idle.ticks(), kernel.ticks() + user.ticks()))
}

/// (занято, всего) в байтах. «Всего» — установленная память (16, 32, ...).
fn memory() -> Option<(u64, u64)> {
    let mut m: MemoryStatusEx = unsafe { std::mem::zeroed() };
    m.length = std::mem::size_of::<MemoryStatusEx>() as u32;
    let ok = unsafe { GlobalMemoryStatusEx(&mut m) };
    if ok == 0 || m.total_phys == 0 {
        return None;
    }
    let mut installed_kb: u64 = 0;
    let total = if unsafe { GetPhysicallyInstalledSystemMemory(&mut installed_kb) } != 0 && installed_kb > 0 {
        installed_kb * 1024
    } else {
        m.total_phys
    };
    let used = m.total_phys.saturating_sub(m.avail_phys).min(total);
    Some((used, total))
}
