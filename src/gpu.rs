//! Windows GPU sampling. DXGI provides hardware identities, PDH reports counters
//! keyed by the very same LUID, and NVML augments only uniquely matched devices.
use crate::index::Index;
use std::mem::{size_of, transmute, zeroed};
use std::ptr::null;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const MIB: f64 = 1_048_576.;
const NVIDIA: u32 = 0x10de;

#[derive(Debug, Default, Clone)]
pub struct Card {
    pub id: String,
    pub name: String,
    pub vendor_id: u32,
    pub physical_count: Option<u32>,
    /// PCI bus, device and function. KMT does not provide a segment number.
    pub pci: Option<[u32; 3]>,
    pub usage: Option<f64>,
    pub used: Option<f64>,
    pub total: Option<f64>,
    pub reserved: Option<f64>,
    pub shared: Option<f64>,
    pub shared_total: Option<f64>,
    pub temp: Option<f64>,
    pub power: Option<f64>,
    pub partial: bool,
    pub pids: Index<u32, GpuPid>,
}

#[derive(Debug, Default, Clone, Copy)]
pub struct GpuPid {
    pub usage: Option<f64>,
    pub used: Option<f64>,
    pub shared: Option<f64>,
}

#[derive(Debug, PartialEq, Eq)]
struct Adapter {
    luid: u64,
    vendor: u32,
    device: u32,
    name: String,
    dedicated: usize,
    shared: usize,
    pci: Option<[u32; 3]>,
    physical_count: Option<u32>,
}

impl Adapter {
    fn linked(&self) -> bool {
        self.physical_count.is_some_and(|n| n > 1)
    }

    fn card(&self) -> Card {
        Card {
            id: format!("{:016x}", self.luid),
            name: self.name.clone(),
            vendor_id: self.vendor,
            physical_count: self.physical_count,
            pci: if self.linked() { None } else { self.pci },
            partial: self.linked(),
            total: (self.dedicated != 0).then_some(self.dedicated as f64 / MIB),
            shared_total: (self.shared != 0).then_some(self.shared as f64 / MIB),
            ..Card::default()
        }
    }
}

pub struct GpuReader {
    cards: Vec<Adapter>,
    counters: Counters,
    nvml: Option<Nvml>,
    checked: Instant,
    stale: bool,
}

impl GpuReader {
    pub fn new() -> Self {
        let scan = adapters();
        let stale = scan.is_none();
        let cards = scan.unwrap_or_default();
        Self {
            counters: Counters::new(),
            nvml: Nvml::new(&cards),
            cards,
            checked: Instant::now(),
            stale,
        }
    }

    pub fn read(&mut self) -> Vec<Card> {
        // A fresh factory is required for a fresh DXGI adapter list. No DXGI
        // objects, open KMT handles, or driver modules accumulate across scans.
        if self.checked.elapsed() >= Duration::from_secs(if self.stale { 3 } else { 20 }) {
            if let Some(next) = adapters() {
                let changed = self.cards != next;
                if changed || self.counters.unhealthy() {
                    self.counters = Counters::new();
                }
                if changed {
                    self.nvml = None;
                }
                // Recheck the driver inventory even if the DXGI list is unchanged.
                // A failing PDH counter does not require a full NVML restart.
                if let Some(nv) = &mut self.nvml {
                    nv.refresh(&next);
                    if nv.devices.is_empty() {
                        // Drop stale driver state so the next scan can reinitialize it.
                        self.nvml = None;
                    }
                } else {
                    self.nvml = Nvml::new(&next);
                }
                self.cards = next;
                self.stale = false;
            } else {
                // A failed scan is distinct from a successful zero-adapter scan.
                // Retain identity only, and retry soon without reusing old handles.
                self.nvml = None;
                self.stale = true;
            }
            self.checked = Instant::now();
        }
        let mut result: Vec<Card> = self.cards.iter().map(Adapter::card).collect();
        if self.stale {
            for card in &mut result {
                card.partial = true;
            }
            return result;
        }
        self.counters.sample(&self.cards, &mut result);
        if let Some(nvml) = self.nvml.as_mut() {
            nvml.sample(&self.cards, &mut result);
        }
        for card in &mut result {
            // Some WDDM drivers omit CUDA utilization. Missing PID data never
            // means that a thread consumed the rest of this device's capacity.
            if card.usage.is_some_and(|v| v >= 10.)
                && !card.pids.values().any(|p| p.usage.is_some_and(|v| v >= 1.))
            {
                card.partial = true;
                for pid in card.pids.values_mut() {
                    if pid.usage == Some(0.) {
                        pid.usage = None;
                    }
                }
            }
        }
        result
    }
}

