use serde::{Deserialize, Serialize};

use crate::device::DeviceTarget;

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct ProcessInfo {
    pub pid: u32,
    pub name: String,
    pub user: Option<String>,
    pub state: Option<String>,
    pub cpu_percent: Option<f32>,
    pub memory_percent: Option<f32>,
    pub resident_memory_kib: Option<u64>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct ProcessSnapshot {
    pub target: DeviceTarget,
    pub processes: Vec<ProcessInfo>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct PerformanceMetrics {
    pub cpu_usage_percent: Option<f32>,
    pub load_average_1m: Option<f32>,
    pub memory_total_kib: Option<u64>,
    pub memory_available_kib: Option<u64>,
    pub storage_total_kib: Option<u64>,
    pub storage_used_kib: Option<u64>,
    pub battery_percent: Option<u8>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct PerformanceSnapshot {
    pub target: DeviceTarget,
    pub metrics: PerformanceMetrics,
}
