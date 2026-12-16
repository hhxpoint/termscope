//! GPU inventory and live counters (DXGI + Windows PDH).
//!
//! Design (modelled after System Informer / Windows Task Manager):
//! - **Adapters** come from DXGI (`IDXGIFactory1::EnumAdapters1`), which gives
//!   the 64-bit dedicated/shared memory sizes, vendor/device IDs and the
//!   adapter LUID used to join PDH instances.
//! - **Live utilization** comes from the `GPU Engine` PDH counter set
//!   (`\GPU Engine(*)\Utilization Percentage`). Instance names encode
//!   `pid_<pid>_luid_0x<high>_0x<low>_phys_<n>_eng_<n>_engtype_<type>`.
//! - **Memory** comes from `GPU Adapter Memory` (per adapter) and
//!   `GPU Process Memory` (per process) counter sets.
//!
//! Everything degrades gracefully: if DXGI or the GPU counter sets are missing
//! (VMs, remote sessions, older Windows), the adapter list is empty and the
//! rest of TermScope keeps working. No vendor-specific SDK is required, so
//! NVIDIA, AMD, Intel and hybrid-GPU laptops are handled uniformly.

use std::collections::{HashMap, HashSet};

use termscope_core::{GpuEngineInfo, GpuInfo};
use windows::core::PCWSTR;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE};
use windows::Win32::System::Performance::{
    PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW,
    PdhOpenQueryW, PDH_FMT, PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY,
    PDH_MORE_DATA,
};

const COUNTER_GPU_ENGINE_UTIL: &str = r"\GPU Engine(*)\Utilization Percentage";
const COUNTER_GPU_ADAPTER_DEDICATED: &str = r"\GPU Adapter Memory(*)\Dedicated Usage";
const COUNTER_GPU_ADAPTER_SHARED: &str = r"\GPU Adapter Memory(*)\Shared Usage";
const COUNTER_GPU_ADAPTER_COMMITTED: &str = r"\GPU Adapter Memory(*)\Total Committed";
const COUNTER_GPU_PROCESS_DEDICATED: &str = r"\GPU Process Memory(*)\Dedicated Usage";
const COUNTER_GPU_PROCESS_SHARED: &str = r"\GPU Process Memory(*)\Shared Usage";

/// `PDH_FMT_NOCAP100`: do not clamp percentage counters at 100.
const PDH_FMT_NOCAP100: u32 = 0x0000_8000;

/// Accumulated engine utilization per adapter LUID and `(phys, engine id)`.
type EngineAccum = HashMap<String, HashMap<(u32, u32), (String, f32)>>;

/// GPU accounting for one process (joined into [`ProcessInfo`] by PID).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ProcessGpuUsage {
    /// Sum of engine utilization percentages, capped at 100.
    pub percent: f32,
    pub dedicated_bytes: u64,
    pub shared_bytes: u64,
}

/// One sampling pass of all GPU counters.
#[derive(Debug, Default)]
pub struct GpuSample {
    pub adapters: Vec<GpuInfo>,
    pub processes: HashMap<u32, ProcessGpuUsage>,
}

#[derive(Debug, Clone)]
struct AdapterStatic {
    name: String,
    vendor: String,
    vendor_id: u32,
    device_id: u32,
    luid: String,
    dedicated_video_memory_bytes: u64,
    shared_system_memory_bytes: u64,
    dedicated_system_memory_bytes: u64,
}

struct PdhQuery(PDH_HQUERY);

impl Drop for PdhQuery {
    fn drop(&mut self) {
        // SAFETY: the handle came from a successful PdhOpenQueryW and is closed exactly once here.
        unsafe {
            let _ = PdhCloseQuery(self.0);
        }
    }
}

struct PdhCounters {
    engine_util: Option<PDH_HCOUNTER>,
    adapter_dedicated: Option<PDH_HCOUNTER>,
    adapter_shared: Option<PDH_HCOUNTER>,
    adapter_committed: Option<PDH_HCOUNTER>,
    process_dedicated: Option<PDH_HCOUNTER>,
    process_shared: Option<PDH_HCOUNTER>,
}

