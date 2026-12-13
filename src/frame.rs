use crate::index::Index;
use crate::{
    gpu::Card,
    process::{Proc, System},
    provider::Provider,
    quote,
};
use std::{collections::VecDeque, fmt::Write};

pub(crate) fn num(s: &mut String, value: Option<f64>) {
    // Fixed-point JSON keeps full MiB and 0.01% resolution and avoids float-formatting bloat.
    if let Some(n) = value.filter(|x| x.is_finite() && *x >= 0.) {
        let v = (n * 100.).round() as u64;
        let _ = write!(s, "{}", v / 100);
        if v % 100 != 0 {
            s.push('.');
            s.push((b'0' + (v / 10 % 10) as u8) as char);
            if v % 10 != 0 {
                s.push((b'0' + (v % 10) as u8) as char)
            }
        }
    } else {
        s.push_str("null")
    }
}
fn text(s: &mut String, v: Option<&str>) {
    if let Some(x) = v {
        quote(s, x)
    } else {
        s.push_str("null")
    }
}
fn comma(s: &mut String, first: &mut bool) {
    if !*first {
        s.push(',')
    }
    *first = false
}
fn plus(a: Option<f64>, b: Option<f64>) -> Option<f64> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a + b),
        _ => a.or(b),
    }
}
#[derive(Default, Clone)]
pub(crate) struct Triplet {
    pub busy: Option<f64>,
    pub dedicated: Option<f64>,
    pub shared: Option<f64>,
}
impl Triplet {
    fn add(&mut self, a: Option<f64>, b: Option<f64>, c: Option<f64>) {
        if let Some(x) = a {
            self.busy = Some(x.max(self.busy.unwrap_or_default()));
        }
        self.dedicated = plus(self.dedicated, b);
        self.shared = plus(self.shared, c);
    }
    fn put(&self, s: &mut String, key: &str) {
        quote(s, key);
        s.push_str(":[");
        num(s, self.busy);
        s.push(',');
        num(s, self.dedicated);
        s.push(',');
        num(s, self.shared);
        s.push(']');
    }
}
#[derive(Default)]
pub(crate) struct Row {
    pub count: usize,
    pub cpu: Option<f64>,
    pub ram: f64,
    pub io: Option<f64>,
    pub gpus: Index<usize, Triplet>,
}
fn aggregate<'a>(sys: &'a System, cards: &[Card]) -> Index<&'a str, Row> {
    let mut owners = Index::<&str, Row>::new();
    for p in &sys.processes {
        let Some(id) = p.owner.as_deref() else {
            continue;
        };
        let row = owners.ensure(id);
        row.count += 1;
        row.cpu = plus(row.cpu, p.cpu);
        row.ram += p.ram;
        row.io = plus(row.io, p.io);
        for (i, card) in cards.iter().enumerate() {
            if let Some(v) = card.pids.get(&p.pid) {
                row.gpus.ensure(i).add(v.usage, v.used, v.shared);
            }
        }
    }
    owners
}
fn process(s: &mut String, p: &Proc, cards: &[Card]) {
    let _ = write!(
        s,
        "{{\"pid\":{},\"parent\":{},\"born\":{},\"name\":",
        p.pid, p.parent, p.born
    );
    quote(s, &p.name);
    s.push_str(",\"owner\":");
    text(s, p.owner.as_deref());
    s.push_str(",\"tag\":");
    text(s, p.tag.as_deref());
    s.push_str(",\"cpu\":");
    num(s, p.cpu);
    s.push_str(",\"ram\":");
    num(s, Some(p.ram));
    s.push_str(",\"io\":");
    num(s, p.io);
    s.push_str(",\"cards\":{");
    let mut first = true;
    for g in cards {
        if let Some(values) = g.pids.get(&p.pid) {
            comma(s, &mut first);
            Triplet {
                busy: values.usage,
                dedicated: values.used,
                shared: values.shared,
            }
            .put(s, &g.id);
        }
    }
    s.push_str("}}");
}

