//! ToanWood guitar processor. The DSP and preset reader have no audio-device
//! dependency, so the same path can be tested and rendered without hardware.
#[cfg(not(target_arch = "wasm32"))]
pub mod analysis;
#[cfg(not(target_arch = "wasm32"))]
pub mod audio;
pub mod effects;
pub mod graph;
pub mod preset;
pub mod wav;

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
pub const SAMPLE_RATE: u32 = 48_000;
pub const BLOCK: usize = 128;

#[cfg(test)]
pub(crate) mod allocation_test {
    use std::{
        alloc::{GlobalAlloc, Layout, System},
        cell::Cell,
    };
    thread_local! {
        static WATCH: Cell<bool> = const { Cell::new(false) };
        static COUNT: Cell<usize> = const { Cell::new(0) };
    }
    pub struct Tracking;
    fn record() {
        let _ = WATCH.try_with(|watch| {
            if watch.get() {
                let _ = COUNT.try_with(|count| count.set(count.get() + 1));
            }
        });
    }
    // SAFETY: allocation is always delegated unchanged to the system allocator.
    unsafe impl GlobalAlloc for Tracking {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            record();
            unsafe { System.alloc(layout) }
        }
        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            record();
            unsafe { System.dealloc(ptr, layout) }
        }
        unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
            record();
            unsafe { System.realloc(ptr, layout, size) }
        }
    }
    #[global_allocator]
    static ALLOCATOR: Tracking = Tracking;
    pub fn measure(f: impl FnOnce()) -> usize {
        COUNT.with(|v| v.set(0));
        WATCH.with(|v| v.set(true));
        f();
        WATCH.with(|v| v.set(false));
        COUNT.with(Cell::get)
    }
}
