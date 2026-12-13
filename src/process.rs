//! Windows x64 process accounting. Snapshot only the process tree and open
//! handles for this desktop's monitored branch, never for unrelated entries.
use crate::index::Index;
use crate::provider::{HOSTS, PRIMARY, TAG, TOOL_HOSTS};
use std::collections::VecDeque;
use std::mem::size_of;
use std::time::Instant;

const MIB: f64 = 1_048_576.;
const TICKS_PER_SEC: f64 = 10_000_000.;
const EPOCH: u64 = 116_444_736_000_000_000;
use crate::provider::Roots;

pub struct System {
    pub cpu: Option<f64>,
    pub cpu_name: String,
    pub cores: u32,
    pub ram: Option<f64>,
    pub ram_total: Option<f64>,
    pub processes: Vec<Proc>,
}

pub struct Proc {
    pub pid: u32,
    pub parent: u32,
    pub born: u64,
    pub name: String,
    pub owner: Option<String>,
    pub tag: Option<String>,
    pub cpu: Option<f64>,
    pub ram: f64,
    pub io: Option<f64>,
}

struct Tick {
    born: u64, // raw 100 ns FILETIME, not the rounded timestamp exposed to the UI
    cpu: u64,
    io: Option<u64>,
    stamp: Instant,
    tag: Option<String>,
    checked: bool,
}

struct Entry {
    pid: u32,
    parent: u32,
    name: String,
}

pub struct Meter {
    cores: u32,
    cpu_name: String,
    desktop: Option<u32>,
    tags: bool,
    previous: Index<u32, Tick>,
    last: Option<(u64, u64)>,
}

impl Meter {
    pub fn new() -> Self {
        Self {
            cores: unsafe { GetActiveProcessorCount(0xffff) }.max(1),
            cpu_name: cpu_name(),
            desktop: desktop(std::process::id()),
            tags: std::env::var_os("PULSE_DISABLE_TAGS").as_deref() != Some("1".as_ref()),
            previous: Index::new(),
            last: None,
        }
    }