// DXGI_ADAPTER_DESC1, IDXGIFactory1 and IDXGIAdapter1 from dxgi.h (Windows x64).
#[repr(C)]
struct Desc {
    label: [u16; 128],
    vendor: u32,
    device: u32,
    subsystem: u32,
    revision: u32,
    dedicated: usize,
    system: usize,
    shared: usize,
    luid: u64,
    flags: u32,
}

#[link(name = "dxgi")]
extern "system" {
    fn CreateDXGIFactory1(iid: *const u32, factory: *mut usize) -> i32;
}

unsafe fn slot(object: usize, index: usize) -> usize {
    *(*(object as *const *const usize)).add(index)
}
unsafe fn release(object: usize) {
    let call: unsafe extern "system" fn(usize) -> u32 = transmute(slot(object, 2));
    call(object);
}

fn adapters() -> Option<Vec<Adapter>> {
    // IID_IDXGIFactory1 = 770aae78-f26f-4dba-a829-253c83d1b387.
    let iid = [0x770aae78, 0x4dbaf26f, 0x3c2529a8, 0x87b3d183];
    let mut found = Vec::new();
    unsafe {
        let mut factory = 0;
        if CreateDXGIFactory1(iid.as_ptr(), &mut factory) != 0 {
            return None;
        }
        let enumerate: unsafe extern "system" fn(usize, u32, *mut usize) -> i32 =
            transmute(slot(factory, 12));
        for i in 0..64 {
            let mut adapter = 0;
            let status = enumerate(factory, i, &mut adapter);
            if status as u32 == 0x887a0002 {
                // DXGI_ERROR_NOT_FOUND
                break;
            }
            if status != 0 {
                release(factory);
                return None;
            }
            let get_desc: unsafe extern "system" fn(usize, *mut Desc) -> i32 =
                transmute(slot(adapter, 10));
            let mut d: Desc = zeroed();
            let ok = get_desc(adapter, &mut d) == 0;
            release(adapter);
            // Exclude DXGI_ADAPTER_FLAG_REMOTE and DXGI_ADAPTER_FLAG_SOFTWARE.
            if !ok {
                release(factory);
                return None;
            }
            if d.flags & 3 != 0 || d.vendor == 0x1414 {
                continue;
            }
            let (kind, pci, physical_count) = properties(d.luid);
            // A virtual monitor can borrow an Intel display name from DXGI.
            // Ignore software, indirect-display and non-render adapters by type.
            if !hardware(kind) {
                continue;
            }
            let end = d
                .label
                .iter()
                .position(|&v| v == 0)
                .unwrap_or(d.label.len());
            found.push(Adapter {
                luid: d.luid,
                vendor: d.vendor,
                device: d.device,
                name: String::from_utf16_lossy(&d.label[..end]).trim().to_owned(),
                dedicated: d.dedicated,
                shared: d.shared,
                pci,
                physical_count,
            });
        }
        release(factory);
    }
    normalize(found)
}

fn normalize(mut found: Vec<Adapter>) -> Option<Vec<Adapter>> {
    // Adapter sets are small. Stable ordering by dedicated capacity, then LUID.
    for i in 1..found.len() {
        if found[..i]
            .iter()
            .any(|a| a.luid == found[i].luid && *a != found[i])
        {
            return None;
        }
        let mut j = i;
        while j > 0
            && (found[j].dedicated, std::cmp::Reverse(found[j].luid))
                > (found[j - 1].dedicated, std::cmp::Reverse(found[j - 1].luid))
        {
            found.swap(j, j - 1);
            j -= 1;
        }
    }
    found.dedup_by_key(|a| a.luid);
    Some(found)
}

