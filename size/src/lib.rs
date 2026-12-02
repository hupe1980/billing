//! Reference consumers for the size budget. Each export takes plain integers so
//! nothing is constant-folded away, and returns something derived from every
//! call so nothing is dropped as dead.

#![no_std]

extern crate alloc;

use alloc::string::ToString;
use billing::{AmountScale, Decimal};

/// A bump allocator over a fixed arena: no allocator crate in the measurement.
mod arena {
    use core::alloc::{GlobalAlloc, Layout};
    use core::cell::UnsafeCell;
    use core::sync::atomic::{AtomicUsize, Ordering};

    const SIZE: usize = 64 * 1024;
    struct Arena(UnsafeCell<[u8; SIZE]>, AtomicUsize);
    // SAFETY: single-threaded wasm; the offset is atomic regardless.
    unsafe impl Sync for Arena {}

    #[global_allocator]
    static ARENA: Arena = Arena(UnsafeCell::new([0; SIZE]), AtomicUsize::new(0));

    unsafe impl GlobalAlloc for Arena {
        unsafe fn alloc(&self, l: Layout) -> *mut u8 {
            let at = (self.1.load(Ordering::Relaxed) + l.align() - 1) & !(l.align() - 1);
            if at + l.size() > SIZE {
                return core::ptr::null_mut();
            }
            self.1.store(at + l.size(), Ordering::Relaxed);
            // SAFETY: `at + size` is inside the arena.
            unsafe { self.0.get().cast::<u8>().add(at) }
        }
        unsafe fn dealloc(&self, _: *mut u8, _: Layout) {}
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    loop {}
}

/// `a/100 + b/100` exported at EN 16931 and displayed: the length of the text.
#[cfg(feature = "minimal")]
#[unsafe(no_mangle)]
pub extern "C" fn minimal(a: i64, b: i64) -> i64 {
    use billing::Amount;
    let text = Decimal::new(a, 2).to_string();
    let Ok(x) = Amount::<5>::parse(&text) else { return -1 };
    let Ok(sum) = x.checked_add(Amount::from_raw(b)) else { return -2 };
    let Ok(d) = AmountScale::EN16931.decimal(sum) else { return -3 };
    (sum.to_string().len() as i64) * 1_000_000 + d.mantissa() as i64
}

/// telco's verifier: the tax of a gross amount at a rate, plus the rate's text.
#[cfg(feature = "vat")]
#[unsafe(no_mangle)]
pub extern "C" fn vat(gross_cents: i64, rate: i64) -> i64 {
    use billing::{Percent, Vat, split_gross};
    let pct = Percent::new(Decimal::from(rate));
    let Ok(vat) = Vat::standard(pct) else { return -1 };
    match split_gross(Decimal::new(gross_cents, 2), &vat, AmountScale::EN16931) {
        Ok((_, tax)) => tax.to_decimal().mantissa() as i64 + pct.to_string().len() as i64,
        Err(_) => -2,
    }
}
