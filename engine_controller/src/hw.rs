//! Hardware detection: CPU cores, RAM and GPUs.
//!
//! Detection is cached in a process-wide `OnceLock`. UI code must never call
//! [`get_blocking`] on the UI thread: call [`start_background_detect`] once at startup and
//! read [`cached`] (which returns `None` until detection has finished). Background threads
//! that need numbers immediately (engine creation) may use [`get_blocking`].
//!
//! Only the Windows implementation can see GPUs (DXGI adapter enumeration, plus
//! `nvidia-smi` for an accurate NVIDIA VRAM figure). Other platforms report CPU and RAM only.

use std::sync::OnceLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GpuVendor {
    Nvidia,
    Amd,
    Intel,
    Other,
}

impl GpuVendor {
    pub fn from_pci_id(id: u32) -> Self {
        match id {
            0x10DE => GpuVendor::Nvidia,
            0x1002 | 0x1022 => GpuVendor::Amd,
            0x8086 => GpuVendor::Intel,
            _ => GpuVendor::Other,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            GpuVendor::Nvidia => "NVIDIA",
            GpuVendor::Amd => "AMD",
            GpuVendor::Intel => "Intel",
            GpuVendor::Other => "Other",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GpuInfo {
    pub vendor: GpuVendor,
    pub name: String,
    /// Dedicated video memory in MiB when known.
    pub vram_mb: Option<u64>,
}

impl GpuInfo {
    /// A GPU with a meaningful amount of dedicated memory (not an iGPU sharing system RAM).
    pub fn is_discrete(&self) -> bool {
        self.vendor == GpuVendor::Nvidia || self.vram_mb.is_some_and(|v| v >= 2048)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HwInfo {
    pub logical_cores: usize,
    pub physical_cores: usize,
    pub total_ram_mb: u64,
    pub available_ram_mb: u64,
    pub gpus: Vec<GpuInfo>,
}

impl HwInfo {
    /// Conservative stand-in used before detection finishes (CPU count only).
    pub fn fallback() -> Self {
        let logical = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(2);
        Self {
            logical_cores: logical,
            physical_cores: logical,
            total_ram_mb: 4096,
            available_ram_mb: 2048,
            gpus: Vec::new(),
        }
    }

    pub fn has_gpu(&self) -> bool {
        !self.gpus.is_empty()
    }

    /// The GPU lc0 should prefer: discrete first, then most VRAM.
    pub fn best_gpu(&self) -> Option<&GpuInfo> {
        self.gpus
            .iter()
            .max_by_key(|g| (g.is_discrete(), g.vram_mb.unwrap_or(0)))
    }

    /// One-line summary, e.g. `CPU 8C/16T · RAM 28.0 GB (15.2 GB free) · GPU NVIDIA RTX 3060 Ti 8 GB`.
    pub fn summary_line(&self) -> String {
        let cpu = if self.physical_cores > 0 && self.physical_cores != self.logical_cores {
            format!("CPU {}C/{}T", self.physical_cores, self.logical_cores)
        } else {
            format!("CPU {} threads", self.logical_cores)
        };
        let ram = format!(
            "RAM {:.1} GB ({:.1} GB free)",
            self.total_ram_mb as f64 / 1024.0,
            self.available_ram_mb as f64 / 1024.0
        );
        let gpu = match self.best_gpu() {
            None => "No compatible GPU detected".to_string(),
            Some(g) => {
                let vram = g
                    .vram_mb
                    .filter(|v| *v > 0)
                    .map(|v| format!(" {:.0} GB", (v as f64 / 1024.0).max(0.1)))
                    .unwrap_or_default();
                let extra = if self.gpus.len() > 1 {
                    format!(" (+{} more)", self.gpus.len() - 1)
                } else {
                    String::new()
                };
                format!("GPU {}{vram}{extra}", g.name)
            }
        };
        format!("{cpu} · {ram} · {gpu}")
    }
}

/// True for software/virtual adapters that must not count as a GPU.
pub fn is_software_adapter(name: &str, vendor_id: u32) -> bool {
    let lower = name.to_ascii_lowercase();
    vendor_id == 0x1414
        || lower.contains("microsoft basic")
        || lower.contains("basic render")
        || lower.contains("warp")
        || lower.contains("remote display")
}

/// Parse `nvidia-smi --query-gpu=name,memory.total --format=csv,noheader,nounits` output.
pub fn parse_nvidia_smi(output: &str) -> Vec<(String, u64)> {
    output
        .lines()
        .filter_map(|line| {
            let (name, mem) = line.rsplit_once(',')?;
            let mem = mem.trim().parse::<u64>().ok()?;
            let name = name.trim();
            (!name.is_empty()).then(|| (name.to_string(), mem))
        })
        .collect()
}

/// Replace NVIDIA adapters' (32-bit-limited or shared) VRAM figures with `nvidia-smi` values.
pub fn merge_nvidia_smi(gpus: &mut [GpuInfo], smi: &[(String, u64)]) {
    for g in gpus.iter_mut().filter(|g| g.vendor == GpuVendor::Nvidia) {
        let hit = smi
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(&g.name))
            .or_else(|| (smi.len() == 1).then(|| &smi[0]));
        if let Some((_, mem)) = hit {
            g.vram_mb = Some(*mem);
        }
    }
}

/// Count distinct (physical id, core id) pairs in `/proc/cpuinfo` text.
pub fn parse_cpuinfo_physical_cores(text: &str) -> usize {
    let mut cores = std::collections::BTreeSet::new();
    let (mut phys, mut core) = (String::new(), String::new());
    for line in text.lines().chain(std::iter::once("")) {
        if line.trim().is_empty() {
            if !core.is_empty() {
                cores.insert((phys.clone(), core.clone()));
            }
            phys.clear();
            core.clear();
        } else if let Some((k, v)) = line.split_once(':') {
            match k.trim() {
                "physical id" => phys = v.trim().to_string(),
                "core id" => core = v.trim().to_string(),
                _ => {}
            }
        }
    }
    cores.len()
}

/// Parse `/proc/meminfo` text into (total MiB, available MiB).
pub fn parse_meminfo(text: &str) -> (u64, u64) {
    let kb = |key: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(key))
            .and_then(|r| r.trim().trim_end_matches("kB").trim().parse::<u64>().ok())
            .unwrap_or(0)
    };
    (kb("MemTotal:") / 1024, kb("MemAvailable:") / 1024)
}

static CACHE: OnceLock<HwInfo> = OnceLock::new();

/// Detection result if it has already been computed (never blocks).
pub fn cached() -> Option<&'static HwInfo> {
    CACHE.get()
}

/// Run detection on a background thread (idempotent, returns immediately).
pub fn start_background_detect() {
    if CACHE.get().is_none() {
        std::thread::spawn(|| {
            get_blocking();
        });
    }
}

/// Detect (once) and return the result. May take a second or two the first time because
/// of GPU enumeration and `nvidia-smi`; do not call from the UI thread.
pub fn get_blocking() -> &'static HwInfo {
    CACHE.get_or_init(detect)
}

