use std::collections::BTreeMap;

pub const RESIDENT_NOTE: &str = "Resident total may count shared RAM in multiple processes.";
pub const HEAP_NOTE: &str = "JS heap is a partial estimate and may be shared.";
pub const SUSPENSION_NOTE: &str = "Suspended pages reload when selected.";

pub fn mib(bytes: u64) -> String {
    format!("{:.1} MiB", bytes as f64 / (1024.0 * 1024.0))
}

#[derive(Clone, Copy, Default)]
pub struct TabHeap {
    pub primary: Option<u64>,
    pub secondary: Option<u64>,
}

impl TabHeap {
    pub fn largest(self) -> Option<u64> {
        self.primary.max(self.secondary)
    }

    pub fn label(self) -> String {
        match (self.primary, self.secondary) {
            (Some(left), Some(right)) => format!("{} / {}", mib(left), mib(right)),
            (Some(bytes), None) | (None, Some(bytes)) => mib(bytes),
            (None, None) => "Heap unavailable".into(),
        }
    }
}

pub fn process_summary() -> String {
    let root = std::process::id();
    let processes = processes();
    let Some((_, name)) = processes.get(&root) else {
        return "Resident memory unavailable".into();
    };
    let mut children = BTreeMap::<u32, Vec<u32>>::new();
    for (&pid, (parent, executable)) in &processes {
        if executable == name && pid != root {
            children.entry(*parent).or_default().push(pid);
        }
    }
    let mut pending = vec![root];
    let mut count = 0;
    let mut total = 0u64;
    while let Some(pid) = pending.pop() {
        if let Some(descendants) = children.remove(&pid) {
            pending.extend(descendants);
        }
        if let Some(bytes) = resident(pid) {
            total = total.saturating_add(bytes);
            count += 1;
        }
    }
    if count == 0 {
        "Resident memory unavailable".into()
    } else {
        format!(
            "{} resident · {} {}",
            mib(total),
            count,
            if count == 1 { "process" } else { "processes" }
        )
    }
}

#[cfg(target_os = "linux")]
fn processes() -> BTreeMap<u32, (u32, String)> {
    std::fs::read_dir("/proc")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let pid = entry.file_name().to_str()?.parse().ok()?;
            let stat = std::fs::read_to_string(entry.path().join("stat")).ok()?;
            let (_, fields) = stat.rsplit_once(')')?;
            let parent = fields.split_whitespace().nth(1)?.parse().ok()?;
            let (_, name) = stat[..stat.rfind(')')?].split_once('(')?;
            Some((pid, (parent, name.to_owned())))
        })
        .collect()
}

#[cfg(target_os = "linux")]
fn resident(pid: u32) -> Option<u64> {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    let value = status
        .lines()
        .find_map(|line| line.strip_prefix("VmRSS:"))?;
    value
        .split_whitespace()
        .next()?
        .parse::<u64>()
        .ok()?
        .checked_mul(1024)
}

#[cfg(windows)]
fn processes() -> BTreeMap<u32, (u32, String)> {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, INVALID_HANDLE_VALUE},
        System::Diagnostics::ToolHelp::*,
    };
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return BTreeMap::new();
        }
        let mut processes = BTreeMap::new();
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut next = Process32FirstW(snapshot, &mut entry);
        while next != 0 {
            let len = entry
                .szExeFile
                .iter()
                .position(|unit| *unit == 0)
                .unwrap_or(entry.szExeFile.len());
            processes.insert(
                entry.th32ProcessID,
                (
                    entry.th32ParentProcessID,
                    String::from_utf16_lossy(&entry.szExeFile[..len]).to_ascii_lowercase(),
                ),
            );
            next = Process32NextW(snapshot, &mut entry);
        }
        CloseHandle(snapshot);
        processes
    }
}

#[cfg(windows)]
fn resident(pid: u32) -> Option<u64> {
    use windows_sys::Win32::{
        Foundation::CloseHandle,
        System::{
            ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
            Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
        },
    };
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return None;
        }
        let mut counters = PROCESS_MEMORY_COUNTERS::default();
        let status = K32GetProcessMemoryInfo(
            process,
            &mut counters,
            size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        );
        CloseHandle(process);
        (status != 0).then_some(counters.WorkingSetSize as u64)
    }
}
