target triple = "nvptx64-nvidia-cuda"
declare i32 @llvm.nvvm.read.ptx.sreg.tid.x()
define ptx_kernel void @wide(ptr addrspace(1) %dst, i32 %a) {
 %x = call i32 @llvm.nvvm.read.ptx.sreg.tid.x()
 %i = zext i32 %x to i64
 %b = zext i32 %a to i64
 %p = mul i64 %i, %b
 %out = getelementptr i64, ptr addrspace(1) %dst, i64 %i
 store i64 %p, ptr addrspace(1) %out, align 8
 ret void
}
