use std::ffi::{c_char, c_void};
#[link(name = "dl")]
unsafe extern "C" {
    fn dlopen(name: *const c_char, flags: i32) -> *mut c_void;
    fn dlerror() -> *const c_char;
    fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
}
fn main() {
    unsafe {
        let handle = dlopen(c"libcuda.so.1".as_ptr(), 2);
        if handle.is_null() {
            panic!("{:?}", std::ffi::CStr::from_ptr(dlerror()))
        }
        let init = dlsym(handle, c"cuInit".as_ptr());
        assert!(!init.is_null());
        let init: unsafe extern "C" fn(u32) -> i32 = std::mem::transmute(init);
        assert_eq!(init(0), 0);
    }
}
