// One Wasm instance per product in this example. No async work in the input path.
use std::cell::Cell;

thread_local! {
    static QUANTITY: Cell<u32> = const { Cell::new(1) };
    static SEQUENCE: Cell<u64> = const { Cell::new(0) };
}

#[no_mangle]
pub extern "C" fn adjust(by: i32) {
    let next = quantity().saturating_add_signed(by).min(99);
    if QUANTITY.replace(next) != next {
        SEQUENCE.set(sequence() + 1);
    }
}

#[no_mangle]
pub extern "C" fn sequence() -> u64 {
    SEQUENCE.get()
}

#[no_mangle]
pub extern "C" fn quantity() -> u32 {
    QUANTITY.get()
}

#[no_mangle]
pub extern "C" fn subtotal() -> u32 {
    quantity() * 300
}