/// Owns DXGI adapter inventory and an open PDH query for GPU counters.
pub struct GpuMonitor {
    adapters: Vec<AdapterStatic>,
    /// LUIDs of software adapters (e.g. Microsoft Basic Render Driver / WARP).
    /// DXGI lists them with `DXGI_ADAPTER_FLAG_SOFTWARE`; PDH still reports
    /// counters for them, so they are excluded from per-process totals.
    software_luids: HashSet<String>,
    query: Option<PdhQuery>,
    counters: Option<PdhCounters>,
}

impl GpuMonitor {
    pub fn new() -> Self {
        let (adapters, software_luids) = enumerate_adapters();
        let (query, counters) = if adapters.is_empty() {
            (None, None)
        } else {
            open_pdh().unwrap_or((None, None))
        };
        Self {
            adapters,
            software_luids,
            query,
            counters,
        }
    }

    /// Primes rate-based PDH counters. Call once before the first [`Self::sample`].
    pub fn warmup(&mut self) {
        if let Some(query) = &self.query {
            // SAFETY: `query.0` is an open PDH query owned by `self`.
            unsafe {
                let _ = PdhCollectQueryData(query.0);
            }
        }
    }

    pub fn sample(&mut self) -> GpuSample {
        let mut processes: HashMap<u32, ProcessGpuUsage> = HashMap::new();
        // luid -> ((phys, engine id) -> (display label, summed utilization))
        let mut raw_engines: EngineAccum = HashMap::new();
        // luid -> (dedicated, shared, committed)
        let mut adapter_memory: HashMap<String, (u64, u64, u64)> = HashMap::new();
        // luid -> (dedicated, shared) summed over process counters; used as a
        // fallback for adapters whose `GPU Adapter Memory` counters read zero
        // (seen on hybrid laptops with idle discrete GPUs).
        let mut process_memory_by_luid: HashMap<String, (u64, u64)> = HashMap::new();
        // Every LUID observed in any PDH GPU counter set this pass.
        let mut observed_luids: HashSet<String> = HashSet::new();

        if let (Some(query), Some(counters)) = (&self.query, &self.counters) {
            // SAFETY: `query.0` is an open PDH query owned by `self`.
            let status = unsafe { PdhCollectQueryData(query.0) };
            if status == 0 {
                if let Some(counter) = counters.engine_util {
                    for (name, value) in read_double_array(counter, util_format()) {
                        let Some(instance) = parse_engine_instance(&name) else {
                            continue;
                        };
                        if self.software_luids.contains(&instance.luid) {
                            continue;
                        }
                        observed_luids.insert(instance.luid.clone());
                        if value <= 0.0 {
                            continue;
                        }
                        let process = processes.entry(instance.pid).or_default();
                        process.percent += value as f32;
                        raw_engines
                            .entry(instance.luid)
                            .or_default()
                            .entry((instance.phys, instance.engine_id))
                            .or_insert_with(|| (pretty_engine_type(&instance.engine_type), 0.0))
                            .1 += value as f32;
                    }
                }
                if let Some(counter) = counters.adapter_dedicated {
                    for (name, value) in read_double_array(counter, PDH_FMT_DOUBLE) {
                        if let Some(luid) = parse_adapter_memory_instance(&name) {
                            if self.software_luids.contains(&luid) {
                                continue;
                            }
                            observed_luids.insert(luid.clone());
                            adapter_memory.entry(luid).or_default().0 = bytes(value);
                        }
                    }
                }
                if let Some(counter) = counters.adapter_shared {
                    for (name, value) in read_double_array(counter, PDH_FMT_DOUBLE) {
                        if let Some(luid) = parse_adapter_memory_instance(&name) {
                            if self.software_luids.contains(&luid) {
                                continue;
                            }
                            observed_luids.insert(luid.clone());
                            adapter_memory.entry(luid).or_default().1 = bytes(value);
                        }
                    }
                }
                if let Some(counter) = counters.adapter_committed {
                    for (name, value) in read_double_array(counter, PDH_FMT_DOUBLE) {
                        if let Some(luid) = parse_adapter_memory_instance(&name) {
                            if self.software_luids.contains(&luid) {
                                continue;
                            }
                            observed_luids.insert(luid.clone());
                            adapter_memory.entry(luid).or_default().2 = bytes(value);
                        }
                    }
                }
                if let Some(counter) = counters.process_dedicated {
                    for (name, value) in read_double_array(counter, PDH_FMT_DOUBLE) {
                        if let Some(instance) = parse_process_memory_instance(&name) {
                            if self.software_luids.contains(&instance.luid) {
                                continue;
                            }
                            observed_luids.insert(instance.luid.clone());
                            let amount = bytes(value);
                            processes.entry(instance.pid).or_default().dedicated_bytes += amount;
                            process_memory_by_luid.entry(instance.luid).or_default().0 += amount;
                        }
                    }
                }
                if let Some(counter) = counters.process_shared {
                    for (name, value) in read_double_array(counter, PDH_FMT_DOUBLE) {
                        if let Some(instance) = parse_process_memory_instance(&name) {
                            if self.software_luids.contains(&instance.luid) {
                                continue;
                            }
                            observed_luids.insert(instance.luid.clone());
                            let amount = bytes(value);
                            processes.entry(instance.pid).or_default().shared_bytes += amount;
                            process_memory_by_luid.entry(instance.luid).or_default().1 += amount;
                        }
                    }
                }
            }
        }

        for usage in processes.values_mut() {
            usage.percent = usage.percent.clamp(0.0, 100.0);
        }

        // Some environments (indirect-display drivers, virtual monitors) make
        // DXGI enumerate extra adapters that never appear in PDH counters.
        // When PDH has data for at least one DXGI adapter, only keep adapters
        // that PDH actually reports; otherwise fall back to de-duplicating
        // identical DXGI adapters by (vendor, device, memory, name).
        let any_observed = self
            .adapters
            .iter()
            .any(|adapter| observed_luids.contains(&adapter.luid));
        let selected: Vec<&AdapterStatic> = if any_observed {
            self.adapters
                .iter()
                .filter(|adapter| observed_luids.contains(&adapter.luid))
                .collect()
        } else {
            let mut seen: Vec<(&str, u32, u32, u64, &str)> = Vec::new();
            let mut unique = Vec::new();
            for adapter in &self.adapters {
                let key = (
                    adapter.vendor.as_str(),
                    adapter.vendor_id,
                    adapter.device_id,
                    adapter.dedicated_video_memory_bytes,
                    adapter.name.as_str(),
                );
                if !seen.contains(&key) {
                    seen.push(key);
                    unique.push(adapter);
                }
            }
            unique
        };

        let mut adapters = Vec::with_capacity(selected.len());
        for (display_index, adapter) in selected.into_iter().enumerate() {
            // Aggregate engine instances by engine type (sum, capped at 100).
            let mut by_type: HashMap<String, f32> = HashMap::new();
            if let Some(map) = raw_engines.get(&adapter.luid) {
                for (label, value) in map.values() {
                    *by_type.entry(label.clone()).or_insert(0.0) += value.clamp(0.0, 100.0);
                }
            }
            let mut engines: Vec<GpuEngineInfo> = by_type
                .into_iter()
                .map(|(name, value)| GpuEngineInfo {
                    name,
                    utilization_percent: value.clamp(0.0, 100.0),
                })
                .collect();
            engines.sort_by(|a, b| {
                b.utilization_percent
                    .total_cmp(&a.utilization_percent)
                    .then_with(|| a.name.cmp(&b.name))
            });
            // Task Manager semantics: overall GPU utilization = busiest engine.
            let utilization_percent = engines
                .first()
                .map(|engine| engine.utilization_percent)
                .unwrap_or(0.0);
            let (counter_dedicated, counter_shared, committed) = adapter_memory
                .get(&adapter.luid)
                .copied()
                .unwrap_or((0, 0, 0));
            let (process_dedicated, process_shared) = process_memory_by_luid
                .get(&adapter.luid)
                .copied()
                .unwrap_or((0, 0));
            adapters.push(GpuInfo {
                index: display_index as u32,
                name: adapter.name.clone(),
                vendor: adapter.vendor.clone(),
                vendor_id: adapter.vendor_id,
                device_id: adapter.device_id,
                luid: adapter.luid.clone(),
                dedicated_video_memory_bytes: adapter.dedicated_video_memory_bytes,
                shared_system_memory_bytes: adapter.shared_system_memory_bytes,
                dedicated_system_memory_bytes: adapter.dedicated_system_memory_bytes,
                utilization_percent,
                // Prefer the adapter counter; fall back to summed process
                // counters only when the adapter counter reports zero (seen
                // for idle discrete GPUs on hybrid laptops).
                dedicated_used_bytes: if counter_dedicated > 0 {
                    counter_dedicated
                } else {
                    process_dedicated
                },
                shared_used_bytes: if counter_shared > 0 {
                    counter_shared
                } else {
                    process_shared
                },
                total_committed_bytes: committed,
                engines,
            });
        }

        GpuSample { adapters, processes }
    }
}

