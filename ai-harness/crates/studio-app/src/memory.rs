//! Release allocator caches left by one-time OBS/plugin/device discovery.
//! This decommits unused heap pages; it never evicts live working-set pages.
use serde_json::{json, Value};
static STARTUP: std::sync::OnceLock<Value> = std::sync::OnceLock::new();
pub fn optimize_startup() {
    STARTUP.get_or_init(|| {
        #[cfg(windows)] unsafe {
            use std::ffi::c_void;
            #[repr(C)] struct Summary {size:u32,allocated:usize,committed:usize,reserved:usize,maximum:usize}
            #[repr(C)] struct Options {version:u32,flags:u32}
            #[link(name="kernel32")] extern "system" {
                fn GetProcessHeaps(count:u32,heaps:*mut *mut c_void)->u32;
                fn HeapSummary(heap:*mut c_void,flags:u32,summary:*mut Summary)->i32;
                fn HeapSetInformation(heap:*mut c_void,class:u32,info:*mut c_void,length:usize)->i32;
            }
            fn summary()->Value {
                unsafe {
                    let mut heaps=[std::ptr::null_mut();256];let count=GetProcessHeaps(256,heaps.as_mut_ptr()).min(256);
                    let (mut allocated,mut committed,mut reserved)=(0,0,0);
                    for heap in &heaps[..count as usize] {
                        let mut s=Summary{size:std::mem::size_of::<Summary>() as u32,allocated:0,committed:0,reserved:0,maximum:0};
                        if HeapSummary(*heap,0,&mut s)!=0 {allocated+=s.allocated;committed+=s.committed;reserved+=s.reserved;}
                    }
                    json!({"heaps":count,"allocated_bytes":allocated,"committed_bytes":committed,"reserved_bytes":reserved})
                }
            }
            let before=summary();let mut options=Options{version:1,flags:0};let start=std::time::Instant::now();
            let ok=HeapSetInformation(std::ptr::null_mut(),3,(&mut options as *mut Options).cast(),std::mem::size_of::<Options>())!=0;
            json!({"method":"HeapOptimizeResources; unused LFH caches only","succeeded":ok,"duration_us":start.elapsed().as_micros(),"before":before,"after":summary()})
        }
        #[cfg(not(windows))] {json!({"method":"Platform allocator defaults"})}
    });
}
pub fn profile() -> Value {
    STARTUP.get().cloned().unwrap_or(Value::Null)
}