fn hardware(kind: Option<u32>) -> bool {
    const RENDER: u32 = 1;
    const SOFTWARE: u32 = 4;
    const INDIRECT: u32 = 64;
    const COMPUTE: u32 = 2048;
    kind.is_none_or(|k| k & (SOFTWARE | INDIRECT) == 0 && k & (RENDER | COMPUTE) != 0)
}

#[repr(C)]
struct Query {
    adapter: u32,
    kind: u32,
    data: *mut u32,
    size: u32,
}
#[link(name = "gdi32")]
extern "system" {
    fn D3DKMTOpenAdapterFromLuid(info: *mut [u32; 3]) -> i32;
    fn D3DKMTQueryAdapterInfo(info: *const Query) -> i32;
    fn D3DKMTCloseAdapter(handle: *const u32) -> i32;
}

fn valid_pci([bus, device, function]: [u32; 3]) -> bool {
    bus <= 255 && device < 32 && function < 8
}

fn properties(luid: u64) -> (Option<u32>, Option<[u32; 3]>, Option<u32>) {
    unsafe {
        let mut info = [luid as u32, (luid >> 32) as u32, 0];
        if D3DKMTOpenAdapterFromLuid(&mut info) != 0 {
            return (None, None, None);
        }
        let query = |kind, out: &mut [u32]| {
            D3DKMTQueryAdapterInfo(&Query {
                adapter: info[2],
                kind,
                data: out.as_mut_ptr(),
                size: std::mem::size_of_val(out) as u32,
            }) == 0
        };
        let mut flags = [0];
        let mut address = [0; 3];
        let mut physical = [0];
        // KMTQAITYPE_ADAPTERTYPE
        let kind = query(15, &mut flags).then_some(flags[0]);
        // KMTQAITYPE_PHYSICALADAPTERCOUNT. A linked adapter has one LUID
        // but multiple physical nodes. Neither node zero nor its PCI address
        // represents the whole group, so only publish the logical identity.
        let count = (query(30, &mut physical) && physical[0] != 0).then_some(physical[0]);
        let pci = (query(6, &mut address) && valid_pci(address)).then_some(address);
        D3DKMTCloseAdapter(&info[2]);
        (kind, pci, count)
    }
}

// PDH_FMT_COUNTERVALUE_ITEM_W on x64. A single aligned scratch buffer is
// reused for all counters; the UTF-16 name pointers refer into that buffer.
#[repr(C)]
struct Item {
    name: usize,
    status: u32,
    value: f64,
}

#[link(name = "pdh")]
extern "system" {
    fn PdhOpenQueryW(source: *const u16, data: usize, query: *mut usize) -> u32;
    fn PdhAddEnglishCounterW(
        query: usize,
        path: *const u16,
        data: usize,
        counter: *mut usize,
    ) -> u32;
    fn PdhCollectQueryData(query: usize) -> u32;
    fn PdhGetFormattedCounterArrayW(
        counter: usize,
        format: u32,
        bytes: *mut u32,
        count: *mut u32,
        items: *mut Item,
    ) -> u32;
    fn PdhCloseQuery(query: usize) -> u32;
}

const PATHS: [&str; 5] = [
    r"\GPU Engine(*)\Utilization Percentage",
    r"\GPU Process Memory(*)\Dedicated Usage",
    r"\GPU Process Memory(*)\Shared Usage",
    r"\GPU Adapter Memory(*)\Dedicated Usage",
    r"\GPU Adapter Memory(*)\Shared Usage",
];

struct Counters {
    query: usize,
    handles: [usize; 5],
    buffer: Vec<u64>,
    failed: u32,
    ready: Instant,
}

impl Counters {
    fn new() -> Self {
        let mut c = Self {
            query: 0,
            handles: [0; 5],
            buffer: vec![],
            failed: 0,
            ready: Instant::now(),
        };
        unsafe {
            if PdhOpenQueryW(null(), 0, &mut c.query) == 0 {
                for (i, path) in PATHS.iter().enumerate() {
                    let wide: Vec<u16> = path.encode_utf16().chain([0]).collect();
                    if PdhAddEnglishCounterW(c.query, wide.as_ptr(), 0, &mut c.handles[i]) != 0 {
                        c.handles[i] = 0;
                    }
                }
                PdhCollectQueryData(c.query);
                c.ready = Instant::now();
            } else {
                c.query = 0;
            }
        }
        c
    }