    pub fn read(&mut self, roots: &Roots) -> System {
        let (mut idle, mut kernel, mut user) = (0, 0, 0);
        let cpu = if unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } != 0 {
            let total = kernel + user;
            self.last
                .replace((idle, total))
                .and_then(|(last_idle, last_total)| {
                    let span = total.checked_sub(last_total)?;
                    let wait = idle.checked_sub(last_idle)?;
                    (span > 0).then(|| 100. * span.saturating_sub(wait) as f64 / span as f64)
                })
        } else {
            None
        };
        let mut ram = MemoryStatus::default();
        ram.size = size_of::<MemoryStatus>() as u32;
        let ok = unsafe { GlobalMemoryStatusEx(&mut ram) } != 0;
        System {
            cpu,
            cpu_name: self.cpu_name.clone(),
            cores: self.cores,
            ram: ok.then(|| ram.total.saturating_sub(ram.available) as f64 / MIB),
            ram_total: ok.then(|| ram.total as f64 / MIB),
            processes: self.processes(roots),
        }
    }

    fn processes(&mut self, roots: &Roots) -> Vec<Proc> {
        // A PID created after this point may have replaced a process listed
        // in the snapshot. Pick it up on the next pass with its actual parent.
        let mut now = 0;
        unsafe { GetSystemTimeAsFileTime(&mut now) };
        let (Some(entries), Some(session)) = (snapshot(), self.desktop) else {
            return Vec::new();
        };
        let mut ticks = Index::<u32, Tick>::new();
        let mut result = Vec::with_capacity(self.previous.len());
        let mut pending = VecDeque::new();
        let own_pid = std::process::id();
        // First traverse primary hosts and their descendants, then independent
        // helpers, then exact survivors whose original parent is gone.
        for pass in 0..3 {
            for (i, e) in entries.iter().enumerate() {
                let start = match pass {
                    0 => e.name.eq_ignore_ascii_case(PRIMARY),
                    1 => HOSTS.iter().any(|name| e.name.eq_ignore_ascii_case(name)),
                    _ => self.previous.contains_key(&e.pid),
                };
                if start {
                    pending.push_back((i, None::<usize>));
                }
            }
            while let Some((i, parent_index)) = pending.pop_front() {
                let e = &entries[i];
                let pid = e.pid;
                if pid == own_pid || ticks.contains_key(&pid) || desktop(pid) != Some(session) {
                    continue;
                }
                let Some(handle) = Handle::open(pid, 0x1000) else {
                    continue;
                };
                let Some((born, cpu)) = times(&handle) else {
                    continue;
                };
                if born > now {
                    continue;
                }
                let previous = self.previous.get(&pid).filter(|old| old.born == born);
                if pass == 2 && parent_index.is_none() && previous.is_none() {
                    continue; // unrelated process has reused the PID of a survivor
                }
                if previous.is_none() && parent_index.is_none() && !same_user(&handle) {
                    continue;
                }
                let parent = parent_index.and_then(|_| ticks.get(&e.parent));
                if parent.is_some_and(|p| p.born > born) {
                    continue;
                }
                let mut memory = ProcessMemory::default();
                let len = size_of::<ProcessMemory>() as u32;
                memory.size = len;
                if unsafe { K32GetProcessMemoryInfo(handle.0, &mut memory, len) } == 0 {
                    continue;
                }
                let mut counts = [0u64; 6];
                let io = (unsafe { GetProcessIoCounters(handle.0, &mut counts) } != 0)
                    .then(|| counts[3].saturating_add(counts[4]));
                let stamp = Instant::now();
                let mut tag = parent
                    .and_then(|p| p.tag.clone())
                    .or_else(|| previous.and_then(|p| p.tag.clone()));
                let mut checked = previous.is_some_and(|p| p.checked);
                if self.tags
                    && tag.is_none()
                    && !checked
                    && !roots.is_empty()
                    && parent_index.is_some_and(|j| entries[j].name.eq_ignore_ascii_case(PRIMARY))
                    && TOOL_HOSTS.iter().any(|n| e.name.eq_ignore_ascii_case(n))
                {
                    // The parent was already sampled in this desktop's tree.
                    tag = thread_tag(e, born, roots);
                    checked = tag.is_some() || now.saturating_sub(born) >= 100_000_000;
                }
                let tick = Tick {
                    born,
                    stamp,
                    cpu,
                    io,
                    tag,
                    checked,
                };
                let (cpu, io) = rates(previous, &tick, self.cores);
                let tag = tick
                    .tag
                    .as_ref()
                    .filter(|id| roots.contains_key(*id))
                    .cloned();
                result.push(Proc {
                    pid,
                    parent: e.parent,
                    born: born.saturating_sub(EPOCH) / 10_000,
                    name: e.name.clone(),
                    owner: tag.as_ref().and_then(|id| roots.get(id)).cloned(),
                    tag,
                    cpu,
                    ram: memory.working_set as f64 / MIB,
                    io,
                });
                ticks.insert(pid, tick);
                for (j, child) in entries.iter().enumerate() {
                    if child.parent == pid {
                        pending.push_back((j, Some(i)));
                    }
                }
            }
        }
        self.previous = ticks;
        result
    }
}

fn rates(old: Option<&Tick>, new: &Tick, cores: u32) -> (Option<f64>, Option<f64>) {
    let Some(old) = old.filter(|t| t.born == new.born) else {
        return (None, None);
    };
    let elapsed = new.stamp.saturating_duration_since(old.stamp).as_secs_f64();
    if elapsed == 0. {
        return (None, None);
    }
    let cpu = new
        .cpu
        .checked_sub(old.cpu)
        .map(|delta| (100. * delta as f64 / (elapsed * TICKS_PER_SEC * cores as f64)).min(100.));
    let io = new
        .io
        .zip(old.io)
        .and_then(|(x, y)| x.checked_sub(y))
        .map(|bytes| bytes as f64 / MIB / elapsed);
    (cpu, io)
}

