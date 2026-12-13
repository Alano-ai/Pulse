//! The public wire format is an allowlist. Never serialize dashboard JSON,
//! database keys, process records, warning messages or paths into the API.
use crate::{
    frame::{num, Row},
    gpu::Card,
    index::Index,
    process::System,
    provider::SessionSummary,
    quote,
};
use std::{collections::hash_map::RandomState, fmt::Write, hash::BuildHasher};

const MIB: f64 = 1_048_576.;
const STATES: [&str; 7] = [
    "running",
    "waiting",
    "completed",
    "interrupted",
    "failed",
    "stale",
    "unknown",
];

struct Session {
    key: u64,
    state: &'static str,
    agents: usize,
    load: Option<Row>,
}

#[derive(Default)]
pub struct Snapshot {
    salt: RandomState,
    time: u64,
    provider_ok: bool,
    cores: u32,
    cpu: Option<f64>,
    used: Option<f64>,
    total: Option<f64>,
    cards: Vec<Card>,
    sessions: Vec<Session>,
}

pub enum View {
    Snapshot,
    Gpus,
    Sessions,
    Metrics,
}

pub fn pci(out: &mut String, address: Option<[u32; 3]>) {
    if let Some([bus, device, function]) = address {
        let _ = write!(out, "\"{bus:02x}:{device:02x}.{function:x}\"");
    } else {
        out.push_str("null");
    }
}

fn bytes(mib: Option<f64>) -> Option<f64> {
    mib.map(|x| (x * MIB).round())
}
fn fields(out: &mut String, data: &[(&str, Option<f64>)]) {
    for (name, value) in data {
        let _ = write!(out, ",\"{name}\":");
        num(out, *value);
    }
}
impl Snapshot {
    pub fn refresh(
        &mut self,
        time: u64,
        sys: &System,
        mut cards: Vec<Card>,
        summaries: &[SessionSummary],
        provider_ok: bool,
        owners: &mut Index<&str, Row>,
    ) {
        self.time = time;
        self.provider_ok = provider_ok;
        self.cores = sys.cores;
        self.cpu = sys.cpu;
        self.used = bytes(sys.ram);
        self.total = bytes(sys.ram_total);
        // Keep only the aggregate. No PID map is needed by the exporter.
        for card in &mut cards {
            card.pids = Index::new();
        }
        self.cards = cards;
        self.sessions.clear();
        self.sessions.extend(summaries.iter().map(|s| Session {
            key: self.salt.hash_one(&s.id),
            state: if STATES.contains(&s.status) {
                s.status
            } else {
                "unknown"
            },
            agents: s.agents,
            load: owners.get_mut(s.id.as_str()).map(std::mem::take),
        }));
    }

    // Produce only the requested representation, using a reusable HTTP buffer.
    pub fn render(&self, view: View, out: &mut String) {
        out.clear();
        if matches!(view, View::Metrics) {
            return self.metrics(out);
        }
        let _ = write!(
            out,
            "{{\"api_version\":1,\"version\":\"{}\",\"sampled_at_ms\":{},\"provider_ok\":{}",
            env!("CARGO_PKG_VERSION"),
            self.time,
            self.provider_ok
        );
        if matches!(view, View::Snapshot) {
            let _ = write!(out, ",\"host\":{{\"logical_cpus\":{}", self.cores);
            fields(
                out,
                &[
                    ("cpu_percent", self.cpu),
                    ("memory_used_bytes", self.used),
                    ("memory_total_bytes", self.total),
                ],
            );
            out.push('}');
        }
        if !matches!(view, View::Sessions) {
            out.push_str(",\"gpus\":[");
            for (i, g) in self.cards.iter().enumerate() {
                if i != 0 {
                    out.push(',');
                }
                out.push_str("{\"id\":");
                quote(out, &g.id);
                out.push_str(",\"name\":");
                quote(out, &g.name);
                let _ = write!(
                    out,
                    ",\"vendor_id\":{},\"partial\":{},\"pci\":",
                    g.vendor_id, g.partial
                );
                pci(out, g.pci);
                fields(
                    out,
                    &[
                        ("physical_count", g.physical_count.map(f64::from)),
                        ("utilization_percent", g.usage),
                        ("dedicated_used_bytes", bytes(g.used)),
                        ("dedicated_total_bytes", bytes(g.total)),
                        ("reserved_bytes", bytes(g.reserved)),
                        ("shared_used_bytes", bytes(g.shared)),
                        ("shared_limit_bytes", bytes(g.shared_total)),
                        ("temperature_celsius", g.temp),
                        ("power_watts", g.power),
                    ],
                );
                out.push('}');
            }
            out.push(']');
        }
        if !matches!(view, View::Gpus) {
            out.push_str(",\"sessions\":[");
            for (i, s) in self.sessions.iter().enumerate() {
                if i != 0 {
                    out.push(',');
                }
                let r = s.load.as_ref();
                let _ = write!(out,"{{\"key\":\"{:016x}\",\"status\":\"{}\",\"active_agents\":{},\"matched_processes\":{}",
                    s.key,s.state,s.agents,r.map_or(0,|v| v.count));
                fields(
                    out,
                    &[
                        ("cpu_percent", r.and_then(|v| v.cpu).map(|v| v.min(100.))),
                        ("working_set_bytes", bytes(r.map(|v| v.ram))),
                        ("io_bytes_per_second", bytes(r.and_then(|v| v.io))),
                    ],
                );
                out.push_str(",\"gpus\":[");
                if let Some(row) = r {
                    for (j, (&index, load)) in row.gpus.iter().enumerate() {
                        if j != 0 {
                            out.push(',');
                        }
                        out.push_str("{\"id\":");
                        quote(out, &self.cards[index].id);
                        fields(
                            out,
                            &[
                                ("peak_percent", load.busy),
                                ("dedicated_used_bytes", bytes(load.dedicated)),
                                ("shared_used_bytes", bytes(load.shared)),
                            ],
                        );
                        out.push('}');
                    }
                }
                out.push_str("]}");
            }
            out.push(']');
        }
        out.push('}');
    }