    fn unhealthy(&self) -> bool {
        self.query == 0 || self.handles.contains(&0) || self.failed >= 3
    }

    fn sample(&mut self, adapters: &[Adapter], result: &mut [Card]) {
        if self.query == 0 || unsafe { PdhCollectQueryData(self.query) } != 0 {
            self.failed = self.failed.saturating_add(1);
            for card in result {
                card.partial = true;
            }
            return;
        }
        let mut engines = Index::<(usize, u32), f64>::new();
        let mut any = false;
        for (kind, handle) in self.handles.into_iter().enumerate() {
            if kind == 0 && self.ready.elapsed() < Duration::from_millis(100) {
                continue;
            }
            let n = self.fetch(handle);
            any |= n != 0;
            let start = self.buffer.as_ptr() as usize;
            let end = start + self.buffer.len() * 8;
            for i in 0..n {
                // fetch() verified the item array fits inside the allocated area.
                let item = unsafe { &*self.buffer.as_ptr().cast::<Item>().add(i) };
                if item.status > 1
                    || !item.value.is_finite()
                    || item.value < 0.
                    || item.name < start
                    || item.name >= end
                    || item.name % 2 != 0
                {
                    continue;
                }
                let units = unsafe {
                    std::slice::from_raw_parts(
                        item.name as *const u16,
                        ((end - item.name) / 2).min(192),
                    )
                };
                let mut ascii = [0u8; 192];
                let mut len = 0;
                for &ch in units {
                    if ch == 0 || ch > 127 {
                        break;
                    }
                    ascii[len] = ch as u8;
                    len += 1;
                }
                let Ok(name) = std::str::from_utf8(&ascii[..len]) else {
                    continue;
                };
                let Some((luid, pid, engine)) = instance(name) else {
                    continue;
                };
                let Some(idx) = adapters.iter().position(|a| a.luid == luid && !a.linked()) else {
                    continue;
                };
                let card = &mut result[idx];
                let v = item.value;
                match (kind, pid, engine) {
                    (0, Some(pid), Some(engine)) => {
                        let process = card.pids.ensure(pid);
                        process.usage = Some(process.usage.unwrap_or(0.).max(v).min(100.));
                        *engines.ensure((idx, engine)) += v;
                    }
                    (1, Some(pid), None) => card.pids.ensure(pid).used = Some(v / MIB),
                    (2, Some(pid), None) => card.pids.ensure(pid).shared = Some(v / MIB),
                    (3, None, None) => card.used = Some(v / MIB),
                    (4, None, None) => card.shared = Some(v / MIB),
                    _ => (),
                }
            }
        }
        self.failed = if any {
            0
        } else {
            self.failed.saturating_add(1)
        };
        // Concurrent engines run independently. Use the busiest engine's sum
        // across PIDs, never the sum of separate engine percentages.
        for ((idx, _), value) in engines {
            result[idx].usage = Some(result[idx].usage.unwrap_or(0.).max(value).min(100.));
        }
        for card in result {
            card.partial =
                self.handles[..3].contains(&0) || !card.pids.values().any(|p| p.usage.is_some());
        }
    }

    fn fetch(&mut self, handle: usize) -> usize {
        if handle == 0 {
            return 0;
        }
        for _ in 0..3 {
            let mut bytes = (self.buffer.len() * 8) as u32;
            let mut n = 0;
            let ptr = if bytes == 0 {
                std::ptr::null_mut()
            } else {
                self.buffer.as_mut_ptr().cast()
            };
            let status =
                unsafe { PdhGetFormattedCounterArrayW(handle, 0x200, &mut bytes, &mut n, ptr) };
            if status == 0 && n as usize <= self.buffer.len() * 8 / size_of::<Item>() {
                return n as usize;
            }
            if status != 0x800007d2 || bytes == 0 || bytes > 16 * 1024 * 1024 {
                return 0;
            }
            self.buffer.resize((bytes as usize).div_ceil(8) + 128, 0);
        }
        0
    }
}

impl Drop for Counters {
    fn drop(&mut self) {
        if self.query != 0 {
            unsafe {
                PdhCloseQuery(self.query);
            }
        }
    }
}