impl Default for GpuMonitor {
    fn default() -> Self {
        Self::new()
    }
}

fn util_format() -> PDH_FMT {
    PDH_FMT(PDH_FMT_DOUBLE.0 | PDH_FMT_NOCAP100)
}

fn bytes(value: f64) -> u64 {
    if value.is_finite() && value > 0.0 {
        value as u64
    } else {
        0
    }
}

fn to_wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn wide_to_string(wide: &[u16]) -> String {
    let end = wide.iter().position(|&unit| unit == 0).unwrap_or(wide.len());
    String::from_utf16_lossy(&wide[..end]).trim().to_string()
}

fn enumerate_adapters() -> (Vec<AdapterStatic>, HashSet<String>) {
    // SAFETY: CreateDXGIFactory1 has no pointer preconditions; it returns an owned COM interface.
    let factory: IDXGIFactory1 = match unsafe { CreateDXGIFactory1() } {
        Ok(factory) => factory,
        Err(_) => return (Vec::new(), HashSet::new()),
    };
    let mut adapters = Vec::new();
    let mut software_luids = HashSet::new();
    let mut dxgi_index = 0u32;
    loop {
        // SAFETY: `factory` is a valid COM interface; EnumAdapters1 returns an owned interface
        // or DXGI_ERROR_NOT_FOUND once the index is past the last adapter.
        let adapter = match unsafe { factory.EnumAdapters1(dxgi_index) } {
            Ok(adapter) => adapter,
            Err(_) => break,
        };
        dxgi_index += 1;
        // SAFETY: `adapter` is a valid COM interface.
        let desc = match unsafe { adapter.GetDesc1() } {
            Ok(desc) => desc,
            Err(_) => continue,
        };
        let high = desc.AdapterLuid.HighPart as u32;
        let low = desc.AdapterLuid.LowPart;
        let luid = luid_key(high, low);
        let is_software = (desc.Flags & (DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32)) != 0;
        if is_software {
            software_luids.insert(luid);
            continue;
        }
        let name = wide_to_string(&desc.Description);
        if name.is_empty() {
            continue;
        }
        adapters.push(AdapterStatic {
            name,
            vendor: vendor_label(desc.VendorId).to_string(),
            vendor_id: desc.VendorId,
            device_id: desc.DeviceId,
            luid,
            dedicated_video_memory_bytes: desc.DedicatedVideoMemory as u64,
            shared_system_memory_bytes: desc.SharedSystemMemory as u64,
            dedicated_system_memory_bytes: desc.DedicatedSystemMemory as u64,
        });
    }
    (adapters, software_luids)
}

