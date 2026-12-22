//! 设备列表对账、显式选择，以及带 generation 校验的概览加载。

mod overview;
mod registry;

pub use overview::load_overview;
pub use registry::DeviceRegistry;
