//! Data collection: sysinfo for processes (cross-platform), Linux `/proc` for
//! cgroups and PSS, desktop entries from the XDG dirs. Cgroups are read once
//! per process (cached by pid + start time) to keep the sampler cheap.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::Instant;

use anyhow::{Result, anyhow};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, Signal, System, UpdateKind};

use super::group::{DesktopIndex, Proc, cgroup_path};

pub struct Sampler {
    sys: System,
    cg: HashMap<(u32, u64), Option<String>>,
    pub desk: DesktopIndex,
    last: Instant,
    pub ncpu: usize,
    pub total_mem: u64,
    me: u32,
}

fn refresh_kind() -> ProcessRefreshKind {
    ProcessRefreshKind::nothing()
        .without_tasks()
        .with_cpu()
        .with_memory()
        .with_disk_usage()
        .with_exe(UpdateKind::OnlyIfNotSet)
}

fn read_cgroup(pid: u32) -> Option<String> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let s = std::fs::read_to_string(format!("/proc/{pid}/cgroup")).ok()?;
    cgroup_path(&s)
}

/// PSS in bytes (Linux only; `None` elsewhere or without permission).
pub fn pss(pid: u32) -> Option<u64> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let s = std::fs::read_to_string(format!("/proc/{pid}/smaps_rollup")).ok()?;
    super::group::parse_pss(&s)
}

fn desktop_dirs() -> Vec<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let data_home = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| home.as_ref().map(|h| h.join(".local/share")));
    let mut v: Vec<PathBuf> = data_home.into_iter().collect();
    if let Some(h) = &home {
        v.push(h.join(".local/share/flatpak/exports/share"));
    }
    v.push("/var/lib/flatpak/exports/share".into());
    let dirs = std::env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    v.extend(dirs.split(':').map(PathBuf::from));
    v.into_iter().map(|d| d.join("applications")).collect()
}

pub fn load_desktop() -> DesktopIndex {
    let mut d = DesktopIndex::default();
    let mut seen = HashSet::new();
    for dir in desktop_dirs() {
        if !seen.insert(dir.clone()) {
            continue;
        }
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in rd.flatten() {
            let path = e.path();
            let Some(id) = path
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(|n| n.strip_suffix(".desktop"))
            else {
                continue;
            };
            if let Ok(s) = std::fs::read_to_string(&path) {
                d.add(id, &s);
            }
        }
    }
    d
}

impl Sampler {
    pub fn new() -> Result<Self> {
        let mut sys = System::new().map_err(|e| anyhow!("sysinfo: {e:?}"))?;
        sys.refresh_memory();
        sys.refresh_processes_specifics(ProcessesToUpdate::All, true, refresh_kind());
        Ok(Self {
            total_mem: sys.total_memory(),
            sys,
            cg: HashMap::new(),
            desk: load_desktop(),
            last: Instant::now(),
            ncpu: std::thread::available_parallelism().map_or(1, |n| n.get()),
            me: std::process::id(),
        })
    }

    /// Refresh and return every process; `io` is bytes/s since the last call.
    pub fn sample(&mut self) -> Vec<Proc> {
        self.sys
            .refresh_processes_specifics(ProcessesToUpdate::All, true, refresh_kind());
        let dt = self.last.elapsed().as_secs_f64().max(0.05);
        self.last = Instant::now();
        let mut live = HashSet::with_capacity(self.sys.processes().len());
        let mut out = Vec::with_capacity(self.sys.processes().len());
        for (pid, p) in self.sys.processes() {
            let pid = pid.as_u32();
            let k = (pid, p.start_time());
            live.insert(k);
            let cgroup = self.cg.entry(k).or_insert_with(|| read_cgroup(pid)).clone();
            let du = p.disk_usage();
            out.push(Proc {
                pid,
                ppid: p.parent().map(Pid::as_u32),
                name: p.name().to_string_lossy().into_owned(),
                exe: p.exe().map(|e| e.to_string_lossy().into_owned()),
                cgroup,
                cpu: p.cpu_usage(),
                rss: p.memory(),
                io: ((du.read_bytes + du.written_bytes) as f64 / dt) as u64,
            });
        }
        self.cg.retain(|k, _| live.contains(k));
        out
    }

    /// Signal `pids` (never ourselves): SIGTERM, or SIGKILL with `force`.
    /// Returns how many were still alive.
    pub fn signal(&self, pids: &[u32], force: bool) -> usize {
        pids.iter()
            .filter(|&&p| p != self.me)
            .filter_map(|&p| self.sys.process(Pid::from_u32(p)))
            .map(|p| {
                if force || p.kill_with(Signal::Term).is_none() {
                    p.kill();
                }
            })
            .count()
    }
}