fn open_pdh() -> Option<(Option<PdhQuery>, Option<PdhCounters>)> {
    let mut query = PDH_HQUERY::default();
    // SAFETY: PdhOpenQueryW writes an owned query handle into the live local `query`.
    let status = unsafe { PdhOpenQueryW(PCWSTR::null(), 0, &mut query) };
    if status != 0 {
        return None;
    }
    let query = PdhQuery(query);
    let add = |path: &str| -> Option<PDH_HCOUNTER> {
        let wide = to_wide(path);
        let mut counter = PDH_HCOUNTER::default();
        // SAFETY: `query.0` is an open query handle and the path is a live null-terminated UTF-16 string.
        let status = unsafe {
            PdhAddEnglishCounterW(
                query.0,
                PCWSTR::from_raw(wide.as_ptr()),
                0,
                &mut counter,
            )
        };
        (status == 0).then_some(counter)
    };
    let counters = PdhCounters {
        engine_util: add(COUNTER_GPU_ENGINE_UTIL),
        adapter_dedicated: add(COUNTER_GPU_ADAPTER_DEDICATED),
        adapter_shared: add(COUNTER_GPU_ADAPTER_SHARED),
        adapter_committed: add(COUNTER_GPU_ADAPTER_COMMITTED),
        process_dedicated: add(COUNTER_GPU_PROCESS_DEDICATED),
        process_shared: add(COUNTER_GPU_PROCESS_SHARED),
    };
    let any = counters.engine_util.is_some()
        || counters.adapter_dedicated.is_some()
        || counters.process_dedicated.is_some();
    if !any {
        return None;
    }
    Some((Some(query), Some(counters)))
}