// pid_123_luid_0x00000000_0x00012345_phys_0[_eng_0_engtype_3D]
fn instance(name: &str) -> Option<(u64, Option<u32>, Option<u32>)> {
    let (pid, s) = if let Some(rest) = name.strip_prefix("pid_") {
        let (pid, rest) = rest.split_once('_')?;
        let id = pid.parse().ok()?;
        if id == 0 {
            return None;
        }
        (Some(id), rest)
    } else {
        (None, name)
    };
    let (h, rest) = s.strip_prefix("luid_0x")?.split_once("_0x")?;
    let (l, tail) = rest.split_once("_phys_")?;
    let luid =
        (u32::from_str_radix(h, 16).ok()? as u64) << 32 | u32::from_str_radix(l, 16).ok()? as u64;
    let engine = if tail == "0" {
        None
    } else {
        let (engine, _) = tail.strip_prefix("0_eng_")?.split_once("_engtype_")?;
        Some(engine.parse().ok()?)
    };
    Some((luid, pid, engine))
}

// Optional NVIDIA driver API. Use the system driver directory exclusively.
#[link(name = "kernel32")]
extern "system" {
    fn LoadLibraryExW(name: *const u16, file: usize, flags: u32) -> usize;
    fn GetProcAddress(module: usize, name: *const u8) -> usize;
    fn FreeLibrary(module: usize) -> i32;
}

#[repr(C)]
#[derive(Default, Copy, Clone)]
struct ComputeRate {
    pid: u32,
    timestamp: u64,
    sm: u32,
    memory: u32,
    encoder: u32,
    decoder: u32,
}

// nvmlPciInfo_t as returned by nvmlDeviceGetPciInfo_v3.
#[repr(C)]
#[derive(Default)]
struct PciInfo {
    legacy: [u8; 16],
    domain: u32,
    bus: u32,
    device: u32,
    device_id: u32,
    subsystem: u32,
    bus_id: [u8; 32],
}

impl PciInfo {
    fn address(&self) -> Option<[u32; 3]> {
        // The function is only available in the full domain:bus:device.function
        // string. Verify all numeric fields before using that string as a key.
        let end = self.bus_id.iter().position(|&b| b == 0)?;
        let id = std::str::from_utf8(&self.bus_id[..end]).ok()?;
        let (domain, tail) = id.split_once(':')?;
        let (bus, tail) = tail.split_once(':')?;
        let (device, function) = tail.split_once('.')?;
        let hex = |s: &str| u32::from_str_radix(s, 16).ok();
        let pci = [hex(bus)?, hex(device)?, hex(function)?];
        (hex(domain)? == self.domain
            && pci[0] == self.bus
            && pci[1] == self.device
            && valid_pci(pci))
        .then_some(pci)
    }
}

#[derive(Clone, Copy)]
struct DriverCard {
    handle: usize,
    pci: [u32; 3],
    device_id: u32,
}

fn binding(card: &Adapter, cards: &[Adapter], drivers: &[DriverCard]) -> Option<usize> {
    let pci = card.pci?;
    if card.linked()
        || card.vendor != NVIDIA
        || !valid_pci(pci)
        || cards.iter().filter(|a| a.pci == Some(pci)).count() != 1
    {
        return None;
    }
    // KMT omits the PCI segment. Refuse duplicate BDF tuples even when the
    // NVML records are in different domains, and reject aliased driver handles.
    let mut matches = drivers.iter().filter(|d| d.pci == pci);
    let driver = matches.next()?;
    if matches.next().is_some()
        || driver.handle == 0
        || drivers.iter().filter(|d| d.handle == driver.handle).count() != 1
        || driver.device_id & 0xffff != card.vendor
        || driver.device_id >> 16 != card.device
    {
        return None;
    }
    Some(driver.handle)
}

struct Device {
    luid: u64,
    handle: usize,
    since: u64,
    compute: bool,
}
struct Nvml {
    module: usize,
    initialized: bool,
    devices: Vec<Device>,
}

