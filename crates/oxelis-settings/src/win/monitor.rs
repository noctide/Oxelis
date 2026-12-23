//! Only the visible resource page polls Windows. No counters or timers in the tray process.
use super::*;
use std::collections::VecDeque;
use std::time::{Duration, Instant};
use windows_sys::Win32::System::ProcessStatus::*;
use windows_sys::Win32::System::SystemInformation::{GetLocalTime, GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcessId, GetProcessTimes, GetSystemTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_VM_READ,
};

const WINDOW: Duration = Duration::from_secs(60);
const EVENTS: usize = 20;
const EVENT_ROWS: usize = 4;
/// A level change has to be seen this many times; a one-second spike must not paint the rail red.
const CONFIRM: u8 = 2;
const SYSTEM_CPU: (f32, f32) = (70.0, 90.0);
const SYSTEM_MEMORY: (f32, f32) = (80.0, 90.0);
const CORE_CPU: (f32, f32) = (50.0, 80.0);
/// The share of physical memory used by the tracked processes.
const CORE_MEMORY: (f32, f32) = (5.0, 10.0);
pub(super) const EVENTS_H: f32 = 166.0;
pub(super) const USAGE_H: f32 = 108.0;
pub(super) const PROCESS_H: f32 = 180.0;
const ROWS: [(&str, &str); 4] = [
    ("set.monitor.tray", "\u{e7f4}"),
    ("set.monitor.capture", "\u{e722}"),
    ("set.monitor.pin", "\u{e718}"),
    ("set.title", "\u{e713}"),
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Level {
    Ok,
    Caution,
    Bad,
    Unknown,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Metric {
    SystemCpu,
    SystemMemory,
    CoreCpu,
    CoreMemory,
}

impl Metric {
    const ALL: [Metric; 4] = [Metric::SystemCpu, Metric::SystemMemory, Metric::CoreCpu, Metric::CoreMemory];

    fn index(self) -> usize {
        match self {
            Metric::SystemCpu => 0,
            Metric::SystemMemory => 1,
            Metric::CoreCpu => 2,
            Metric::CoreMemory => 3,
        }
    }

    fn key(self) -> &'static str {
        match self {
            Metric::SystemCpu => "set.monitor.usage.system_cpu",
            Metric::SystemMemory => "set.monitor.usage.system_memory",
            Metric::CoreCpu => "set.monitor.usage.core_cpu",
            Metric::CoreMemory => "set.monitor.usage.core_memory",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ProcState {
    Idle,
    Running,
    Unreadable,
}

#[derive(Clone, Debug, PartialEq)]
enum EventKind {
    Started(usize),
    Stopped(usize),
    Unreadable(usize),
    Readable(usize),
    Level { metric: Metric, level: Level },
}

#[derive(Clone)]
struct Event {
    time: (u16, u16, u16),
    kind: EventKind,
}

/// A level with the two-sample confirmation for changes.
#[derive(Default)]
struct Stable {
    level: Option<Level>,
    candidate: Option<Level>,
    count: u8,
}

impl Stable {
    fn update(&mut self, raw: Level) -> Level {
        let current = self.level.unwrap_or(raw);
        let next = if raw == current {
            self.candidate = None;
            self.count = 0;
            current
        } else if raw == Level::Unknown || current == Level::Unknown {
            self.candidate = None;
            self.count = 0;
            raw
        } else {
            if self.candidate == Some(raw) {
                self.count = self.count.saturating_add(1);
            } else {
                self.candidate = Some(raw);
                self.count = 1;
            }
            if self.count >= CONFIRM {
                self.candidate = None;
                self.count = 0;
                raw
            } else {
                current
            }
        };
        self.level = Some(next);
        next
    }
}

#[derive(Clone, Copy)]
struct SystemTimes {
    idle: u64,
    total: u64,
}

struct UsageLine {
    label: &'static str,
    value: String,
    level: Level,
    fill: f32,
}

fn chart_range(values: impl Iterator<Item = f32>, cpu: bool) -> (f32, f32) {
    let (low, high) = values.fold((f32::INFINITY, 0.0_f32), |(lo, hi), v| (lo.min(v), hi.max(v)));
    if cpu {
        // Keep zero visible even when the process is idle.
        return (0.0, ((high * 1.1 * 10.0).ceil() / 10.0).clamp(0.5, 100.0));
    }
    if !low.is_finite() { return (0.0, 1.0); }
    let mid = (low + high) * 0.5;
    let half = ((high - low) * 0.65).max(0.5);
    ((mid - half).floor().max(0.0), (mid + half).ceil())
}

fn chart_x(age: Duration, right: f32, width: f32) -> f32 {
    right - width * age.as_secs_f32() / WINDOW.as_secs_f32()
}

struct Sample {
    at: Instant,
    memory: Option<f32>,
    cpu: Option<f32>,
    processes: [Option<f32>; ROWS.len()],
}

#[derive(Default)]
pub(super) struct Monitor {
    pub(super) active: bool,
    rows: [Process; ROWS.len()],
    system: Option<SystemTimes>,
    system_cpu: Option<f32>,
    system_memory: Option<f32>,
    total_memory: Option<f32>,
    core_cpu: Option<f32>,
    core_memory_share: Option<f32>,
    history: VecDeque<Sample>,
    last_time: (u16, u16, u16),
    levels: [Stable; 4],
    events: VecDeque<Event>,
    sampled: bool,
}

#[derive(Default)]
struct Process {
    running: bool,
    pid: u32,
    memory: Option<f32>,
    working: Option<f32>,
    times: Option<(u64, u64)>, // creation time and accumulated CPU time
    cpu: Option<f32>,
}

pub(super) fn memory(handle: HANDLE) -> Option<(f64, f64)> {
    unsafe {
        let mut c: PROCESS_MEMORY_COUNTERS_EX = zeroed();
        c.cb = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
        let ok = K32GetProcessMemoryInfo(handle, &mut c as *mut _ as *mut PROCESS_MEMORY_COUNTERS, c.cb);
        (ok != 0).then_some((c.PrivateUsage as f64 / 1048576.0, c.WorkingSetSize as f64 / 1048576.0))
    }
}

fn ticks(t: FILETIME) -> u64 {
    (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime)
}

fn system_time() -> Option<SystemTimes> {
    unsafe {
        let (mut idle, mut kernel, mut user) = zeroed();
        (GetSystemTimes(&mut idle, &mut kernel, &mut user) != 0).then(|| SystemTimes { idle: ticks(idle), total: ticks(kernel) + ticks(user) })
    }
}

fn system_memory() -> Option<(f32, f32)> {
    unsafe {
        let mut m: MEMORYSTATUSEX = zeroed();
        m.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
        (GlobalMemoryStatusEx(&mut m) != 0).then(|| (m.dwMemoryLoad as f32, (m.ullTotalPhys as f64 / 1048576.0) as f32))
    }
}

fn local_time() -> (u16, u16, u16) {
    unsafe {
        let mut t = zeroed();
        GetLocalTime(&mut t);
        (t.wHour, t.wMinute, t.wSecond)
    }
}

fn cpu_delta(old: Option<(u64, u64)>, new: Option<(u64, u64)>, system: Option<u64>) -> Option<f32> {
    let ((start, before), (current, after), total) = (old?, new?, system?);
    if start != current || total == 0 {
        return None;
    }
    Some((after.checked_sub(before)? as f32 * 100.0 / total as f32).min(100.0))
}

fn level_at(value: Option<f32>, threshold: (f32, f32)) -> Level {
    match value {
        Some(v) if v >= threshold.1 => Level::Bad,
        Some(v) if v >= threshold.0 => Level::Caution,
        Some(_) => Level::Ok,
        None => Level::Unknown,
    }
}

fn worst(levels: impl IntoIterator<Item = Level>) -> Level {
    let mut result = Level::Ok;
    let mut unknown = false;
    for level in levels {
        match level {
            Level::Bad => return Level::Bad,
            Level::Caution => result = Level::Caution,
            Level::Unknown => unknown = true,
            Level::Ok => {}
        }
    }
    if result == Level::Caution { result } else if unknown { Level::Unknown } else { Level::Ok }
}

impl Level {
    fn key(self) -> &'static str {
        match self {
            Level::Ok => "set.monitor.level.ok",
            Level::Caution => "set.monitor.level.caution",
            Level::Bad => "set.monitor.level.bad",
            Level::Unknown => "set.monitor.level.unknown",
        }
    }

    fn label(self) -> String {
        tr(self.key())
    }
}

fn level_color(pal: &Pal, level: Level) -> Color {
    if pal.text.red() > 0.5 {
        match level {
            Level::Ok => pal.sec,
            Level::Caution => c(235, 203, 166),
            Level::Bad => pal.warn,
            Level::Unknown => pal.off,
        }
    } else {
        match level {
            Level::Ok => c(20, 154, 122),
            Level::Caution => c(176, 112, 16),
            Level::Bad => pal.warn,
            Level::Unknown => pal.off,
        }
    }
}

fn process_status(i: usize, state: ProcState) -> (&'static str, Level) {
    match state {
        ProcState::Running => ("set.monitor.active", Level::Ok),
        ProcState::Unreadable => ("set.monitor.unavailable", Level::Bad),
        ProcState::Idle if i == 0 || i == 3 => ("set.monitor.level.bad", Level::Bad),
        ProcState::Idle => ("set.monitor.idle", Level::Unknown),
    }
}

fn process_health(i: usize, state: ProcState) -> Option<Level> {
    match state {
        ProcState::Running => Some(Level::Ok),
        ProcState::Unreadable => Some(Level::Bad),
        ProcState::Idle if i == 0 || i == 3 => Some(Level::Bad),
        ProcState::Idle => None,
    }
}

fn time_text((hour, minute, second): (u16, u16, u16)) -> String {
    format!("{hour:02}:{minute:02}:{second:02}")
}

impl Process {
    fn read(&mut self, handle: HANDLE, elapsed: Option<u64>, pid: u32) {
        let times = unsafe {
            let (mut start, mut end, mut kernel, mut user) = zeroed();
            (GetProcessTimes(handle, &mut start, &mut end, &mut kernel, &mut user) != 0)
                .then(|| (ticks(start), ticks(kernel) + ticks(user)))
        };
        let mem = memory(handle);
        self.running = true;
        self.pid = pid;
        self.memory = mem.map(|m| m.0 as f32);
        self.working = mem.map(|m| m.1 as f32);
        self.cpu = cpu_delta(self.times, times, elapsed);
        self.times = times;
    }

    fn window(&mut self, hwnd: HWND, elapsed: Option<u64>) {
        if hwnd.is_null() {
            *self = Self::default();
            return;
        }
        unsafe {
            let mut pid = 0;
            GetWindowThreadProcessId(hwnd, &mut pid);
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ, 0, pid);
            if process.is_null() {
                *self = Self { running: true, pid, ..Default::default() };
                return;
            }
            self.read(process, elapsed, pid);
            CloseHandle(process);
        }
    }

    fn state(&self) -> ProcState {
        if !self.running {
            ProcState::Idle
        } else if self.memory.is_none() {
            ProcState::Unreadable
        } else {
            ProcState::Running
        }
    }

    fn values(&self) -> (String, String, String) {
        let state = if !self.running { "set.monitor.idle" } else if self.memory.is_none() { "set.monitor.unavailable" } else { "set.monitor.active" };
        let cpu = self.cpu.map_or_else(|| "—".into(), |v| format!("{v:.1}%"));
        let mem = self.memory.map_or_else(|| "—".into(), |v| format!("{v:.1} MiB"));
        (tr(state), cpu, mem)
    }

    fn detail(&self) -> Vec<String> {
        let (status, cpu, memory) = self.values();
        let working = self.working.map_or_else(|| "—".into(), |v| format!("{v:.1} MiB"));
        let mut lines = vec![
            format!("{}: {status}", tr("set.monitor.status")),
            format!("CPU: {cpu}"),
            format!("{}: {memory}", tr("set.monitor.private")),
            format!("{}: {working}", tr("set.monitor.working")),
        ];
        if self.running && self.pid != 0 {
            lines.push(format!("PID: {}", self.pid));
        }
        lines
    }
}

impl Monitor {
    pub(super) fn sample(&mut self) {
        let previous: Vec<ProcState> = self.rows.iter().map(|row| row.state()).collect();
        let system = system_time();
        let elapsed = match (system, self.system) {
            (Some(new), Some(old)) => new.total.checked_sub(old.total),
            _ => None,
        };
        let system_cpu = match (system, self.system) {
            (Some(new), Some(old)) => new.total.checked_sub(old.total).and_then(|total| {
                let idle = new.idle.checked_sub(old.idle)?;
                (total > 0).then(|| (total.saturating_sub(idle) as f32 * 100.0 / total as f32).clamp(0.0, 100.0))
            }),
            _ => None,
        };
        self.system = system;
        self.system_cpu = system_cpu;
        let memory = system_memory();
        self.system_memory = memory.map(|m| m.0);
        self.total_memory = memory.map(|m| m.1);
        unsafe {
            self.rows[0].window(FindWindowW(wide(DAEMON_CLASS).as_ptr(), null()), elapsed);
            self.rows[1].window(FindWindowW(wide("OxelisSelectionOverlay").as_ptr(), null()), elapsed);
            self.rows[2].window(FindWindowExW(HWND_MESSAGE, null_mut(), wide("OxelisPinHost").as_ptr(), null()), elapsed);
            self.rows[3].read(GetCurrentProcess(), elapsed, GetCurrentProcessId());
        }
        let current: Vec<ProcState> = self.rows.iter().map(|row| row.state()).collect();
        if self.sampled {
            for i in 0..ROWS.len() {
                if current[i] != previous[i] {
                    self.process_changed(i, previous[i], current[i]);
                }
            }
        }
        self.sampled = true;
        // Never plot a partial sum when a running process could not be queried.
        let total: Option<f32> = self.rows.iter().filter(|r| r.running).map(|r| r.memory).sum();
        // A new process has CPU time only from its second sample; sum what is known instead
        // of making the whole total unknown for that one sample.
        self.core_cpu = self.rows.iter().filter(|r| r.running).filter_map(|r| r.cpu).reduce(|a, b| a + b);
        self.core_memory_share = match (total, self.total_memory) {
            (Some(mib), Some(total)) if total > 0.0 => Some(mib / total * 100.0),
            _ => None,
        };
        let now = Instant::now();
        self.last_time = local_time();
        self.history.push_back(Sample {
            at: now,
            memory: total,
            cpu: self.core_cpu,
            processes: std::array::from_fn(|i| self.rows[i].cpu),
        });
        while self.history.front().is_some_and(|v| now.duration_since(v.at) > WINDOW) {
            self.history.pop_front();
        }
        let raw = [
            level_at(self.system_cpu, SYSTEM_CPU),
            level_at(self.system_memory, SYSTEM_MEMORY),
            level_at(self.core_cpu, CORE_CPU),
            level_at(self.core_memory_share, CORE_MEMORY),
        ];
        self.update_levels(raw);
    }

    fn update_levels(&mut self, raw: [Level; 4]) {
        for (metric, raw) in Metric::ALL.into_iter().zip(raw) {
            let old = self.levels[metric.index()].level;
            let level = self.levels[metric.index()].update(raw);
            if let Some(old) = old {
                if old != level && old != Level::Unknown && level != Level::Unknown {
                    self.push(EventKind::Level { metric, level });
                }
            }
        }
    }

    fn process_changed(&mut self, i: usize, old: ProcState, new: ProcState) {
        match (old, new) {
            (ProcState::Idle, ProcState::Running) => self.push(EventKind::Started(i)),
            (ProcState::Idle, ProcState::Unreadable) | (ProcState::Running, ProcState::Unreadable) => self.push(EventKind::Unreadable(i)),
            (ProcState::Running, ProcState::Idle) | (ProcState::Unreadable, ProcState::Idle) => self.push(EventKind::Stopped(i)),
            (ProcState::Unreadable, ProcState::Running) => self.push(EventKind::Readable(i)),
            _ => {}
        }
    }

    fn push(&mut self, kind: EventKind) {
        self.events.push_back(Event { time: local_time(), kind });
        while self.events.len() > EVENTS {
            self.events.pop_front();
        }
    }

    fn level(&self, metric: Metric) -> Level {
        self.levels[metric.index()].level.unwrap_or(Level::Unknown)
    }

    fn usage_level(&self) -> Level {
        worst(Metric::ALL.iter().map(|metric| self.level(*metric)))
    }

    fn processes_level(&self) -> Level {
        worst((0..ROWS.len())
            .filter_map(|i| process_health(i, self.rows[i].state()))
            .chain([Metric::CoreCpu, Metric::CoreMemory].into_iter().map(|metric| self.level(metric))))
    }

    fn event_level(kind: &EventKind) -> Level {
        match kind {
            EventKind::Started(_) | EventKind::Readable(_) => Level::Ok,
            EventKind::Stopped(i) => if *i == 0 || *i == 3 { Level::Bad } else { Level::Unknown },
            EventKind::Unreadable(_) => Level::Bad,
            EventKind::Level { level, .. } => *level,
        }
    }

    fn event_text(&self, event: &Event) -> String {
        match &event.kind {
            EventKind::Started(i) => {
                let name = tr(ROWS[*i].0);
                oxelis_i18n::tf("set.monitor.event.start", &[&name])
            }
            EventKind::Stopped(i) => {
                let name = tr(ROWS[*i].0);
                oxelis_i18n::tf("set.monitor.event.stop", &[&name])
            }
            EventKind::Unreadable(i) => {
                let name = tr(ROWS[*i].0);
                oxelis_i18n::tf("set.monitor.event.unreadable", &[&name])
            }
            EventKind::Readable(i) => {
                let name = tr(ROWS[*i].0);
                oxelis_i18n::tf("set.monitor.event.readable", &[&name])
            }
            EventKind::Level { metric, level } => {
                let metric = tr(metric.key());
                let level = level.label();
                oxelis_i18n::tf("set.monitor.event.level", &[&metric, &level])
            }
        }
    }

    fn totals(&self, cpu: bool) -> (String, String) {
        let samples = self.history.iter().map(|v| if cpu { v.cpu } else { v.memory });
        let current = samples.clone().next_back().flatten();
        let peak = samples.flatten().reduce(f32::max);
        let value = |n: Option<f32>| n.map_or_else(|| "—".into(), |n| format!("{n:.1}"));
        (value(current), value(peak))
    }

    pub(super) fn cpu_summary(&self) -> String {
        let (value, peak) = self.totals(true);
        format!("Oxelis CPU  {value}%    {} {peak}%", tr("set.monitor.peak"))
    }

    pub(super) fn footer(&self) -> String {
        let level = worst([self.usage_level(), self.processes_level()]);
        format!("{}    {}      ·      {}", tr("set.monitor.refresh"), time_text(self.last_time), level.label())
    }

    pub(super) fn summary(&self) -> (String, String) {
        let (current, peak) = self.totals(false);
        let overview = format!("{} {current} MiB    {} {peak} MiB", tr("set.monitor.memory"), tr("set.monitor.peak"));
        let mut rows = vec![];
        for ((key, _), row) in ROWS.iter().zip(&self.rows) {
            let (status, cpu, memory) = row.values();
            rows.push(format!("{}    {status}    CPU {cpu}    {memory}", tr(key)));
        }
        (overview, rows.join("\r\n"))
    }

    pub(super) fn events_summary(&self) -> String {
        let mut lines = vec![tr("set.monitor.events")];
        if self.events.is_empty() {
            lines.push(tr("set.monitor.events.empty"));
        } else {
            for event in self.events.iter().rev().take(EVENT_ROWS) {
                lines.push(format!("{}  {}", time_text(event.time), self.event_text(event)));
            }
        }
        lines.join("\r\n")
    }

    fn usage_lines(&self) -> Vec<UsageLine> {
        let percent = |value: Option<f32>, digits: usize| value.map_or_else(|| "—".into(), |v| format!("{v:.digits$}%"));
        let current = self.history.back().and_then(|v| v.memory);
        let core_memory = current.map_or_else(|| "—".into(), |mib| format!("{mib:.1} MiB"));
        vec![
            UsageLine {
                label: Metric::SystemCpu.key(),
                value: percent(self.system_cpu, 1),
                level: self.level(Metric::SystemCpu),
                fill: self.system_cpu.map_or(0.0, |v| (v / 100.0).clamp(0.0, 1.0)),
            },
            UsageLine {
                label: Metric::SystemMemory.key(),
                value: percent(self.system_memory, 0),
                level: self.level(Metric::SystemMemory),
                fill: self.system_memory.map_or(0.0, |v| (v / 100.0).clamp(0.0, 1.0)),
            },
            UsageLine {
                label: Metric::CoreCpu.key(),
                value: percent(self.core_cpu, 1),
                level: self.level(Metric::CoreCpu),
                fill: self.core_cpu.map_or(0.0, |v| (v / 100.0).clamp(0.0, 1.0)),
            },
            UsageLine {
                label: Metric::CoreMemory.key(),
                value: core_memory,
                level: self.level(Metric::CoreMemory),
                fill: self.core_memory_share.map_or(0.0, |v| (v / CORE_MEMORY.1).clamp(0.0, 1.0)),
            },
        ]
    }

    pub(super) fn usage_summary(&self) -> String {
        let mut lines = vec![format!("{}    {}", tr("set.monitor.usage"), self.usage_level().label())];
        for row in self.usage_lines() {
            lines.push(format!("{}    {}    {}", tr(row.label), row.value, row.level.label()));
        }
        lines.join("\r\n")
    }

    pub(super) fn process_summary(&self) -> String {
        let mut lines = vec![format!("{}    {}", tr("set.monitor.process_usage"), self.processes_level().label())];
        for (i, row) in self.rows.iter().enumerate() {
            let (status, _) = process_status(i, row.state());
            let (_, cpu, memory) = row.values();
            lines.push(format!("{}    {}    CPU {}    {} {}", tr(ROWS[i].0), tr(status), cpu, tr("set.monitor.private"), memory));
        }
        lines.join("\r\n")
    }

    pub(super) fn draw_rail(&self, pm: &mut Pixmap, fonts: &mut Fonts, pal: &Pal, kind: Kind, rect: (f32, f32, f32, f32), s: f32) {
        match kind {
            Kind::Events => self.draw_events(pm, fonts, pal, rect, s),
            Kind::Usage => self.draw_usage(pm, fonts, pal, rect, s),
            Kind::ProcessSummary => self.draw_processes(pm, fonts, pal, rect, s),
            _ => {}
        }
    }

    fn draw_events(&self, pm: &mut Pixmap, fonts: &mut Fonts, pal: &Pal, rect: (f32, f32, f32, f32), s: f32) {
        let (x, y, width, _) = rect;
        let left = x + 14.0 * s;
        let right = x + width - 14.0 * s;
        fonts.draw(&tr("set.monitor.events"), left, y + 8.0 * s, 13.0 * s, true, pal.text);
        if self.events.is_empty() {
            fonts.draw(&tr("set.monitor.events.empty"), left, y + 36.0 * s, 12.0 * s, false, pal.sec);
            return;
        }
        for (n, event) in self.events.iter().rev().take(EVENT_ROWS).enumerate() {
            let top = 37.0 + n as f32 * 31.0;
            let time = time_text(event.time);
            let time_w = fonts.width(&time, 10.5 * s, false);
            fonts.draw(&time, left, y + (top + 1.0) * s, 10.5 * s, false, pal.sec);
            let dot_x = left + time_w + 6.0 * s;
            rrect(pm, dot_x, y + (top + 6.0) * s, 6.0 * s, 6.0 * s, 3.0 * s, level_color(pal, Self::event_level(&event.kind)));
            let text_x = dot_x + 10.0 * s;
            let text = self.event_text(event);
            let text = fonts.fit(&text, 11.5 * s, false, (right - text_x).max(0.0));
            fonts.draw(&text, text_x, y + top * s, 11.5 * s, false, pal.text);
        }
    }

    fn draw_usage(&self, pm: &mut Pixmap, fonts: &mut Fonts, pal: &Pal, rect: (f32, f32, f32, f32), s: f32) {
        let (x, y, width, _) = rect;
        let left = x + 14.0 * s;
        let right = x + width - 14.0 * s;
        fonts.draw(&tr("set.monitor.usage"), left, y + 8.0 * s, 14.0 * s, true, pal.text);
        for (i, row) in self.usage_lines().iter().take(2).enumerate() {
            let top = y + (38.0 + i as f32 * 32.0) * s;
            let label = tr(row.label);
            fonts.draw(&label, left, top, 12.0 * s, false, pal.sec);
            let ink = level_color(pal, row.level);
            let end = right - fonts.width(&row.value, 12.0 * s, false);
            fonts.draw(&row.value, end, top, 12.0 * s, false, if matches!(row.level, Level::Bad | Level::Caution) { ink } else { pal.text });
            let start = left + (fonts.width(&tr("set.monitor.usage.system_memory"), 12.0 * s, false) + 10.0 * s).max(72.0 * s);
            let bar = (right - start - 51.0 * s).max(0.0);
            rrect(pm, start, top + 6.0 * s, bar, 5.0 * s, 2.5 * s, pal.border);
            if row.fill > 0.0 {
                rrect(pm, start, top + 6.0 * s, bar * row.fill, 5.0 * s, 2.5 * s, ink);
            }
        }
    }

    fn draw_processes(&self, pm: &mut Pixmap, fonts: &mut Fonts, pal: &Pal, rect: (f32, f32, f32, f32), s: f32) {
        let (x, y, width, _) = rect;
        let left = x + 14.0 * s;
        let right = x + width - 14.0 * s;
        fonts.draw(&tr("set.monitor.process_usage"), left, y + 8.0 * s, 14.0 * s, true, pal.text);
        let total = self.history.back().and_then(|v| v.memory).filter(|v| *v > 0.0);
        let colors = [pal.off, pal.accent, pal.sec, tint(pal.text, pal.sec, 0.2)];
        let mut start = left;
        rrect(pm, left, y + 39.0 * s, right - left, 6.0 * s, 0.0, pal.border);
        for (i, row) in self.rows.iter().enumerate() {
            let top = y + (56.0 + i as f32 * 29.0) * s;
            let share = row.memory.zip(total).map(|(m, t)| (m / t).clamp(0.0, 1.0));
            let percent = share.map_or_else(|| "—".into(), |p| format!("{:.1}%", p * 100.0));
            let end = right - fonts.width(&percent, 12.5 * s, false);
            fonts.draw(&percent, end, top, 12.5 * s, false, pal.text);
            let name = fonts.fit(&tr(ROWS[i].0), 12.5 * s, false, end - left - 24.0 * s);
            fonts.draw(&name, left + 16.0 * s, top, 12.5 * s, false, pal.text);
            rrect(pm, left, top + 5.0 * s, 7.0 * s, 7.0 * s, s, colors[i]);
            if let Some(fraction) = share {
                let width = fraction * (right - left);
                hline(pm, start, y + 39.0 * s, (width - 1.0).max(0.0), 6.0 * s, colors[i]);
                start += width;
            }
        }
    }

    pub(super) fn draw(
        &self,
        pm: &mut Pixmap,
        fonts: &mut Fonts,
        pal: &Pal,
        kind: Kind,
        rect: (f32, f32, f32, f32),
        s: f32,
        pointer: Option<(f32, f32)>,
        details: &mut Vec<(f32, f32, f32, f32, Detail)>,
    ) -> Option<Tip> {
        let (x, y, width, _) = rect;
        let left = x + 20.0 * s;
        let right = x + width - 20.0 * s;
        let span = right - left;
        let right_text = |fonts: &mut Fonts, text: &str, end: f32, top: f32, px: f32, color: Color| {
            let w = fonts.width(text, px * s, false);
            fonts.draw(text, end - w, y + top * s, px * s, false, color);
        };
        if kind == Kind::Processes {
            let wide = span >= 580.0 * s;
            let state_x = left + span * if wide { 0.38 } else { 0.36 };
            let cpu_x = left + span * if wide { 0.65 } else { 0.74 };
            let mem_x = if wide { left + span * 0.83 } else { right };
            let pid_x = left + span * 0.32;
            if wide {
                right_text(fonts, "PID", pid_x, 10.0, 12.0, pal.sec);
                right_text(fonts, &tr("set.monitor.working"), right, 10.0, 12.0, pal.sec);
            }
            fonts.draw(&tr("set.monitor.process"), left, y + 10.0 * s, 12.0 * s, false, pal.sec);
            fonts.draw(&tr("set.monitor.status"), state_x, y + 10.0 * s, 12.0 * s, false, pal.sec);
            right_text(fonts, "CPU", cpu_x, 10.0, 12.0, pal.sec);
            right_text(fonts, &tr("set.monitor.private"), mem_x, 10.0, 12.0, pal.sec);
            let mut zones = Vec::with_capacity(ROWS.len());
            for i in 0..ROWS.len() {
                let top = 36.0 + i as f32 * 49.0;
                zones.push((left, y + top * s, span, 49.0 * s, Detail::Row(i)));
            }
            let hover = pointer.and_then(|pointer| detail_at(&zones, pointer));
            details.extend(zones);
            for (i, ((key, icon), row)) in ROWS.iter().zip(&self.rows).enumerate() {
                let top = 36.0 + i as f32 * 49.0;
                if hover == Some(Detail::Row(i)) {
                    rrect(pm, left, y + (top + 2.0) * s, span, 45.0 * s, 5.0 * s, pal.hover);
                }
                let (status, cpu, memory) = row.values();
                if wide {
                    let pid = if row.running { row.pid.to_string() } else { "—".into() };
                    let working = row.working.map_or_else(|| "—".into(), |m| format!("{m:.1} MiB"));
                    right_text(fonts, &pid, pid_x, top + 15.0, 12.5, pal.sec);
                    right_text(fonts, &working, right, top + 15.0, 13.0, pal.text);
                }
                hline(pm, left, (y + top * s).round(), span, 1.0, pal.border);
                fonts.draw(icon, left, y + (top + 15.0) * s, 15.0 * s, false, pal.sec);
                let name_w = if wide { pid_x - 56.0 * s } else { state_x };
                let name = fonts.fit(&tr(key), 13.0 * s, false, name_w - left - 28.0 * s);
                fonts.draw(&name, left + 24.0 * s, y + (top + 16.0) * s, 13.0 * s, false, pal.text);
                let level = process_status(i, row.state()).1;
                rrect(pm, state_x, y + (top + 22.0) * s, 6.0 * s, 6.0 * s, 3.0 * s, level_color(pal, level));
                let status = fonts.fit(&status, 12.5 * s, false, cpu_x - state_x - 65.0 * s);
                fonts.draw(&status, state_x + 13.0 * s, y + (top + 16.0) * s, 12.5 * s, false, pal.sec);
                let high = row.cpu.is_some_and(|v| v >= CORE_CPU.0) && matches!(self.level(Metric::CoreCpu), Level::Caution | Level::Bad);
                let ink = if high { level_color(pal, self.level(Metric::CoreCpu)) } else { pal.text };
                if high {
                    hline(pm, x + s, y + (top + 6.0) * s, 3.0 * s, 37.0 * s, ink);
                }
                let spark_w = cpu_x - state_x - fonts.width(&status, 12.5 * s, false) - 78.0 * s;
                if wide && spark_w > 28.0 * s && row.cpu.is_some() {
                    let peak = self.history.iter().rev().take(30).filter_map(|v| v.processes[i]).fold(1.0, f32::max);
                    let mut path = PathBuilder::new();
                    let mut connected = false;
                    for (index, sample) in self.history.iter().rev().take(30).enumerate() {
                        if let Some(v) = sample.processes[i] {
                            let u = cpu_x - 54.0 * s - index as f32 * spark_w / 29.0;
                            let v = y + (top + 33.0 - 18.0 * v / peak) * s;
                            if connected { path.line_to(u, v); } else { path.move_to(u, v); }
                            connected = true;
                        } else {
                            connected = false;
                        }
                    }
                    if let Some(path) = path.finish() {
                        let mut paint = Paint::default();
                        paint.set_color(if high { ink } else { pal.sec });
                        let stroke = tiny_skia::Stroke { width: 1.4 * s, ..Default::default() };
                        pm.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
                    }
                }
                right_text(fonts, &cpu, cpu_x, top + 15.0, 13.0, ink);
                right_text(fonts, &memory, mem_x, top + 15.0, 13.0, pal.text);
            }
            let hover = match hover {
                Some(Detail::Row(i)) => Some(i),
                _ => None,
            };
            return hover.map(|i| Tip {
                anchor: (left + span * 0.5, y + (36.0 + i as f32 * 49.0) * s),
                lines: self.rows[i].detail(),
                side: TipSide::Above,
            });
        }
        let cpu = kind == Kind::CpuChart;
        let (current, peak) = self.totals(cpu);
        let (unit, title, metric) = if cpu {
            ("%", tr("set.monitor.usage.core_cpu"), Metric::CoreCpu)
        } else {
            ("MiB", tr("set.monitor.private"), Metric::CoreMemory)
        };
        let ink = if cpu { tint(pal.text, pal.sec, 0.3) } else if pal.accent == c(149, 179, 255) { c(96, 138, 255) } else { pal.accent };
        let level = self.level(metric);
        let number = if matches!(level, Level::Caution | Level::Bad) { level_color(pal, level) } else { pal.text };
        fonts.draw(&title, left, y + 13.0 * s, 13.0 * s, true, pal.text);
        let peak_label = format!("{} {peak} {unit}", tr("set.monitor.short_peak"));
        let peak_width = fonts.width(&peak_label, 12.0 * s, false);
        let px = if fonts.width(&current, 28.0 * s, true) + 36.0 * s > span { 21.0 } else { 28.0 };
        fonts.draw(&current, left, y + 33.0 * s, px * s, true, number);
        let unit_x = left + fonts.width(&current, px * s, true) + 5.0 * s;
        fonts.draw(unit, unit_x, y + (33.0 + (px - 13.0)) * s, 13.0 * s, false, pal.sec);
        if unit_x + 36.0 * s + peak_width < right {
            right_text(fonts, &peak_label, right, 49.0, 12.0, pal.sec);
        } else if fonts.width(&title, 13.0 * s, true) + peak_width + 6.0 * s < span {
            right_text(fonts, &peak_label, right, 14.0, 12.0, pal.sec);
        }

        let Some(now) = self.history.back().map(|v| v.at) else { return None };
        let sample_at = |i: usize| if cpu { self.history[i].cpu } else { self.history[i].memory };
        let (floor, ceiling) = chart_range((0..self.history.len()).filter_map(sample_at), cpu);
        let bottom = y + 174.0 * s;
        let chart_h = 94.0 * s;
        let top = bottom - chart_h;
        let plot_y = |v: f32| bottom - chart_h * ((v - floor) / (ceiling - floor)).clamp(0.0, 1.0);
        let tick = |v: f32| if cpu { format!("{v:.1}%") } else { format!("{v:.0}") };
        let left = left + fonts.width(&tick(ceiling), 11.0 * s, false) + 9.0 * s;
        let span = right - left;
        for i in 0..=2 {
            let line_y = (bottom - chart_h * i as f32 / 2.0).round();
            hline(pm, left, line_y, span, 1.0, pal.border);
        }
        for value in [floor, ceiling] {
            right_text(fonts, &tick(value), left - 8.0 * s, (plot_y(value) - y) / s - 7.0, 11.0, pal.sec);
        }
        let since = oxelis_i18n::tf("set.monitor.since", &[&WINDOW.as_secs()]);
        fonts.draw(&since, left, bottom + 8.0 * s, 11.5 * s, false, pal.sec);
        right_text(fonts, &tr("set.monitor.now"), right, 182.0, 11.5, pal.sec);
        if span > 180.0 * s {
            let mid = oxelis_i18n::tf("set.monitor.since", &[&(WINDOW.as_secs() / 2)]);
            let mid_x = left + (span - fonts.width(&mid, 11.5 * s, false)) / 2.0;
            fonts.draw(&mid, mid_x, bottom + 8.0 * s, 11.5 * s, false, pal.sec);
        }
        let xs: Vec<f32> = self.history.iter().map(|v| chart_x(now.duration_since(v.at), right, span)).collect();
        let mut zones = Vec::with_capacity(xs.len());
        for i in 0..xs.len() {
            let zone_left = if i == 0 { (xs[0] - 4.0 * s).max(left) } else { (xs[i - 1] + xs[i]) / 2.0 };
            let zone_right = if i + 1 == xs.len() { right } else { (xs[i] + xs[i + 1]) / 2.0 };
            if zone_right > zone_left {
                zones.push((zone_left, top, zone_right - zone_left, chart_h, Detail::Chart(cpu, i)));
            }
        }
        let hover = pointer.and_then(|pointer| detail_at(&zones, pointer));
        details.extend(zones);
        let hovered = match hover {
            Some(Detail::Chart(_, i)) => Some(i),
            _ => None,
        };
        if let Some(i) = hovered {
            if let Some(rect) = SRect::from_xywh(xs[i].round(), top, s.max(1.0), chart_h) {
                let mut paint = Paint::default();
                paint.set_color(tint(pal.card, pal.accent, 0.35));
                pm.fill_rect(rect, &paint, Transform::identity(), None);
            }
        }
        let mut previous = None;
        for (i, &px) in xs.iter().enumerate() {
            let Some(value) = sample_at(i) else {
                previous = None;
                continue;
            };
            let py = plot_y(value);
            if let Some((x0, y0)) = previous {
                // Filled quads reuse the card rasterizer, even on near-vertical steps.
                let (dx, dy): (f32, f32) = (px - x0, py - y0);
                let length = (dx * dx + dy * dy).sqrt().max(0.1);
                let (nx, ny) = (s * dy / length, s * dx / length);
                for (points, color, smooth) in [
                    ([(x0, bottom), (x0, y0), (px, py), (px, bottom)], tint(pal.card, ink, 0.12), false),
                    ([(x0 + nx, y0 - ny), (px + nx, py - ny), (px - nx, py + ny), (x0 - nx, y0 + ny)], ink, true),
                ] {
                    let mut path = PathBuilder::new();
                    path.move_to(points[0].0, points[0].1);
                    for &(u, v) in &points[1..] {
                        path.line_to(u, v);
                    }
                    path.close();
                    if let Some(path) = path.finish() {
                        let mut paint = Paint::default();
                        paint.set_color(color);
                        paint.anti_alias = smooth;
                        pm.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
                    }
                }
            }
            previous = Some((px, py));
        }
        if let Some((px, py)) = previous {
            for (r, color) in [(6.0, tint(pal.card, ink, 0.2)), (3.0, ink)] {
                rrect(pm, px - r * s, py - r * s, 2.0 * r * s, 2.0 * r * s, r * s, color);
            }
        }
        if let Some(i) = hovered {
            if let Some(value) = sample_at(i) {
                let (px, py) = (xs[i], plot_y(value));
                for (r, color) in [(5.0, tint(pal.card, ink, 0.2)), (4.0, ink)] {
                    rrect(pm, px - r * s, py - r * s, 2.0 * r * s, 2.0 * r * s, r * s, color);
                }
            }
        }
        hovered.map(|i| {
            let time = self.history[i].at;
            let sample = sample_at(i);
            let seconds = now.duration_since(time).as_secs_f32().round() as u32;
            let reading = sample.map_or_else(|| "—".into(), |v| format!("{v:.1} {unit}"));
            let py = sample.map_or(bottom, plot_y);
            Tip {
                anchor: (xs[i], py),
                lines: vec![
                    oxelis_i18n::tf("set.monitor.since", &[&seconds]),
                    format!("{title}: {reading}"),
                ],
                side: TipSide::Above,
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chart_uses_a_fixed_minute_even_at_startup() {
        assert_eq!(chart_x(Duration::ZERO, 320.0, 300.0), 320.0);
        assert_eq!(chart_x(Duration::from_secs(1), 320.0, 300.0), 315.0);
        assert_eq!(chart_x(WINDOW, 320.0, 300.0), 20.0);
    }

    #[test]
    fn chart_range_shows_small_changes_without_amplifying_idle_noise() {
        assert_eq!(chart_range([110.0, 110.3].into_iter(), false), (109.0, 111.0));
        assert_eq!(chart_range([0.0, 0.1].into_iter(), true), (0.0, 0.5));
        assert_eq!(chart_range([100.0].into_iter(), true), (0.0, 100.0));
        assert_eq!(chart_range(std::iter::empty(), false), (0.0, 1.0));
    }

    #[test]
    fn chart_peaks_ignore_missing_readings_without_filling_the_current_value() {
        let mut monitor = Monitor::default();
        for (memory, cpu) in [(Some(12.0), None), (Some(8.0), Some(3.5)), (None, Some(1.0))] {
            monitor.history.push_back(Sample { at: Instant::now(), memory, cpu, processes: [None; ROWS.len()] });
        }
        assert_eq!(monitor.totals(false), ("—".into(), "12.0".into()));
        assert_eq!(monitor.totals(true), ("1.0".into(), "3.5".into()));
    }

    #[test]
    fn cpu_requires_two_samples_of_the_same_process() {
        assert_eq!(cpu_delta(None, Some((1, 42)), Some(100)), None);
        assert_eq!(cpu_delta(Some((1, 42)), Some((2, 56)), Some(100)), None);
        assert_eq!(cpu_delta(Some((1, 42)), Some((1, 56)), Some(0)), None);
        assert_eq!(cpu_delta(Some((1, 42)), Some((1, 56)), Some(100)), Some(14.0));
    }

    #[test]
    fn levels_need_two_samples_and_recover_the_same_way() {
        let mut stable = Stable::default();
        assert_eq!(stable.update(Level::Ok), Level::Ok);
        assert_eq!(stable.update(Level::Bad), Level::Ok);
        assert_eq!(stable.update(Level::Caution), Level::Ok);
        assert_eq!(stable.update(Level::Caution), Level::Caution);
        assert_eq!(stable.update(Level::Ok), Level::Caution);
        assert_eq!(stable.update(Level::Ok), Level::Ok);
        let mut stable = Stable::default();
        assert_eq!(stable.update(Level::Unknown), Level::Unknown);
        assert_eq!(stable.update(Level::Ok), Level::Ok);
    }

    #[test]
    fn a_missing_reading_is_unknown_at_once() {
        let mut stable = Stable::default();
        assert_eq!(stable.update(Level::Ok), Level::Ok);
        assert_eq!(stable.update(Level::Unknown), Level::Unknown);
        assert_eq!(stable.update(Level::Ok), Level::Ok);
    }

    #[test]
    fn a_confirmed_level_change_is_logged_once() {
        let mut monitor = Monitor::default();
        monitor.update_levels([Level::Ok; 4]);
        let caution = [Level::Ok, Level::Ok, Level::Ok, Level::Caution];
        monitor.update_levels(caution);
        assert!(monitor.events.is_empty());
        monitor.update_levels(caution);
        assert_eq!(monitor.events.len(), 1);
        assert!(matches!(monitor.events[0].kind, EventKind::Level { metric: Metric::CoreMemory, level: Level::Caution }));
        monitor.update_levels([Level::Ok; 4]);
        assert_eq!(monitor.events.len(), 1);
        monitor.update_levels([Level::Ok; 4]);
        assert_eq!(monitor.events.len(), 2);
        assert!(matches!(monitor.events[1].kind, EventKind::Level { metric: Metric::CoreMemory, level: Level::Ok }));
    }

    #[test]
    fn threshold_edges_and_worst_level() {
        assert_eq!(level_at(None, SYSTEM_CPU), Level::Unknown);
        assert_eq!(level_at(Some(69.9), SYSTEM_CPU), Level::Ok);
        assert_eq!(level_at(Some(70.0), SYSTEM_CPU), Level::Caution);
        assert_eq!(level_at(Some(90.0), SYSTEM_CPU), Level::Bad);
        assert_eq!(worst([Level::Ok]), Level::Ok);
        assert_eq!(worst([Level::Ok, Level::Unknown]), Level::Unknown);
        assert_eq!(worst([Level::Unknown, Level::Caution]), Level::Caution);
        assert_eq!(worst([Level::Caution, Level::Bad]), Level::Bad);
    }

    #[test]
    fn idle_worker_is_fine_but_a_missing_tray_is_not() {
        assert_eq!(process_status(1, ProcState::Idle), ("set.monitor.idle", Level::Unknown));
        assert_eq!(process_status(0, ProcState::Idle), ("set.monitor.level.bad", Level::Bad));
        assert_eq!(process_health(1, ProcState::Idle), None);
        assert_eq!(process_health(0, ProcState::Idle), Some(Level::Bad));
        assert_eq!(process_health(1, ProcState::Running), Some(Level::Ok));
        assert_eq!(process_health(1, ProcState::Unreadable), Some(Level::Bad));
    }

    #[test]
    fn observed_process_changes_become_events_and_the_log_has_a_cap() {
        let mut monitor = Monitor::default();
        monitor.process_changed(1, ProcState::Idle, ProcState::Running);
        monitor.process_changed(1, ProcState::Running, ProcState::Unreadable);
        monitor.process_changed(1, ProcState::Unreadable, ProcState::Running);
        monitor.process_changed(1, ProcState::Running, ProcState::Idle);
        let kinds: Vec<EventKind> = monitor.events.iter().map(|e| e.kind.clone()).collect();
        assert_eq!(kinds, vec![EventKind::Started(1), EventKind::Unreadable(1), EventKind::Readable(1), EventKind::Stopped(1)]);
        assert_eq!(Monitor::event_level(&EventKind::Stopped(1)), Level::Unknown);
        assert_eq!(Monitor::event_level(&EventKind::Stopped(0)), Level::Bad);
        for _ in 0..EVENTS + 3 {
            monitor.push(EventKind::Started(1));
        }
        assert_eq!(monitor.events.len(), EVENTS);
    }
}
