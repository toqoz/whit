// Same query and Store on both targets. The worker owns SQLite.
// No timestamps cross the boundary.
use std::{cell::RefCell, time::Instant};
use whit_query::{Observer, Options, Store};

const REVIEWS: &str = "SELECT COUNT(*) FROM reviews WHERE story='position-pad'";
type ReviewCount = Store<&'static str, u32, ()>;

#[link(wasm_import_module = "viewer")]
unsafe extern "C" {
    fn scalar(sql: *const u8, len: usize) -> u32;
    fn execute(sql: *const u8, len: usize);
}

thread_local! {
    static LIST: RefCell<Option<(ReviewCount, Observer)>> = const { RefCell::new(None) };
}

#[unsafe(no_mangle)]
pub extern "C" fn clock() -> u32 {
    std::hint::black_box(Instant::now());
    1
}

#[unsafe(no_mangle)]
pub extern "C" fn subscribe() -> u32 {
    LIST.with_borrow_mut(|slot| {
        let mut store = ReviewCount::new(4);
        let observer = store.observe(REVIEWS, Options::default(), Instant::now());
        *slot = Some((store, observer));
        snapshot(slot.as_mut().unwrap())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn set_pinned(pin: u32) -> u32 {
    let sql = if pin == 0 {
        "DELETE FROM reviews WHERE story='position-pad'"
    } else {
        "INSERT INTO reviews VALUES('position-pad', 'Compare the numeric readout')"
    };
    // SAFETY: The worker copies this static string synchronously. It executes
    // a single autocommit write and throws on failure before invalidation.
    unsafe { execute(sql.as_ptr(), sql.len()) };
    LIST.with_borrow_mut(|slot| {
        let pair = slot.as_mut().unwrap();
        pair.0.invalidate(|q| *q == REVIEWS, Instant::now());
        snapshot(pair)
    })
}

fn snapshot((store, observer): &mut (ReviewCount, Observer)) -> u32 {
    let job = store.take_ready(Instant::now()).expect("missing query");
    let sql = *job.key();
    // SAFETY: The worker synchronously copies this immutable static string.
    let count = unsafe { scalar(sql.as_ptr(), sql.len()) };
    store.complete_at(job, Ok(count), Instant::now());
    *store.snapshot(*observer, Instant::now()).unwrap().value.unwrap()
}