// Each call site states the exact ABI and signature exported by nvml.dll.
// Optional exports can be missing on older drivers.
macro_rules! api {
    ($module:expr, $name:ident ($($t:ty),*)) => {{
        let address = GetProcAddress($module, concat!(stringify!($name), "\0").as_ptr());
        if address == 0 { None } else {
            Some(transmute::<usize, unsafe extern "C" fn($($t),*) -> i32>(address))
        }
    }};
}

impl Nvml {
    fn new(cards: &[Adapter]) -> Option<Self> {
        if std::env::args_os().any(|arg| arg == "--lite") {
            return None;
        }
        if !cards
            .iter()
            .any(|a| a.vendor == NVIDIA && !a.linked() && a.pci.is_some())
        {
            return None;
        }
        unsafe {
            let wide: Vec<u16> = "nvml.dll\0".encode_utf16().collect();
            let module = LoadLibraryExW(wide.as_ptr(), 0, 0x800);
            if module == 0 {
                return None;
            }
            let mut nv = Self {
                module,
                initialized: false,
                devices: vec![],
            };
            if api!(module, nvmlInit_v2())?() != 0 {
                return None;
            }
            nv.initialized = true;
            nv.refresh(cards);
            (!nv.devices.is_empty()).then_some(nv)
        }
    }

    fn inventory(&self) -> Option<Vec<DriverCard>> {
        unsafe {
            let m = self.module;
            let mut count = 0;
            if api!(m, nvmlDeviceGetCount_v2(*mut u32))?(&mut count) != 0 || count > 64 {
                return None;
            }
            let by_index = api!(m, nvmlDeviceGetHandleByIndex_v2(u32, *mut usize))?;
            let get_pci = api!(m, nvmlDeviceGetPciInfo_v3(usize, *mut PciInfo))?;
            let mut drivers = Vec::with_capacity(count as usize);
            for index in 0..count {
                let mut handle = 0;
                let mut info = PciInfo::default();
                if by_index(index, &mut handle) != 0
                    || handle == 0
                    || get_pci(handle, &mut info) != 0
                {
                    // An incomplete inventory cannot establish BDF uniqueness.
                    return None;
                }
                drivers.push(DriverCard {
                    handle,
                    pci: info.address()?,
                    device_id: info.device_id,
                });
            }
            Some(drivers)
        }
    }

    fn refresh(&mut self, cards: &[Adapter]) {
        let old = std::mem::take(&mut self.devices);
        let Some(drivers) = self.inventory() else {
            return;
        };
        for card in cards {
            let Some(handle) = binding(card, cards, &drivers) else {
                continue;
            };
            let same = old
                .iter()
                .find(|d| d.luid == card.luid && d.handle == handle);
            self.devices.push(Device {
                luid: card.luid,
                handle,
                since: same.map_or(0, |d| d.since),
                compute: same.is_none_or(|d| d.compute),
            });
        }
    }