/// Reads all instances of a wildcard PDH counter as `(instance name, value)`.
/// Uses the documented two-call sizing pattern and skips instances whose
/// status is invalid (e.g. processes that exited mid-sample).
fn read_double_array(counter: PDH_HCOUNTER, format: PDH_FMT) -> Vec<(String, f64)> {
    let mut size = 0u32;
    let mut count = 0u32;
    // SAFETY: `counter` belongs to an open query; a null buffer asks PDH for the required size.
    let status = unsafe {
        PdhGetFormattedCounterArrayW(counter, format, &mut size, &mut count, None)
    };
    if status != PDH_MORE_DATA || size == 0 {
        return Vec::new();
    }
    // Back with u64 for 8-byte alignment as required by PDH_FMT_COUNTERVALUE_ITEM_W.
    let mut buffer: Vec<u64> = vec![0; (size as usize).div_ceil(8)];
    let ptr = buffer.as_mut_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>();
    // SAFETY: `buffer` is sized from the first call and suitably aligned; PDH fills it with `count` items.
    let status = unsafe {
        PdhGetFormattedCounterArrayW(counter, format, &mut size, &mut count, Some(ptr))
    };
    if status != 0 || count == 0 {
        return Vec::new();
    }
    // SAFETY: PDH initialized `count` items at `ptr` inside the buffer that outlives this slice.
    let items = unsafe { std::slice::from_raw_parts(ptr, count as usize) };
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        if item.FmtValue.CStatus != 0 || item.szName.is_null() {
            continue;
        }
        // SAFETY: format was requested with PDH_FMT_DOUBLE, so doubleValue is the active union field.
        let value = unsafe { item.FmtValue.Anonymous.doubleValue };
        out.push((pwstr_to_string(item.szName), value));
    }
    out
}

fn pwstr_to_string(pointer: windows::core::PWSTR) -> String {
    let raw = pointer.0;
    let mut len = 0usize;
    while len < 512 {
        // SAFETY: PDH instance names are null-terminated; scanning is bounded to 512 code units.
        let current = unsafe { raw.add(len) };
        // SAFETY: `current` points inside the null-terminated PDH instance name.
        let unit = unsafe { current.read() };
        if unit == 0 {
            break;
        }
        len += 1;
    }
    // SAFETY: the first `len` code units were just validated as readable within the PDH buffer.
    let units = unsafe { std::slice::from_raw_parts(raw, len) };
    String::from_utf16_lossy(units)
}