    // Bounded labels only. The GPU id is a locally generated hexadecimal LUID.
    fn metrics(&self, out: &mut String) {
        fn family(out: &mut String, name: &str, help: &str) {
            let _ = writeln!(out, "# HELP pulse_{name} {help}\n# TYPE pulse_{name} gauge");
        }
        fn value(out: &mut String, v: f64, ratio: bool) {
            if ratio {
                // Format a percent as a fraction without losing the hundredths.
                let n = (v.min(100.) * 100.).round() as u64;
                let _ = write!(out, "{}.{:04}", n / 10000, n % 10000);
            } else {
                num(out, Some(v));
            }
            out.push('\n');
        }
        let valid = |x: &f64| x.is_finite() && *x >= 0.;
        for (name, help, v) in [
            (
                "provider_up",
                "Session index and turn history available.",
                Some(self.provider_ok as u8 as f64),
            ),
            (
                "cpu_utilization_ratio",
                "CPU utilization across logical processors.",
                self.cpu,
            ),
            (
                "memory_used_bytes",
                "Host physical memory in use.",
                self.used,
            ),
            (
                "memory_capacity_bytes",
                "Host physical memory capacity.",
                self.total,
            ),
            (
                "gpu_adapters",
                "Number of visible hardware adapters.",
                Some(self.cards.len() as f64),
            ),
        ] {
            if let Some(x) = v.filter(valid) {
                family(out, name, help);
                let _ = write!(out, "pulse_{name} ");
                value(out, x, name.ends_with("_ratio"));
            }
        }
        if self.provider_ok {
            family(out, "sessions", "Main sessions by last turn state.");
            for state in STATES {
                let n = self.sessions.iter().filter(|s| s.state == state).count();
                let _ = writeln!(out, "pulse_sessions{{status=\"{state}\"}} {n}");
            }
        }
        type Metric = (&'static str, &'static str, fn(&Card) -> Option<f64>);
        const GPU: &[Metric] = &[
            ("gpu_partial", "Adapter has a known measurement gap.", |g| {
                Some(g.partial as u8 as f64)
            }),
            ("gpu_utilization_ratio", "Device utilization.", |g| g.usage),
            ("gpu_dedicated_used_bytes", "Dedicated memory used.", |g| {
                bytes(g.used)
            }),
            (
                "gpu_dedicated_capacity_bytes",
                "Dedicated memory capacity.",
                |g| bytes(g.total),
            ),
            ("gpu_reserved_bytes", "Driver reserved memory.", |g| {
                bytes(g.reserved)
            }),
            ("gpu_shared_used_bytes", "Shared memory used.", |g| {
                bytes(g.shared)
            }),
            ("gpu_shared_limit_bytes", "Shared memory limit.", |g| {
                bytes(g.shared_total)
            }),
            ("gpu_temperature_celsius", "Device temperature.", |g| g.temp),
            ("gpu_power_watts", "Device power draw.", |g| g.power),
        ];
        for &(name, help, get) in GPU {
            let mut first = true;
            for g in &self.cards {
                if let Some(x) = get(g).filter(valid) {
                    if first {
                        family(out, name, help);
                        first = false;
                    }
                    let _ = write!(out, "pulse_{name}{{gpu_id=\"{}\"}} ", g.id);
                    value(out, x, name.ends_with("_ratio"));
                }
            }
        }
    }
}