fn cpu_name() -> String {
    let mut data = [0u16; 128];
    let mut bytes = size_of::<[u16; 128]>() as u32;
    let key: Vec<_> = "HARDWARE\\DESCRIPTION\\System\\CentralProcessor\\0\0"
        .encode_utf16()
        .collect();
    let value: Vec<_> = "ProcessorNameString\0".encode_utf16().collect();
    let status = unsafe {
        RegGetValueW(
            -2147483646,
            key.as_ptr(),
            value.as_ptr(),
            2,
            std::ptr::null_mut(),
            data.as_mut_ptr(),
            &mut bytes,
        )
    };
    if status != 0 {
        return "CPU".into();
    }
    wide(&data)
        .replace("(R)", "")
        .replace("(TM)", "")
        .trim()
        .to_owned()
}

fn wide(buf: &[u16]) -> String {
    let n = buf.iter().position(|&u| u == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..n])
}

fn desktop(pid: u32) -> Option<u32> {
    let mut id = 0;
    (unsafe { ProcessIdToSessionId(pid, &mut id) } != 0).then_some(id)
}

struct Handle(isize);
impl Handle {
    fn open(pid: u32, access: u32) -> Option<Self> {
        let raw = unsafe { OpenProcess(access, 0, pid) };
        (raw != 0).then(|| Self(raw))
    }
}
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}

fn times(h: &Handle) -> Option<(u64, u64)> {
    let (mut born, mut exited, mut k, mut u) = (0, 0, 0, 0);
    let ok = unsafe { GetProcessTimes(h.0, &mut born, &mut exited, &mut k, &mut u) };
    (ok != 0 && born > 0).then_some((born, k.saturating_add(u)))
}

fn snapshot() -> Option<Vec<Entry>> {
    let raw = unsafe { CreateToolhelp32Snapshot(2, 0) };
    if raw == -1 {
        return None;
    }
    let snap = Handle(raw);
    let mut row: ProcessEntry = unsafe { std::mem::zeroed() };
    row.size = size_of::<ProcessEntry>() as u32;
    if unsafe { Process32FirstW(raw, &mut row) } == 0 {
        return None;
    }
    let mut all = Vec::with_capacity(512);
    loop {
        if row.pid != 0 {
            let mut name = wide(&row.file);
            if name
                .as_bytes()
                .last_chunk::<4>()
                .is_some_and(|end| end.eq_ignore_ascii_case(b".exe"))
            {
                name.truncate(name.len() - 4);
            }
            all.push(Entry {
                pid: row.pid,
                parent: row.parent,
                name,
            });
        }
        if unsafe { Process32NextW(snap.0, &mut row) } == 0 {
            break;
        }
    }
    Some(all)
}

// Only check the one provider marker on an allowlisted direct tool child.
// No generic environment strings, command lines or unrelated tokens are kept.
fn known_tag(block: &[u16], roots: &Roots) -> Option<String> {
    let mut result = None;
    for field in block.split(|&u| u == 0).take_while(|s| !s.is_empty()) {
        if field.len() != TAG.len() + 36 {
            continue;
        }
        if !field
            .iter()
            .zip(TAG.bytes())
            .all(|(&u, c)| u < 128 && (u as u8).eq_ignore_ascii_case(&c))
        {
            continue;
        }
        let mut key = [0u8; 36];
        for (i, &c) in field[TAG.len()..].iter().enumerate() {
            let b = u8::try_from(c).ok()?;
            if matches!(i, 8 | 13 | 18 | 23) {
                if b != b'-' {
                    return None;
                }
            } else if !b.is_ascii_hexdigit() {
                return None;
            }
            key[i] = b.to_ascii_lowercase();
        }
        let id = std::str::from_utf8(&key).ok()?;
        if result.is_some() || !roots.contains_key(id) {
            return None;
        }
        result = Some(id.to_owned());
    }
    result
}

