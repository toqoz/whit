// Exercise one real subscription and its clock separately on the bare Wasm target.
use std::time::Instant;
use whit_query::{Options, Store};

#[unsafe(no_mangle)]
pub extern "C" fn clock() -> u32 {
    std::hint::black_box(Instant::now());
    1
}

#[unsafe(no_mangle)]
pub extern "C" fn subscribe() -> u32 {
    let mut store = Store::<u32, u32, ()>::new(4);
    let now = Instant::now();
    let _observer = store.observe(1, Options::default(), now);
    let job = store.take_ready(now).unwrap();
    store.complete_at(job, Ok(42), now);
    store.observer_count() as u32
}