    fn sample(&mut self, adapters: &[Adapter], cards: &mut [Card]) {
        let m = self.module;
        for device in &mut self.devices {
            let Some(index) = adapters.iter().position(|a| a.luid == device.luid) else {
                continue;
            };
            let card = &mut cards[index];
            let h = device.handle;
            unsafe {
                let mut rate = [0u32; 2]; // GPU, memory controller
                let mut mem = [0u64; 3]; // total, free, used
                let mut value = 0;
                if let Some(get) = api!(m, nvmlDeviceGetUtilizationRates(usize, *mut u32)) {
                    if get(h, rate.as_mut_ptr()) == 0 && rate[0] <= 100 {
                        card.usage = Some(rate[0] as f64);
                    }
                }
                // NVML v1 includes firmware/driver reservations in "used".
                // v2 splits these out, as in nvidia-smi's FB Memory table.
                let mut v2 = [0u64; 5];
                v2[0] = (2u64 << 24) | size_of::<[u64; 5]>() as u64;
                if api!(m, nvmlDeviceGetMemoryInfo_v2(usize, *mut u64))
                    .is_some_and(|get| get(h, v2.as_mut_ptr()) == 0)
                    && v2[1] > 0
                    && v2[2] <= v2[1]
                    && v2[4] <= v2[1] - v2[2]
                {
                    card.total = Some(v2[1] as f64 / MIB);
                    card.reserved = Some(v2[2] as f64 / MIB);
                    card.used = Some(v2[4] as f64 / MIB);
                } else if let Some(get) = api!(m, nvmlDeviceGetMemoryInfo(usize, *mut u64)) {
                    if get(h, mem.as_mut_ptr()) == 0 && mem[0] > 0 && mem[2] <= mem[0] {
                        card.used = Some(mem[2] as f64 / MIB);
                        card.total = Some(mem[0] as f64 / MIB);
                    }
                }
                if let Some(get) = api!(m, nvmlDeviceGetTemperature(usize, u32, *mut u32)) {
                    if get(h, 0, &mut value) == 0 && value < 200 {
                        card.temp = Some(value as f64);
                    }
                }
                if let Some(get) = api!(m, nvmlDeviceGetPowerUsage(usize, *mut u32)) {
                    if get(h, &mut value) == 0 {
                        card.power = Some(value as f64 / 1000.);
                    }
                }
                if device.compute {
                    let Some(get) = api!(
                        m,
                        nvmlDeviceGetProcessUtilization(usize, *mut ComputeRate, *mut u32, u64)
                    ) else {
                        device.compute = false;
                        continue;
                    };
                    let now = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_micros() as u64;
                    let since = device.since.max(now.saturating_sub(2_000_000));
                    let mut samples = [ComputeRate::default(); 256];
                    let mut n = samples.len() as u32;
                    let status = get(h, samples.as_mut_ptr(), &mut n, since);
                    if status == 3 || status == 4 {
                        device.compute = false;
                    }
                    if status != 0 || n as usize > samples.len() {
                        continue;
                    }
                    let mut latest = Index::<u32, (u64, u32)>::new();
                    for s in &samples[..n as usize] {
                        if s.timestamp <= since
                            || s.timestamp > now + 1_000_000
                            || s.pid == 0
                            || s.sm > 100
                        {
                            continue;
                        }
                        device.since = device.since.max(s.timestamp);
                        let entry = latest.ensure(s.pid);
                        if s.timestamp > entry.0 {
                            *entry = (s.timestamp, s.sm);
                        }
                    }
                    for (pid, (_, rate)) in latest {
                        let p = card.pids.ensure(pid);
                        p.usage = Some(p.usage.unwrap_or(0.).max(rate as f64));
                    }
                }
            }
        }
    }
}

