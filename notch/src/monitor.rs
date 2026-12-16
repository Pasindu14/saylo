//! System monitor: CPU, RAM and GPU load, sampled once a second on a worker thread.
//!
//! Sources, all without admin rights and without loading any vendor library:
//! - CPU load, clock and temperature: PDH counters, the same ones Task Manager reads.
//! - RAM: GlobalMemoryStatusEx.
//! - GPU load and VRAM: PDH "GPU Engine" / "GPU Adapter Memory" counters for the biggest adapter
//!   (load = busiest engine, like Task Manager). They come from the kernel's scheduler and memory
//!   manager, so reading them doesn't wake a sleeping laptop GPU.
//! - GPU temperature: D3DKMT adapter perf data (what Task Manager shows), only while the page is open.
//!   (NVIDIA's NVML was tried first: it pulled ~23 MB of driver libraries that never unloaded.)
//!
//! History keeps recording in the background (~1.5 ms of CPU a second); the UI thread is only
//! woken while the page is visible.

use std::collections::{HashMap, VecDeque};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use windows::Wdk::Graphics::Direct3D::{
    D3DKMT_ADAPTER_PERFDATA, D3DKMT_CLOSEADAPTER, D3DKMT_OPENADAPTERFROMLUID, D3DKMT_QUERYADAPTERINFO, D3DKMTCloseAdapter,
    D3DKMTOpenAdapterFromLuid, D3DKMTQueryAdapterInfo, KMTQAITYPE_ADAPTERPERFDATA,
};
use windows::Win32::Foundation::{HWND, LPARAM, LUID, WPARAM};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIFactory1};
use windows::Win32::System::Performance::*;
use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows_core::{PCWSTR, w};

pub const HISTORY: usize = 60;
const TICK: Duration = Duration::from_millis(1000);
const GB: f32 = 1024.0 * 1024.0 * 1024.0;
/// Doubles, and no clamping at 100 (utility goes past 100 when the CPU boosts; we clamp later).
const FMT: PDH_FMT = PDH_FMT(PDH_FMT_DOUBLE.0 | 0x8000);

#[derive(Clone, Default, Debug)]
pub struct Stats {
    /// Loads are 0..1.
    pub cpu: Option<f32>,
    pub cpu_ghz: Option<f32>,
    pub cpu_temp: Option<f32>,
    pub ram: f32,
    pub ram_used_gb: f32,
    pub ram_total_gb: f32,
    pub gpu: Option<f32>,
    pub gpu_temp: Option<f32>,
    /// (used, total) in GB.
    pub vram: Option<(f32, f32)>,
    /// Oldest first, at most HISTORY samples, one per second.
    pub hist_cpu: Vec<f32>,
    pub hist_ram: Vec<f32>,
    pub hist_gpu: Vec<f32>,
}

pub struct Monitor {
    latest: Arc<Mutex<Option<Stats>>>,
    visible: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::Thread>,
}

impl Monitor {
    /// Starts sampling. `msg` is posted to `hwnd` after each sample while the page is visible.
    pub fn start(hwnd: HWND, msg: u32) -> Self {
        let latest = Arc::new(Mutex::new(None));
        let visible = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));
        let ctx = Ctx { latest: latest.clone(), visible: visible.clone(), stop: stop.clone(), hwnd: hwnd.0 as isize, msg };
        let spawned = std::thread::Builder::new().name("monitor".into()).spawn(move || worker(ctx));
        let thread = match spawned {
            Ok(h) => Some(h.thread().clone()),
            Err(e) => {
                crate::log::error(&format!("monitor thread: {e}"));
                None
            }
        };
        Self { latest, visible, stop, thread }
    }

    pub fn latest(&self) -> Option<Stats> {
        self.latest.lock().ok().and_then(|g| g.clone())
    }

    /// While visible, samples also read GPU details and wake the UI thread.
    /// Opening the page samples straight away, so details don't wait for the next tick.
    pub fn set_visible(&self, on: bool) {
        self.visible.store(on, Ordering::Relaxed);
        if let (true, Some(t)) = (on, &self.thread) {
            t.unpark();
        }
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = &self.thread {
            t.unpark();
        }
    }
}

struct Ctx {
    latest: Arc<Mutex<Option<Stats>>>,
    visible: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    hwnd: isize,
    msg: u32,
}

