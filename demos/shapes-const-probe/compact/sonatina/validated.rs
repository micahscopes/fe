use std::{fs, path::Path};
unsafe extern "C" {
    fn spvContextCreate(env: i32) -> *mut std::ffi::c_void;
    fn spvContextDestroy(ctx: *mut std::ffi::c_void);
    fn spvValidateBinary(
        ctx: *mut std::ffi::c_void,
        words: *const u32,
        n: usize,
        diagnostic: *mut *mut std::ffi::c_void,
    ) -> i32;
    fn spvDiagnosticPrint(diag: *mut std::ffi::c_void) -> i32;
    fn spvDiagnosticDestroy(diag: *mut std::ffi::c_void);
}

pub fn validated(file: &Path) -> Vec<u32> {
    let bytes = fs::read(file).unwrap();
    assert_eq!(bytes.len() % 4, 0);
    let words: Vec<_> = bytes
        .chunks_exact(4)
        .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
        .collect();
    unsafe {
        let ctx = spvContextCreate(18); // SPV_ENV_VULKAN_1_1
        assert!(!ctx.is_null());
        let mut diag = std::ptr::null_mut();
        let status = spvValidateBinary(ctx, words.as_ptr(), words.len(), &mut diag);
        if !diag.is_null() {
            spvDiagnosticPrint(diag);
            spvDiagnosticDestroy(diag);
        }
        spvContextDestroy(ctx);
        assert_eq!(status, 0, "{}", file.display());
    }
    words
}
