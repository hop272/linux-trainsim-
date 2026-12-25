//! Real in-memory byte counts for the Open World holders, printed at Route
//! ready and again after 10 km of driving. Counts use vec capacities (the
//! bytes actually allocated), not element estimates.

use bevy::image::Image;
use bevy::mesh::{Indices, Mesh};
use bevy::prelude::Resource;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;

#[derive(Resource, Default)]
pub struct OwMemoryLog {
    pub ready_logged: bool,
    pub ten_km_logged: bool,
    pub playing_frames: u32,
    /// Highest RSS/peak RSS seen by the optional OW_MEM_TRACE sampler.
    pub trace_peak_rss: u64,
    pub trace_peak_hwm: u64,
}

/// Total bytes of GPU-side mesh slab buffers in the render world, sampled each
/// render frame by the Open World render plugin.
pub static RENDER_MESH_BYTES: AtomicUsize = AtomicUsize::new(0);

#[cfg(target_env = "gnu")]
unsafe extern "C" {
    fn mallopt(param: i32, value: i32) -> i32;
    fn malloc_trim(pad: usize) -> i32;
}

/// Keep large transient allocations (chunk mesh buffers, BVH rebuild arrays)
/// on their own mmap mappings so the C allocator returns them to the OS as
/// soon as a chunk is installed or dropped. Without this glibc raises its
/// dynamic mmap threshold and keeps freed hundreds-of-MiB buffers in its heap
/// for the whole drive.
pub fn tune_allocator() {
    #[cfg(target_env = "gnu")]
    unsafe {
        const M_TRIM_THRESHOLD: i32 = -1;
        const M_MMAP_THRESHOLD: i32 = -3;
        const M_ARENA_MAX: i32 = -8;
        mallopt(M_MMAP_THRESHOLD, 256 * 1024);
        mallopt(M_TRIM_THRESHOLD, 256 * 1024);
        mallopt(M_ARENA_MAX, 6);
    }
}

/// Release free heap pages back to the OS after chunks leave the window.
pub fn trim_heap() {
    #[cfg(target_env = "gnu")]
    unsafe {
        malloc_trim(0);
    }
}

pub fn vec_bytes<T>(v: &Vec<T>) -> usize {
    v.capacity() * std::mem::size_of::<T>()
}

pub fn arc_vec_bytes<T>(arc: &Arc<Vec<T>>) -> usize {
    arc.capacity() * std::mem::size_of::<T>()
}

pub fn string_bytes(s: &String) -> usize {
    s.capacity()
}

pub fn mesh_bytes(mesh: &Mesh) -> usize {
    let mut bytes = 0usize;
    if let Ok(attrs) = mesh.try_attributes() {
        for (attr, values) in attrs {
            bytes += values.len() * attr.format.size() as usize;
        }
    }
    if let Ok(Some(indices)) = mesh.try_indices_option() {
        bytes += match indices {
            Indices::U16(v) => v.capacity() * 2,
            Indices::U32(v) => v.capacity() * 4,
        };
    }
    bytes
}

pub fn image_bytes(image: &Image) -> usize {
    image.data.as_ref().map_or(0, |d| d.capacity())
}

/// (resident set, peak resident set) in bytes from /proc/self/status.
pub fn rss_bytes() -> (u64, u64) {
    let mut rss = 0u64;
    let mut hwm = 0u64;
    if let Ok(text) = std::fs::read_to_string("/proc/self/status") {
        for line in text.lines() {
            if let Some(rest) = line.strip_prefix("VmRSS:") {
                rss = rest
                    .split_whitespace()
                    .next()
                    .and_then(|v| v.parse::<u64>().ok())
                    .unwrap_or(0)
                    * 1024;
            } else if let Some(rest) = line.strip_prefix("VmHWM:") {
                hwm = rest
                    .split_whitespace()
                    .next()
                    .and_then(|v| v.parse::<u64>().ok())
                    .unwrap_or(0)
                    * 1024;
            }
        }
    }
    (rss, hwm)
}

pub fn format_bytes(bytes: usize) -> String {
    if bytes >= 1024 * 1024 * 1024 {
        format!("{:.2} GiB", bytes as f64 / (1024.0 * 1024.0 * 1024.0))
    } else if bytes >= 1024 * 1024 {
        format!("{:.1} MiB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}