fn worker(Ctx { latest, visible, stop, hwnd, msg }: Ctx) {
    let mut pdh = Pdh::open();
    let base_mhz = base_mhz();
    let gpu = Gpu::find();
    let mut hist = [VecDeque::new(), VecDeque::new(), VecDeque::new()];

    while !stop.load(Ordering::Relaxed) {
        let show = visible.load(Ordering::Relaxed);
        let mut s = Stats::default();

        let t0 = std::time::Instant::now();
        if let Some(p) = pdh.as_mut()
            && p.collect()
        {
            s.cpu = p.value(p.utility).map(|v| (v / 100.0).clamp(0.0, 1.0) as f32);
            s.cpu_ghz = p.value(p.perf).zip(base_mhz).map(|(perf, mhz)| (perf / 100.0 * mhz as f64 / 1000.0) as f32);
            if let Some(g) = &gpu {
                s.gpu = Some(gpu_load(&p.array(p.gpu), &g.luid_name));
            }
            // Details nobody is looking at aren't worth formatting.
            if show {
                s.cpu_temp = p.array(p.thermal).iter().map(|(_, k)| *k as f32 - 273.15).filter(|c| *c > 0.0).reduce(f32::max);
                if let Some(g) = &gpu {
                    let used: f64 = p.array(p.vram).iter().filter(|(n, _)| n.to_ascii_lowercase().contains(&g.luid_name)).map(|(_, v)| v).sum();
                    s.vram = Some((used as f32 / GB, g.vram_gb));
                }
            }
            crate::log::debug(|| format!("monitor: sample {:?}", t0.elapsed()));
        }
        if show {
            s.gpu_temp = gpu.as_ref().and_then(Gpu::temperature);
        }

        let mut mem = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
        if unsafe { GlobalMemoryStatusEx(&mut mem) }.is_ok() && mem.ullTotalPhys > 0 {
            s.ram_total_gb = mem.ullTotalPhys as f32 / GB;
            s.ram_used_gb = (mem.ullTotalPhys - mem.ullAvailPhys) as f32 / GB;
            s.ram = s.ram_used_gb / s.ram_total_gb;
        }

        for (h, v) in hist.iter_mut().zip([s.cpu.unwrap_or(0.0), s.ram, s.gpu.unwrap_or(0.0)]) {
            if h.len() == HISTORY {
                h.pop_front();
            }
            h.push_back(v);
        }
        [s.hist_cpu, s.hist_ram, s.hist_gpu] = hist.clone().map(Vec::from);

        if let Ok(mut g) = latest.lock() {
            *g = Some(s);
        }
        if show {
            unsafe {
                let _ = PostMessageW(Some(HWND(hwnd as *mut _)), msg, WPARAM(0), LPARAM(0));
            }
        }
        // Parked rather than slept so opening the page (or stopping) wakes it early.
        std::thread::park_timeout(TICK);
    }
}

/// GPU load (0..1) for one adapter, from "GPU Engine" instances named like
/// `pid_10452_luid_0x00000000_0x0001232D_phys_0_eng_0_engtype_3D`.
/// Each engine's load is summed over processes; the adapter's load is its busiest engine.
fn gpu_load(items: &[(String, f64)], luid: &str) -> f32 {
    let mut engines: HashMap<&str, f64> = HashMap::new();
    for (name, v) in items {
        if !name.to_ascii_lowercase().contains(luid) {
            continue;
        }
        let Some(at) = name.find("_phys_") else { continue };
        let engine = name[at..].split("_engtype").next().unwrap_or("");
        *engines.entry(engine).or_default() += v;
    }
    let busiest = engines.values().copied().fold(0.0, f64::max);
    (busiest / 100.0).clamp(0.0, 1.0) as f32
}

struct Pdh {
    query: PDH_HQUERY,
    utility: PDH_HCOUNTER,
    perf: PDH_HCOUNTER,
    thermal: PDH_HCOUNTER,
    gpu: PDH_HCOUNTER,
    vram: PDH_HCOUNTER,
}

impl Pdh {
    fn open() -> Option<Self> {
        unsafe {
            let mut query = PDH_HQUERY::default();
            if PdhOpenQueryW(PCWSTR::null(), 0, &mut query) != 0 {
                return None;
            }
            // A counter missing on this machine (no thermal zone on many desktops) just stays null.
            let add = |path: PCWSTR| {
                let mut c = PDH_HCOUNTER::default();
                if PdhAddEnglishCounterW(query, path, 0, &mut c) != 0 {
                    crate::log::debug(|| format!("pdh counter unavailable: {}", path.display()));
                }
                c
            };
            let p = Pdh {
                query,
                utility: add(w!("\\Processor Information(_Total)\\% Processor Utility")),
                perf: add(w!("\\Processor Information(_Total)\\% Processor Performance")),
                thermal: add(w!("\\Thermal Zone Information(*)\\Temperature")),
                gpu: add(w!("\\GPU Engine(*)\\Utilization Percentage")),
                vram: add(w!("\\GPU Adapter Memory(*)\\Dedicated Usage")),
            };
            // Rate counters need two collections before they have a value.
            PdhCollectQueryData(p.query);
            Some(p)
        }
    }
    fn collect(&mut self) -> bool {
        unsafe { PdhCollectQueryData(self.query) == 0 }
    }

    fn value(&self, c: PDH_HCOUNTER) -> Option<f64> {
        if c.is_invalid() {
            return None;
        }
        let mut v = PDH_FMT_COUNTERVALUE::default();
        let ok = unsafe { PdhGetFormattedCounterValue(c, FMT, None, &mut v) } == 0;
        (ok && v.CStatus <= 1).then(|| unsafe { v.Anonymous.doubleValue })
    }