struct Scratch(Vec<u16>);
impl Drop for Scratch {
    fn drop(&mut self) {
        for unit in &mut self.0 {
            unsafe {
                std::ptr::write_volatile(unit, 0);
            }
        }
    }
}

#[cfg(target_arch = "x86_64")]
fn thread_tag(e: &Entry, born: u64, roots: &Roots) -> Option<String> {
    let h = Handle::open(e.pid, 0x0410)?;
    if times(&h)?.0 != born || !same_user(&h) {
        return None;
    }
    // The offsets are specific to native x64 Windows process parameters.
    // Verify all lengths, identity and bitness. Failed reads leave an unassigned PID.
    let mut wow = 0;
    let mut basic = [0usize; 6];
    unsafe {
        if IsWow64Process(h.0, &mut wow) == 0
            || wow != 0
            || NtQueryInformationProcess(h.0, 0, &mut basic, 48, std::ptr::null_mut()) != 0
            || basic[4] != e.pid as usize
            || basic[5] != e.parent as usize
            || basic[1] == 0
        {
            return None;
        }
        let mut parameters: usize = 0;
        let mut env: usize = 0;
        let mut bytes: usize = 0;
        let mut read = 0;
        if ReadProcessMemory(
            h.0,
            basic[1].checked_add(0x20)?,
            (&mut parameters as *mut usize).cast(),
            8,
            &mut read,
        ) == 0
            || read != 8
            || parameters == 0
            || ReadProcessMemory(
                h.0,
                parameters.checked_add(0x80)?,
                (&mut env as *mut usize).cast(),
                8,
                &mut read,
            ) == 0
            || read != 8
            || env == 0
            || ReadProcessMemory(
                h.0,
                parameters.checked_add(0x3f0)?,
                (&mut bytes as *mut usize).cast(),
                8,
                &mut read,
            ) == 0
            || read != 8
            || !(100..=262144).contains(&bytes)
            || bytes % 2 != 0
        {
            return None;
        }
        let mut scratch = Scratch(vec![0u16; bytes / 2]);
        if ReadProcessMemory(h.0, env, scratch.0.as_mut_ptr().cast(), bytes, &mut read) == 0
            || read != bytes
        {
            return None;
        }
        known_tag(&scratch.0, roots)
    }
}

#[cfg(not(target_arch = "x86_64"))]
fn thread_tag(_: &Entry, _: u64, _: &Roots) -> Option<String> {
    None
}

fn same_user(child: &Handle) -> bool {
    fn user(h: isize, buf: &mut [usize; 16]) -> bool {
        let mut raw = 0;
        if unsafe { OpenProcessToken(h, 8, &mut raw) } == 0 {
            return false;
        }
        let token = Handle(raw);
        let mut len = 0;
        unsafe { GetTokenInformation(token.0, 1, buf, 128, &mut len) != 0 && buf[0] != 0 }
    }
    // TOKEN_USER contains a pointer to a SID stored within the supplied buffer.
    let mut this = [0usize; 16];
    let mut other = [0usize; 16];
    user(-1, &mut this) && user(child.0, &mut other) && unsafe { EqualSid(this[0], other[0]) != 0 }
}

#[repr(C)]
struct ProcessEntry {
    size: u32,
    users: u32,
    pid: u32,
    heap: usize,
    module: u32,
    threads: u32,
    parent: u32,
    priority: i32,
    flags: u32,
    file: [u16; 260],
}
#[derive(Default)]
#[repr(C)]
struct ProcessMemory {
    size: u32,
    faults: u32,
    peak: usize,
    working_set: usize,
    rest: [usize; 6],
}
#[derive(Default)]
#[repr(C)]
struct MemoryStatus {
    size: u32,
    load: u32,
    total: u64,
    available: u64,
    rest: [u64; 5],
}

