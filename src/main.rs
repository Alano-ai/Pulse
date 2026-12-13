#![cfg_attr(not(test), windows_subsystem = "windows")]
mod api;
mod frame;
mod gpu;
mod index;
mod process;
mod provider;
mod web;

use frame::Feed;
use std::{
    fmt::Write,
    net::TcpListener,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, RwLock,
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

fn quote(out: &mut String, value: &str) {
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\0'..='\u{1f}' => {
                let _ = write!(out, "\\u{:04x}", ch as u32);
            }
            _ => out.push(ch),
        }
    }
    out.push('"');
}

#[link(name = "shell32")]
extern "system" {
    fn ShellExecuteW(
        window: isize,
        op: *const u16,
        file: *const u16,
        args: *const u16,
        dir: *const u16,
        show: i32,
    ) -> isize;
}
#[link(name = "user32")]
extern "system" {
    fn MessageBoxW(window: isize, msg: *const u16, title: *const u16, flags: u32) -> i32;
}
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}
fn launch(origin: &str) {
    let p = std::ptr::null();
    unsafe {
        ShellExecuteW(0, p, wide(origin).as_ptr(), p, p, 1);
    }
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn local_port(configured: Option<&str>, preview: bool) -> Option<u16> {
    match configured {
        None => Some(if preview { 49732 } else { 49731 }),
        Some(s) => s.parse::<u16>().ok().filter(|p| *p >= 1024),
    }
}

#[test]
fn ports_are_local_and_explicit() {
    assert_eq!(local_port(None, false), Some(49731));
    assert_eq!(local_port(None, true), Some(49732));
    assert_eq!(local_port(Some("18080"), true), Some(18080));
    for invalid in ["", "0", "443", "65536", "0.0.0.0:8000"] {
        assert_eq!(local_port(Some(invalid), false), None);
    }
}

fn main() {
    let export_only = std::env::args_os().any(|s| s == "--export-only");
    let headless = export_only || std::env::args_os().any(|s| s == "--serve");
    let mode = web::Mode::new(export_only).unwrap_or_else(|| std::process::exit(2));
    let configured = std::env::var_os("PULSE_PORT");
    let preview = std::env::args_os().any(|s| s == "--preview");
    let port = local_port(
        configured.as_deref().map(|s| s.to_str().unwrap_or("")),
        preview,
    )
    .unwrap_or_else(|| std::process::exit(2));
    let origin = format!("http://127.0.0.1:{port}");
    let name = std::env::var("PULSE_NAME")
        .ok()
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| "Pulse".into());
    let name: String = name
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(36)
        .collect();
    let name = if name.is_empty() {
        String::from("Pulse")
    } else {
        name
    };
    let Ok(listener) = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port)) else {
        if !export_only && web::running(port) {
            if !headless {
                launch(&origin)
            }
            return;
        }
        if !headless {
            let msg = wide(&format!(
                "本机端口 {port} 已被占用，请关闭旧版监控器后重试。"
            ));
            unsafe {
                MessageBoxW(0, msg.as_ptr(), wide(&name).as_ptr(), 16);
            }
        }
        std::process::exit(1);
    };
    let start = Instant::now();
    let contact = Arc::new(AtomicU64::new(0));
    let feed = Arc::new(RwLock::new(Feed::default()));
    let mut gpu = gpu::GpuReader::new();
    let mut meter = process::Meter::new();
    let mut provider = provider::Provider::new(export_only);
    let read = feed.clone();
    let touched = contact.clone();
    let mut server =
        Some(move || web::serve(listener, origin, read, touched, start, headless, mode));
    let mut deadline = Instant::now();
    loop {
        let time = now();
        provider.refresh(time);
        let sys = meter.read(provider.roots());
        let cards = gpu.read();
        feed.write().unwrap().update(
            time,
            &sys,
            cards,
            &provider,
            (!export_only).then_some(name.as_str()),
        );
        if let Some(serve) = server.take() {
            thread::spawn(serve);
        }
        if !export_only
            && start
                .elapsed()
                .as_secs()
                .saturating_sub(contact.load(Ordering::Relaxed))
                > 180
        {
            break;
        }
        deadline += Duration::from_secs(1);
        if deadline <= Instant::now() {
            deadline = Instant::now() + Duration::from_secs(1)
        }
        thread::sleep(deadline.saturating_duration_since(Instant::now()));
    }
}
#[test]
fn escapes() {
    let mut s = String::new();
    quote(&mut s, "甲\n\"\\\u{8}");
    assert_eq!(s, "\"甲\\n\\\"\\\\\\u0008\"");
}