    fn array(&self, c: PDH_HCOUNTER) -> Vec<(String, f64)> {
        if c.is_invalid() {
            return Vec::new();
        }
        unsafe {
            let (mut bytes, mut count) = (0u32, 0u32);
            let fmt = FMT;
            if PdhGetFormattedCounterArrayW(c, fmt, &mut bytes, &mut count, None) != PDH_MORE_DATA {
                return Vec::new();
            }
            // Items are followed by their name strings in the same buffer; u64s keep it aligned.
            let mut buf = vec![0u64; (bytes as usize).div_ceil(8)];
            let items = buf.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W;
            if PdhGetFormattedCounterArrayW(c, fmt, &mut bytes, &mut count, Some(items)) != 0 {
                return Vec::new();
            }
            std::slice::from_raw_parts(items, count as usize)
                .iter()
                .filter(|i| i.FmtValue.CStatus <= 1)
                .map(|i| (i.szName.to_string().unwrap_or_default(), i.FmtValue.Anonymous.doubleValue))
                .collect()
        }
    }
}

impl Drop for Pdh {
    fn drop(&mut self) {
        unsafe {
            PdhCloseQuery(self.query);
        }
    }
}

/// Rated CPU clock; "% Processor Performance" is relative to it.
fn base_mhz() -> Option<u32> {
    let (mut mhz, mut size) = (0u32, size_of::<u32>() as u32);
    let r = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!("HARDWARE\\DESCRIPTION\\System\\CentralProcessor\\0"),
            w!("~MHz"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut mhz as *mut u32 as *mut c_void),
            Some(&mut size),
        )
    };
    (r.is_ok() && mhz > 0).then_some(mhz)
}

/// The adapter with the most dedicated memory: the discrete GPU on a hybrid laptop.
struct Gpu {
    /// As it appears in PDH instance names: `luid_0x{high:08x}_0x{low:08x}`, lower case.
    luid_name: String,
    vram_gb: f32,
    /// D3DKMT handle for temperature, if the driver allows it.
    kmt: Option<u32>,
}

impl Gpu {
    fn find() -> Option<Self> {
        let (luid, vram) = unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
            let mut best: Option<(LUID, usize)> = None;
            for i in 0.. {
                let Ok(adapter) = factory.EnumAdapters1(i) else { break };
                let Ok(d) = adapter.GetDesc1() else { continue };
                if d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
                    continue;
                }
                if best.is_none_or(|(_, mem)| d.DedicatedVideoMemory > mem) {
                    best = Some((d.AdapterLuid, d.DedicatedVideoMemory));
                }
            }
            best?
        };
        let mut open = D3DKMT_OPENADAPTERFROMLUID { AdapterLuid: luid, hAdapter: 0 };
        let kmt = unsafe { D3DKMTOpenAdapterFromLuid(&mut open) }.is_ok().then_some(open.hAdapter);
        Some(Self { luid_name: format!("luid_0x{:08x}_0x{:08x}", luid.HighPart as u32, luid.LowPart), vram_gb: vram as f32 / GB, kmt })
    }

    /// Core temperature in °C. Drivers report 0 when they have no reading (e.g. the GPU is asleep).
    fn temperature(&self) -> Option<f32> {
        let mut perf = D3DKMT_ADAPTER_PERFDATA::default();
        let mut q = D3DKMT_QUERYADAPTERINFO {
            hAdapter: self.kmt?,
            Type: KMTQAITYPE_ADAPTERPERFDATA,
            pPrivateDriverData: &mut perf as *mut _ as *mut c_void,
            PrivateDriverDataSize: size_of::<D3DKMT_ADAPTER_PERFDATA>() as u32,
        };
        let ok = unsafe { D3DKMTQueryAdapterInfo(&mut q) }.is_ok();
        // Deci-degrees Celsius.
        (ok && perf.Temperature > 0).then(|| perf.Temperature as f32 / 10.0)
    }
}

impl Drop for Gpu {
    fn drop(&mut self) {
        if let Some(h) = self.kmt {
            unsafe {
                let _ = D3DKMTCloseAdapter(&D3DKMT_CLOSEADAPTER { hAdapter: h });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gpu_load_is_the_busiest_engine_of_one_adapter() {
        let luid = "luid_0x00000000_0x0001232d";
        let items = vec![
            ("pid_1_luid_0x00000000_0x0001232D_phys_0_eng_0_engtype_3D".to_string(), 20.0),
            ("pid_2_luid_0x00000000_0x0001232D_phys_0_eng_0_engtype_3D".to_string(), 15.0),
            ("pid_2_luid_0x00000000_0x0001232D_phys_0_eng_5_engtype_VideoDecode".to_string(), 30.0),
            // Another adapter (the iGPU) is ignored.
            ("pid_3_luid_0x00000000_0x0000AAAA_phys_0_eng_0_engtype_3D".to_string(), 90.0),
        ];
        assert!((gpu_load(&items, luid) - 0.35).abs() < 1e-6);
        assert_eq!(gpu_load(&[], luid), 0.0);
    }
}