#[link(name = "kernel32")]
extern "system" {
    fn GetSystemTimes(idle: *mut u64, kernel: *mut u64, user: *mut u64) -> i32;
    fn GetSystemTimeAsFileTime(time: *mut u64);
    fn GetActiveProcessorCount(group: u16) -> u32;
    fn GlobalMemoryStatusEx(status: *mut MemoryStatus) -> i32;
    fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> isize;
    fn Process32FirstW(snapshot: isize, entry: *mut ProcessEntry) -> i32;
    fn Process32NextW(snapshot: isize, entry: *mut ProcessEntry) -> i32;
    fn ProcessIdToSessionId(pid: u32, session: *mut u32) -> i32;
    fn OpenProcess(rights: u32, inherit: i32, pid: u32) -> isize;
    fn CloseHandle(handle: isize) -> i32;
    fn GetProcessTimes(
        h: isize,
        born: *mut u64,
        end: *mut u64,
        kernel: *mut u64,
        user: *mut u64,
    ) -> i32;
    fn GetProcessIoCounters(h: isize, counts: *mut [u64; 6]) -> i32;
    fn K32GetProcessMemoryInfo(h: isize, counters: *mut ProcessMemory, size: u32) -> i32;
    fn IsWow64Process(h: isize, wow: *mut i32) -> i32;
    fn ReadProcessMemory(h: isize, addr: usize, dest: *mut u8, n: usize, read: *mut usize) -> i32;
}
#[link(name = "advapi32")]
extern "system" {
    fn RegGetValueW(
        root: isize,
        path: *const u16,
        name: *const u16,
        flags: u32,
        kind: *mut u32,
        data: *mut u16,
        len: *mut u32,
    ) -> i32;
    fn OpenProcessToken(h: isize, access: u32, token: *mut isize) -> i32;
    fn GetTokenInformation(
        h: isize,
        kind: u32,
        data: *mut [usize; 16],
        n: u32,
        len: *mut u32,
    ) -> i32;
    fn EqualSid(a: usize, b: usize) -> i32;
}
#[link(name = "ntdll")]
extern "system" {
    fn NtQueryInformationProcess(
        h: isize,
        kind: u32,
        info: *mut [usize; 6],
        size: u32,
        len: *mut u32,
    ) -> i32;
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn id_filter() {
        let id = "12345678-1234-1234-1234-123456789abc";
        let mut roots = Roots::new();
        roots.insert(id.to_string(), id.to_string());
        let parse = |s: String| known_tag(&s.encode_utf16().collect::<Vec<_>>(), &roots);
        assert_eq!(parse(format!("X=1\0{TAG}{id}\0\0")).as_deref(), Some(id));
        assert!(parse(format!("X={TAG}{id}\0\0")).is_none());
        assert!(parse(format!("{TAG}{id}\0{TAG}{id}\0\0")).is_none());
        assert!(parse(format!("{TAG}00000000-1234-1234-1234-123456789abc\0\0")).is_none());
    }
    #[test]
    fn deltas_and_reuse() {
        let old = Tick {
            born: 1234,
            cpu: 1,
            stamp: Instant::now(),
            io: Some(0),
            tag: None,
            checked: true,
        };
        let mut new = Tick {
            born: 1234,
            cpu: 5_000_001,
            stamp: old.stamp + std::time::Duration::from_secs(1),
            io: Some(1_048_576),
            tag: None,
            checked: true,
        };
        assert_eq!(rates(None, &new, 4), (None, None));
        assert_eq!(rates(Some(&old), &new, 4), (Some(12.5), Some(1.)));
        new.born += 1;
        assert_eq!(rates(Some(&old), &new, 4), (None, None));
    }
}