impl Drop for Nvml {
    fn drop(&mut self) {
        unsafe {
            if self.initialized {
                if let Some(stop) = api!(self.module, nvmlShutdown()) {
                    stop();
                }
            }
            FreeLibrary(self.module);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_x64_layouts() {
        assert_eq!(size_of::<Desc>(), 312);
        assert_eq!(size_of::<Query>(), 24);
        assert_eq!(size_of::<Item>(), 24);
        assert_eq!(size_of::<ComputeRate>(), 32);
        assert_eq!(size_of::<PciInfo>(), 68);
    }

    fn adapter(n: u32) -> Adapter {
        Adapter {
            luid: 0xa00000000 + n as u64,
            vendor: NVIDIA,
            device: 0x1234,
            name: "Same model".into(),
            dedicated: 8192 << 20,
            shared: 4096 << 20,
            pci: Some([n, 4, 0]),
            physical_count: Some(1),
        }
    }

    fn driver(n: u32) -> DriverCard {
        DriverCard {
            handle: n as usize + 100,
            pci: [n, 4, 0],
            device_id: 0x12340000 | NVIDIA,
        }
    }

    #[test]
    fn zero_one_two_and_four_identical_models_are_order_independent() {
        for n in [0, 1, 2, 4] {
            let mut cards: Vec<_> = (0..n).rev().map(adapter).collect();
            let mut drivers: Vec<_> = (0..n).map(driver).collect();
            let expected = (0..n).map(adapter).collect::<Vec<_>>();
            // Both the DXGI and driver orders may change after a re-scan.
            for _ in 0..n.max(1) {
                for card in &cards {
                    let key = card.pci.unwrap()[0];
                    assert_eq!(binding(card, &cards, &drivers), Some(driver(key).handle));
                }
                if n > 0 {
                    cards.rotate_left(1);
                    drivers.reverse();
                }
            }
            assert_eq!(normalize(cards).unwrap(), expected);
        }
    }

    #[test]
    fn missing_addresses_and_conflicts_never_fall_back_to_ordinals() {
        let mut cards = [adapter(1), adapter(2)];
        let drivers = [driver(1), driver(2)];
        cards[0].pci = None;
        assert_eq!(binding(&cards[0], &cards[..1], &drivers[..1]), None);
        assert_eq!(binding(&cards[0], &cards, &drivers), None);
        assert_eq!(binding(&cards[1], &cards, &drivers), Some(102));
        cards[0].pci = cards[1].pci;
        for card in &cards {
            assert_eq!(binding(card, &cards, &drivers), None);
        }
        cards[0] = adapter(1);
        let mut conflicts = drivers;
        conflicts[0].pci = conflicts[1].pci;
        for card in &cards {
            assert_eq!(binding(card, &cards, &conflicts), None);
        }
        conflicts = drivers;
        conflicts[0].handle = conflicts[1].handle;
        for card in &cards {
            assert_eq!(binding(card, &cards, &conflicts), None);
        }
        cards[0].vendor = 0x8086;
        cards[1].device = 0x5000;
        for card in &cards {
            assert_eq!(binding(card, &cards, &drivers), None);
        }
    }

    #[test]
    fn pci_function_and_conflicting_driver_fields() {
        let mut info = PciInfo {
            domain: 1,
            bus: 10,
            device: 31,
            ..Default::default()
        };
        let id = b"00000001:0a:1f.7";
        info.bus_id[..id.len()].copy_from_slice(id);
        assert_eq!(info.address(), Some([10, 31, 7]));
        info.bus = 11;
        assert_eq!(info.address(), None);
        info.bus = 10;
        info.bus_id[id.len() - 1] = b'8';
        assert_eq!(info.address(), None);
        assert!(!valid_pci([256, 0, 0]));
        assert!(!valid_pci([0, 32, 0]));
        assert!(!valid_pci([u32::MAX, 65535, 65535]));
    }

    #[test]
    fn conflicting_logical_ids_are_rejected_and_linked_groups_are_not_split() {
        let mut linked = adapter(1);
        linked.physical_count = Some(2);
        let card = linked.card();
        assert_eq!(card.id, "0000000a00000001");
        assert_eq!(card.vendor_id, NVIDIA);
        assert_eq!(card.physical_count, Some(2));
        assert_eq!(card.pci, None);
        assert!(card.partial && card.usage.is_none() && card.pids.is_empty());
        assert_eq!(
            binding(&linked, std::slice::from_ref(&linked), &[driver(1)]),
            None
        );
        assert_eq!(normalize(vec![adapter(1), adapter(1)]).unwrap().len(), 1);
        assert!(normalize(vec![adapter(1), linked]).is_none());
        let mut replacement = adapter(2);
        replacement.luid = adapter(1).luid;
        assert!(normalize(vec![adapter(1), replacement]).is_none());
    }

    #[test]
    fn adapter_pid_and_engine_instances() {
        assert_eq!(
            instance("luid_0x00000000_0x0001ac36_phys_0"),
            Some((0x1ac36, None, None))
        );
        assert_eq!(
            instance("pid_123_luid_0x00000001_0x0001ac36_phys_0"),
            Some((0x10001ac36, Some(123), None))
        );
        assert_eq!(
            instance("pid_123_luid_0xffffffff_0x00012b17_phys_0_eng_14_engtype_3D"),
            Some((0xffffffff00012b17, Some(123), Some(14)))
        );
    }

    #[test]
    fn ambiguous_or_bad_instances_are_ignored() {
        for bad in [
            "",
            "_Total",
            "pid_0_luid_0x0_0x1_phys_0",
            "pid_42_luid_0x0_0x1_phys_1",
            "pid_42_luid_0x0_0x1_phys_0_eng_1",
            "luid_0x0_0xabc_phys_0#2",
            "pid_7_luid_0x0_0x100000000_phys_0",
        ] {
            assert!(instance(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn indirect_monitors_are_not_multiple_igpus() {
        assert!(hardware(Some(9003)));
        assert!(hardware(Some(787)));
        assert!(hardware(None)); // DXGI alone when KMT is not available.
        assert!(!hardware(Some(834)));
        assert!(!hardware(Some(5)));
    }
}