/// Uncached detection.
pub fn detect() -> HwInfo {
    let mut info = HwInfo::fallback();
    imp::fill(&mut info);
    info
}

/// Currently free RAM in MiB (cheap, uncached); falls back to the detection-time figure.
pub fn available_ram_now_mb() -> u64 {
    imp::available_ram_mb().unwrap_or_else(|| get_blocking().available_ram_mb)
}

#[cfg(windows)]
mod imp {
    use super::*;
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};
    use windows::Win32::System::SystemInformation::{
        GetLogicalProcessorInformation, GlobalMemoryStatusEx, RelationProcessorCore,
        MEMORYSTATUSEX, SYSTEM_LOGICAL_PROCESSOR_INFORMATION,
    };

    pub fn available_ram_mb() -> Option<u64> {
        memory().map(|(_, a)| a)
    }

    fn memory() -> Option<(u64, u64)> {
        let mut st = MEMORYSTATUSEX {
            dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        unsafe { GlobalMemoryStatusEx(&mut st).ok()? };
        Some((
            st.ullTotalPhys / (1024 * 1024),
            st.ullAvailPhys / (1024 * 1024),
        ))
    }

    fn physical_cores() -> Option<usize> {
        let mut len = 0u32;
        unsafe {
            // First call fails with ERROR_INSUFFICIENT_BUFFER and fills `len`.
            let _ = GetLogicalProcessorInformation(None, &mut len);
        }
        let n = len as usize / std::mem::size_of::<SYSTEM_LOGICAL_PROCESSOR_INFORMATION>();
        if n == 0 {
            return None;
        }
        let mut buf = vec![SYSTEM_LOGICAL_PROCESSOR_INFORMATION::default(); n];
        unsafe { GetLogicalProcessorInformation(Some(buf.as_mut_ptr()), &mut len).ok()? };
        let cores = buf
            .iter()
            .filter(|b| b.Relationship == RelationProcessorCore)
            .count();
        (cores > 0).then_some(cores)
    }

    fn dxgi_gpus() -> Vec<GpuInfo> {
        let mut out = Vec::new();
        let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else {
            return out;
        };
        let mut i = 0;
        while let Ok(adapter) = unsafe { factory.EnumAdapters1(i) } {
            i += 1;
            let Ok(desc) = (unsafe { adapter.GetDesc1() }) else {
                continue;
            };
            let end = desc
                .Description
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(desc.Description.len());
            let name = String::from_utf16_lossy(&desc.Description[..end])
                .trim()
                .to_string();
            // DXGI_ADAPTER_FLAG_SOFTWARE == 2
            if desc.Flags & 2 != 0 || is_software_adapter(&name, desc.VendorId) {
                continue;
            }
            out.push(GpuInfo {
                vendor: GpuVendor::from_pci_id(desc.VendorId),
                name,
                vram_mb: Some(desc.DedicatedVideoMemory as u64 / (1024 * 1024)),
            });
        }
        out
    }

    fn nvidia_smi() -> Vec<(String, u64)> {
        use std::process::{Command, Stdio};
        use std::time::{Duration, Instant};
        let mut cmd = Command::new("nvidia-smi");
        crate::configure_hidden_window(&mut cmd);
        let Ok(mut child) = cmd
            .args([
                "--query-gpu=name,memory.total",
                "--format=csv,noheader,nounits",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
        else {
            return Vec::new();
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(20))
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Vec::new();
                }
            }
        }
        let mut text = String::new();
        if let Some(mut out) = child.stdout.take() {
            use std::io::Read;
            let _ = out.read_to_string(&mut text);
        }
        parse_nvidia_smi(&text)
    }

    pub fn fill(info: &mut HwInfo) {
        if let Some((t, a)) = memory() {
            info.total_ram_mb = t;
            info.available_ram_mb = a;
        }
        if let Some(p) = physical_cores() {
            info.physical_cores = p.min(info.logical_cores.max(1));
        }
        let mut gpus = dxgi_gpus();
        if gpus.iter().any(|g| g.vendor == GpuVendor::Nvidia) {
            merge_nvidia_smi(&mut gpus, &nvidia_smi());
        }
        info.gpus = gpus;
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;

    pub fn available_ram_mb() -> Option<u64> {
        let text = std::fs::read_to_string("/proc/meminfo").ok()?;
        let (_, a) = parse_meminfo(&text);
        (a > 0).then_some(a)
    }

    pub fn fill(info: &mut HwInfo) {
        if let Ok(text) = std::fs::read_to_string("/proc/meminfo") {
            let (t, a) = parse_meminfo(&text);
            if t > 0 {
                info.total_ram_mb = t;
                info.available_ram_mb = a;
            }
        }
        if let Ok(text) = std::fs::read_to_string("/proc/cpuinfo") {
            let p = parse_cpuinfo_physical_cores(&text);
            if p > 0 {
                info.physical_cores = p.min(info.logical_cores.max(1));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vendor_ids() {
        assert_eq!(GpuVendor::from_pci_id(0x10DE), GpuVendor::Nvidia);
        assert_eq!(GpuVendor::from_pci_id(0x1002), GpuVendor::Amd);
        assert_eq!(GpuVendor::from_pci_id(0x8086), GpuVendor::Intel);
        assert_eq!(GpuVendor::from_pci_id(0x1234), GpuVendor::Other);
    }

    #[test]
    fn software_adapters_are_ignored() {
        assert!(is_software_adapter("Microsoft Basic Render Driver", 0x1414));
        assert!(is_software_adapter("Whatever", 0x1414));
        assert!(!is_software_adapter("NVIDIA GeForce RTX 3060 Ti", 0x10DE));
    }

    #[test]
    fn nvidia_smi_parse_and_merge() {
        let smi = parse_nvidia_smi("NVIDIA GeForce RTX 3060 Ti, 8192\n\nbad line\n");
        assert_eq!(smi, vec![("NVIDIA GeForce RTX 3060 Ti".to_string(), 8192)]);
        let mut gpus = vec![
            GpuInfo {
                vendor: GpuVendor::Nvidia,
                name: "NVIDIA GeForce RTX 3060 Ti".into(),
                vram_mb: Some(4095),
            },
            GpuInfo {
                vendor: GpuVendor::Amd,
                name: "AMD Radeon(TM) Graphics".into(),
                vram_mb: Some(512),
            },
        ];
        merge_nvidia_smi(&mut gpus, &smi);
        assert_eq!(gpus[0].vram_mb, Some(8192));
        assert_eq!(gpus[1].vram_mb, Some(512));
    }

    #[test]
    fn summary_and_best_gpu() {
        let hw = HwInfo {
            logical_cores: 16,
            physical_cores: 8,
            total_ram_mb: 28672,
            available_ram_mb: 15360,
            gpus: vec![
                GpuInfo {
                    vendor: GpuVendor::Amd,
                    name: "AMD Radeon(TM) Graphics".into(),
                    vram_mb: Some(512),
                },
                GpuInfo {
                    vendor: GpuVendor::Nvidia,
                    name: "NVIDIA GeForce RTX 3060 Ti".into(),
                    vram_mb: Some(8192),
                },
            ],
        };
        assert_eq!(hw.best_gpu().unwrap().vendor, GpuVendor::Nvidia);
        let s = hw.summary_line();
        assert!(s.contains("CPU 8C/16T"), "{s}");
        assert!(s.contains("RAM 28.0 GB"), "{s}");
        assert!(s.contains("RTX 3060 Ti 8 GB (+1 more)"), "{s}");
        let none = HwInfo { gpus: vec![], ..hw };
        assert!(none.summary_line().contains("No compatible GPU detected"));
        assert!(!none.has_gpu());
    }

    #[test]
    fn linux_parsers() {
        let cpu = "processor : 0\nphysical id : 0\ncore id : 0\n\nprocessor : 1\nphysical id : 0\ncore id : 0\n\nprocessor : 2\nphysical id : 0\ncore id : 1\n";
        assert_eq!(parse_cpuinfo_physical_cores(cpu), 2);
        let (t, a) = parse_meminfo(
            "MemTotal:       16384000 kB\nMemFree: 1 kB\nMemAvailable:    8192000 kB\n",
        );
        assert_eq!((t, a), (16000, 8000));
    }

    #[test]
    fn detect_returns_sane_values() {
        let hw = detect();
        assert!(hw.logical_cores >= 1);
        assert!(hw.physical_cores >= 1 && hw.physical_cores <= hw.logical_cores);
    }
}