// Historical point: [unix_ms,cpu,ram,{card:[engine,dedicated,shared]},
// {thread:[cpu,ram,{card:[engine,dedicated,shared]}]}]. Snapshot and history
// share adapter keys, never ordinals, so a reconnect cannot splice two devices.
fn pack(
    s: &mut String,
    t: u64,
    sys: &System,
    cards: &[Card],
    provider: &Provider,
    brand: &str,
    owners: &Index<&str, Row>,
) -> String {
    s.clear();
    s.push_str("{\"brand\":");
    quote(s, brand);
    let _ = write!(s, ",\"now\":{{\"time\":{t},\"cpu\":");
    num(s, sys.cpu);
    s.push_str(",\"ram\":");
    num(s, sys.ram);
    s.push_str("},\"cpuName\":");
    quote(s, &sys.cpu_name);
    let _ = write!(s, ",\"cores\":{},\"ramTotal\":", sys.cores);
    num(s, sys.ram_total);
    s.push_str(",\"warning\":");
    text(s, provider.warning());
    s.push_str(",\"cards\":[");
    let mut point = String::with_capacity(384);
    let _ = write!(point, "[{t},");
    num(&mut point, sys.cpu);
    point.push(',');
    num(&mut point, sys.ram);
    point.push_str(",{");
    for (i, g) in cards.iter().enumerate() {
        if i != 0 {
            s.push(',');
            point.push(',')
        }
        Triplet {
            busy: g.usage,
            dedicated: g.used,
            shared: g.shared,
        }
        .put(&mut point, &g.id);
        s.push_str("{\"id\":");
        quote(s, &g.id);
        s.push_str(",\"name\":");
        quote(s, &g.name);
        let _ = write!(s, ",\"vendorId\":{},\"pci\":", g.vendor_id);
        crate::api::pci(s, g.pci);
        s.push_str(",\"physicalCount\":");
        num(s, g.physical_count.map(f64::from));
        for (k, v) in [
            ("usage", g.usage),
            ("used", g.used),
            ("total", g.total),
            ("reserved", g.reserved),
            ("shared", g.shared),
            ("sharedTotal", g.shared_total),
            ("temp", g.temp),
            ("power", g.power),
        ] {
            s.push(',');
            quote(s, k);
            s.push(':');
            num(s, v);
        }
        s.push_str(if g.partial {
            ",\"partial\":true}"
        } else {
            ",\"partial\":false}"
        });
    }
    s.push_str("],\"processes\":[");
    for (i, p) in sys.processes.iter().enumerate() {
        if i > 0 {
            s.push(',')
        }
        process(s, p, cards);
    }
    s.push_str("],\"sessions\":");
    s.push_str(provider.sessions_json());
    s.push('}');
    point.push_str("},{");
    let mut first = true;
    for (id, row) in owners.iter() {
        comma(&mut point, &mut first);
        quote(&mut point, id);
        point.push_str(":[");
        num(&mut point, row.cpu.map(|v| v.min(100.)));
        point.push(',');
        num(&mut point, Some(row.ram));
        point.push_str(",{");
        let mut first = true;
        for (&i, v) in row.gpus.iter() {
            comma(&mut point, &mut first);
            v.put(&mut point, &cards[i].id);
        }
        point.push_str("}]");
    }
    point.push_str("}]");
    point
}
#[derive(Default)]
pub struct Feed {
    pub api: crate::api::Snapshot,
    current: String,
    points: VecDeque<(u64, String)>,
    epoch: u64,
}
impl Feed {
    pub fn update(
        &mut self,
        now: u64,
        sys: &System,
        cards: Vec<Card>,
        p: &Provider,
        name: Option<&str>,
    ) {
        let mut owners = aggregate(sys, &cards);
        let point = name.map(|brand| pack(&mut self.current, now, sys, &cards, p, brand, &owners));
        self.api.refresh(
            now,
            sys,
            cards,
            p.summaries(),
            p.warning().is_none(),
            &mut owners,
        );
        // Export-only mode keeps one typed frame and no private dashboard history.
        let Some(point) = point else { return };
        if self.points.back().is_some_and(|(t, _)| *t >= now) {
            self.points.clear()
        }
        if self.points.is_empty() {
            self.epoch = now
        }
        self.points.push_back((now, point));
        while self.points.len() > 601
            || self
                .points
                .front()
                .is_some_and(|(t, _)| now.saturating_sub(*t) > 600000)
        {
            self.points.pop_front();
        }
    }
    pub fn response(&self, epoch: u64, after: u64, buf: &mut String) {
        buf.clear();
        let _ = write!(buf, "{{\"epoch\":{},\"sample\":", self.epoch);
        buf.push_str(&self.current);
        buf.push_str(",\"points\":[");
        let mut first = true;
        for (t, point) in &self.points {
            if epoch != self.epoch || *t > after {
                comma(buf, &mut first);
                buf.push_str(point)
            }
        }
        buf.push_str("]}");
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn absent_and_precision() {
        let mut s = String::new();
        for n in [Some(0.), Some(0.012), Some(123.556), Some(f64::NAN), None] {
            num(&mut s, n);
            s.push(' ')
        }
        assert_eq!(s, "0 0.01 123.56 null null ");
    }
    #[test]
    fn do_not_mix_or_sum_engines() {
        let mut v = Triplet::default();
        v.add(Some(90.), None, Some(20.));
        v.add(Some(40.), Some(100.), Some(1.));
        let mut s = String::new();
        v.put(&mut s, "id");
        assert_eq!(s, "\"id\":[90,100,21]");
    }
    #[test]
    fn incremental_and_restart() {
        let f = Feed {
            api: Default::default(),
            epoch: 1,
            current: "{}".into(),
            points: [(12, "[12]".into()), (13, "[13]".into())].into(),
        };
        let mut s = String::new();
        f.response(1, 12, &mut s);
        assert!(s.ends_with("[[13]]}"));
        f.response(2, 13, &mut s);
        assert!(s.ends_with("[[12],[13]]}"));
    }

    #[test]
    fn export_only_retains_no_dashboard_history() {
        let mut f = Feed::default();
        let sys = System {
            cpu: None,
            cpu_name: "private".into(),
            cores: 2,
            ram: Some(1.5),
            ram_total: Some(8.),
            processes: vec![],
        };
        f.update(1, &sys, vec![], &Provider::new(true), None);
        assert!(f.current.is_empty() && f.points.is_empty());
        let mut out = String::new();
        f.api.render(crate::api::View::Snapshot, &mut out);
        assert!(out.contains("\"memory_used_bytes\":1572864"));
        assert!(out.contains("\"gpus\":[],\"sessions\":[]"));
        assert!(!out.contains("private"));
    }

    #[test]
    fn export_uses_per_device_load_and_per_run_keys() {
        use crate::api::{Snapshot, View};
        use crate::gpu::GpuPid;
        use crate::provider::SessionSummary;
        let mut api = Snapshot::default();
        let sys = System {
            cpu: Some(23.45),
            cpu_name: "private".into(),
            cores: 4,
            ram: None,
            ram_total: None,
            processes: (1..=2)
                .map(|pid| Proc {
                    pid,
                    parent: 0,
                    born: 0,
                    name: "hidden".into(),
                    owner: Some("private".into()),
                    tag: Some("secret".into()),
                    cpu: Some(3.),
                    io: None,
                    ram: 1.,
                })
                .collect(),
        };
        let sessions = [
            SessionSummary {
                id: "private".into(),
                status: "running",
                agents: 1,
            },
            SessionSummary {
                id: "private-2".into(),
                status: "failed",
                agents: 0,
            },
        ];
        let mut cards = Vec::new();
        for i in 1..=4 {
            let mut g = Card {
                id: format!("{i:016x}"),
                name: "test \"同型号\"".into(),
                usage: Some(i as f64),
                pci: Some([i, 0, 0]),
                ..Default::default()
            };
            g.pids.insert(
                1,
                GpuPid {
                    usage: Some(i as f64),
                    used: Some(1.),
                    shared: None,
                },
            );
            g.pids.insert(
                2,
                GpuPid {
                    usage: Some(0.),
                    used: Some(2.),
                    shared: None,
                },
            );
            cards.push(g);
        }
        let mut out = String::new();
        let mut prior = None;
        for _ in 0..2 {
            api.refresh(
                50,
                &sys,
                cards.clone(),
                &sessions,
                true,
                &mut aggregate(&sys, &cards),
            );
            api.render(View::Snapshot, &mut out);
            for needle in ["private", "secret", "hidden", "\"pid\"", "\"cwd\""] {
                assert!(!out.contains(needle));
            }
            assert!(out.contains(
                "\"matched_processes\":0,\"cpu_percent\":null,\"working_set_bytes\":null"
            ));
            assert!(out.contains(
                "\"matched_processes\":2,\"cpu_percent\":6,\"working_set_bytes\":2097152"
            ));
            assert!(out.contains("\"name\":\"test \\\"同型号\\\"\""));
            let key = out
                .split("\"key\":\"")
                .nth(1)
                .unwrap()
                .split('"')
                .next()
                .unwrap()
                .to_owned();
            if let Some(last) = prior {
                assert_eq!(last, key);
            }
            prior = Some(key);
            api.render(View::Sessions, &mut out);
            assert!(!out.contains("\"host\""));
            for i in 1..=4 {
                assert!(out.contains(&format!("\"id\":\"{i:016x}\",\"peak_percent\":{i},\"dedicated_used_bytes\":3145728,\"shared_used_bytes\":null")));
            }
            api.render(View::Gpus, &mut out);
            assert!(!out.contains("\"sessions\""));
            api.render(View::Metrics, &mut out);
            assert!(out.contains("pulse_cpu_utilization_ratio 0.2345\n"));
            assert!(out.contains("pulse_sessions{status=\"running\"} 1\n"));
            assert_eq!(out.matches("\npulse_gpu_partial{").count(), 4);
            assert!(
                !out.contains("temperature") && !out.contains("private") && !out.contains("同型号")
            );
            cards.reverse();
        }
        let mut fresh = Snapshot::default();
        fresh.refresh(
            50,
            &sys,
            vec![],
            &sessions,
            false,
            &mut aggregate(&sys, &[]),
        );
        fresh.render(View::Sessions, &mut out);
        assert!(!out.contains(&prior.unwrap()));
        fresh.render(View::Metrics, &mut out);
        assert!(out.contains("pulse_provider_up 0\n") && !out.contains("pulse_sessions"));
    }
}