/// Canonical LUID key matching PDH instance names (`luid_0x<high>_0x<low>`).
pub(crate) fn luid_key(high: u32, low: u32) -> String {
    format!("luid_0x{high:08X}_0x{low:08X}")
}

fn parse_hex(token: &str) -> Option<u32> {
    let digits = token.strip_prefix("0x").or_else(|| token.strip_prefix("0X"))?;
    u32::from_str_radix(digits, 16).ok()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct EngineInstance {
    pub pid: u32,
    pub luid: String,
    pub phys: u32,
    pub engine_id: u32,
    pub engine_type: String,
}

/// Parses `pid_<pid>_luid_0x<high>_0x<low>_phys_<n>_eng_<n>_engtype_<type>`.
pub(crate) fn parse_engine_instance(name: &str) -> Option<EngineInstance> {
    let tokens: Vec<&str> = name.split('_').collect();
    if tokens.len() < 10
        || tokens[0] != "pid"
        || tokens[2] != "luid"
        || tokens[5] != "phys"
        || tokens[7] != "eng"
        || tokens[9] != "engtype"
    {
        return None;
    }
    Some(EngineInstance {
        pid: tokens[1].parse().ok()?,
        luid: luid_key(parse_hex(tokens[3])?, parse_hex(tokens[4])?),
        phys: tokens[6].parse().ok()?,
        engine_id: tokens[8].parse().ok()?,
        engine_type: tokens[10..].join("_"),
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProcessMemoryInstance {
    pub pid: u32,
    pub luid: String,
}

/// Parses `pid_<pid>_luid_0x<high>_0x<low>_phys_<n>...`.
pub(crate) fn parse_process_memory_instance(name: &str) -> Option<ProcessMemoryInstance> {
    let tokens: Vec<&str> = name.split('_').collect();
    if tokens.len() < 5 || tokens[0] != "pid" || tokens[2] != "luid" {
        return None;
    }
    Some(ProcessMemoryInstance {
        pid: tokens[1].parse().ok()?,
        luid: luid_key(parse_hex(tokens[3])?, parse_hex(tokens[4])?),
    })
}

/// Parses `luid_0x<high>_0x<low>_phys_<n>...` (adapter-level memory counters).
pub(crate) fn parse_adapter_memory_instance(name: &str) -> Option<String> {
    let tokens: Vec<&str> = name.split('_').collect();
    if tokens.len() < 3 || tokens[0] != "luid" {
        return None;
    }
    Some(luid_key(parse_hex(tokens[1])?, parse_hex(tokens[2])?))
}

pub(crate) fn vendor_label(vendor_id: u32) -> &'static str {
    match vendor_id {
        0x10DE => "NVIDIA",
        0x1002 | 0x1022 => "AMD",
        0x8086 => "Intel",
        0x1414 => "Microsoft",
        _ => "Other",
    }
}

pub(crate) fn pretty_engine_type(raw: &str) -> String {
    match raw {
        "" => "Other".to_string(),
        "3D" => "3D".to_string(),
        "Copy" => "Copy".to_string(),
        "VideoDecode" => "Video Decode".to_string(),
        "VideoEncode" => "Video Encode".to_string(),
        "VideoProcessing" => "Video Processing".to_string(),
        "LegacyOverlay" => "Legacy Overlay".to_string(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_engine_instances() {
        let parsed = parse_engine_instance(
            "pid_12220_luid_0x00000000_0x0000C85A_phys_0_eng_5_engtype_Copy",
        )
        .expect("valid instance");
        assert_eq!(parsed.pid, 12220);
        assert_eq!(parsed.luid, "luid_0x00000000_0x0000C85A");
        assert_eq!((parsed.phys, parsed.engine_id), (0, 5));
        assert_eq!(parsed.engine_type, "Copy");

        let empty_type =
            parse_engine_instance("pid_4_luid_0x00000000_0x00014E99_phys_0_eng_11_engtype_")
                .expect("empty engine type is still a valid instance");
        assert_eq!(empty_type.engine_type, "");
        assert_eq!(empty_type.pid, 4);

        let multi = parse_engine_instance(
            "pid_7_luid_0x00000001_0x0000ABCD_phys_1_eng_0_engtype_VideoDecode",
        )
        .expect("valid instance");
        assert_eq!(multi.luid, "luid_0x00000001_0x0000ABCD");
        assert_eq!(multi.engine_type, "VideoDecode");
    }

    #[test]
    fn rejects_non_matching_or_malformed_instances() {
        assert!(parse_engine_instance("_Total").is_none());
        assert!(parse_engine_instance("gpu adapter memory").is_none());
        assert!(parse_engine_instance("pid_x_luid_0x0_0x0_phys_0_eng_0_engtype_3D").is_none());
        assert!(parse_engine_instance("pid_1_luid_zz_0x0_phys_0_eng_0_engtype_3D").is_none());
        assert!(parse_engine_instance("pid_1_luid_0x0_0x0_phys_0_eng_0").is_none());
        assert!(parse_engine_instance("pid_1_luid_0x0_0x0_phys_0_eng_x_engtype_3D").is_none());
    }

    #[test]
    fn parses_process_and_adapter_memory_instances() {
        let proc_mem =
            parse_process_memory_instance("pid_1116_luid_0x00000000_0x0000D3EC_phys_0")
                .expect("valid process memory instance");
        assert_eq!(proc_mem.pid, 1116);
        assert_eq!(proc_mem.luid, "luid_0x00000000_0x0000D3EC");
        assert!(parse_process_memory_instance("luid_0x00000000_0x0000D3EC_phys_0").is_none());

        assert_eq!(
            parse_adapter_memory_instance("luid_0x00000000_0x00014E99_phys_0"),
            Some("luid_0x00000000_0x00014E99".to_string())
        );
        assert_eq!(parse_adapter_memory_instance("pid_1_luid_0x0_0x0_phys_0"), None);
        assert_eq!(parse_adapter_memory_instance("garbage"), None);
    }

    #[test]
    fn labels_are_normalised() {
        assert_eq!(vendor_label(0x10DE), "NVIDIA");
        assert_eq!(vendor_label(0x1002), "AMD");
        assert_eq!(vendor_label(0x8086), "Intel");
        assert_eq!(vendor_label(0x1414), "Microsoft");
        assert_eq!(vendor_label(0x1234), "Other");
        assert_eq!(pretty_engine_type("3D"), "3D");
        assert_eq!(pretty_engine_type("VideoDecode"), "Video Decode");
        assert_eq!(pretty_engine_type("Copy"), "Copy");
        assert_eq!(pretty_engine_type(""), "Other");
        assert_eq!(pretty_engine_type("Custom"), "Custom");
    }

    #[test]
    fn luid_key_matches_pdh_spelling() {
        assert_eq!(luid_key(0, 0x14E99), "luid_0x00000000_0x00014E99");
        assert_eq!(luid_key(1, 0xABCD), "luid_0x00000001_0x0000ABCD");
    }

    #[test]
    fn live_sample_is_consistent_when_gpu_is_available() {
        let mut monitor = GpuMonitor::new();
        monitor.warmup();
        std::thread::sleep(std::time::Duration::from_millis(300));
        let sample = monitor.sample();
        for adapter in &sample.adapters {
            assert!(!adapter.name.is_empty());
            assert!(adapter.utilization_percent >= 0.0 && adapter.utilization_percent <= 100.0);
            for engine in &adapter.engines {
                assert!(engine.utilization_percent >= 0.0 && engine.utilization_percent <= 100.0);
            }
            assert!(adapter.dedicated_used_bytes <= adapter.dedicated_video_memory_bytes * 2);
        }
        for usage in sample.processes.values() {
            assert!(usage.percent >= 0.0 && usage.percent <= 100.0);
        }
    }
}
