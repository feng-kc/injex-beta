//! 系统调用后端：平台相关代码集中在此，解释器 / IR 层不感知具体 OS。

pub(crate) mod platform;

/// 当前平台的系统调用实现；`lib.rs` 的公开 API 只通过此入口委派。
pub(crate) use platform::current as sys;
