//! Runtime minimo para o Pulsar OS (sem std): alocador sobre o
//! `malloc`/`free` do userspace do Pulsar e tratamento de panico.

use core::alloc::{GlobalAlloc, Layout};

extern "C" {
    fn malloc(n: usize) -> *mut u8;
    fn free(p: *mut u8);
    fn sys_exit() -> !;
}

/// `malloc` do Pulsar alinha a 16 bytes; alinhamentos maiores guardam o
/// ponteiro original logo antes do bloco devolvido.
struct PulsarAlloc;

const MALLOC_ALIGN: usize = 16;

unsafe impl GlobalAlloc for PulsarAlloc {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        if l.align() <= MALLOC_ALIGN {
            return malloc(l.size().max(1));
        }
        let extra = l.align() + core::mem::size_of::<usize>();
        let raw = malloc(l.size() + extra);
        if raw.is_null() {
            return raw;
        }
        let start = raw as usize + core::mem::size_of::<usize>();
        let aligned = (start + l.align() - 1) & !(l.align() - 1);
        *((aligned - core::mem::size_of::<usize>()) as *mut usize) = raw as usize;
        aligned as *mut u8
    }

    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        if l.align() <= MALLOC_ALIGN {
            free(p);
        } else {
            let raw = *((p as usize - core::mem::size_of::<usize>()) as *const usize);
            free(raw as *mut u8);
        }
    }
}

#[global_allocator]
static ALLOC: PulsarAlloc = PulsarAlloc;

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    // SAFETY: encerra o processo; nao ha como desenrolar sem std.
    unsafe { sys_exit() }
}
