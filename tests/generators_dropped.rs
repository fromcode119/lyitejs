// A generator a render starts and drops part way, render after render, as a library that calls `it.next()` once
// and never finishes the iterator does. Its stopped body is unwound: what its frames hold is let go, its stack
// goes back, and no `finally` of it runs, as a generator nobody continues never runs one.
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use lyite::logic::{fiber_stacks, Logic};
use serde_json::json;

/// The system allocator, counting the bytes each thread has allocated and not freed.
struct Counting;

thread_local! {
    static LIVE: Cell<isize> = const { Cell::new(0) };
}

fn count(n: isize) {
    let _ = LIVE.try_with(|c| c.set(c.get() + n));
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        count(l.size() as isize);
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        count(-(l.size() as isize));
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, size: usize) -> *mut u8 {
        count(size as isize - l.size() as isize);
        unsafe { System.realloc(p, l, size) }
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

fn live() -> isize {
    LIVE.with(Cell::get)
}

// let ran = 0;
// function* inner(o) { try { yield o.k; } finally { ran++; } }
// function* g(tag) {
//   const held = { tag, big: new Array(64).fill(tag) };
//   try {
//     for (const x of inner({ k: held.tag })) {
//       try { yield [held, yield x]; } catch (e) { ran++; }
//     }
//   } finally { ran++; }
// }
// export function f(cycle) {
//   const it = g('x');
//   const v = it.next().value;
//   if (cycle) { const o = { it }; o.self = o; it.o = o; }
//   return `${v}:${ran}`;
// }
const DROPPED: &str = r#"{"version":1,"entries":{"f":"app.mjs#f@290"},"globals":{"app.mjs#f@290":{"fn":{"params":[{"pat":{"k":"id","n":"cycle"},"rest":false}],"body":[{"k":"let","pat":{"k":"id","n":"it"},"v":{"k":"call","f":{"k":"ref","id":"app.mjs#g@74"},"a":[{"k":"lit","v":"x"}],"opt":false,"chain":false}},{"k":"let","pat":{"k":"id","n":"v"},"v":{"k":"get","o":{"k":"call","f":{"k":"get","o":{"k":"var","n":"it"},"p":{"k":"lit","v":"next"},"opt":false,"chain":false},"a":[],"opt":false,"chain":false},"p":{"k":"lit","v":"value"},"opt":false,"chain":false}},{"k":"if","c":{"k":"var","n":"cycle"},"t":[{"k":"let","pat":{"k":"id","n":"o"},"v":{"k":"obj","props":[{"k":"prop","key":{"k":"lit","v":"it"},"v":{"k":"var","n":"it"}}]}},{"k":"expr","v":{"k":"assign","op":"=","t":{"k":"get","o":{"k":"var","n":"o"},"p":{"k":"lit","v":"self"},"opt":false,"chain":false},"v":{"k":"var","n":"o"}}},{"k":"expr","v":{"k":"assign","op":"=","t":{"k":"get","o":{"k":"var","n":"it"},"p":{"k":"lit","v":"o"},"opt":false,"chain":false},"v":{"k":"var","n":"o"}}}],"e":[]},{"k":"ret","v":{"k":"tpl","parts":["",{"k":"var","n":"v"},":",{"k":"ref","id":"app.mjs#ran@4"},""]}}],"arrow":false,"name":"f"}},"app.mjs#g@74":{"fn":{"params":[{"pat":{"k":"id","n":"tag"},"rest":false}],"body":[{"k":"let","pat":{"k":"id","n":"held"},"v":{"k":"obj","props":[{"k":"prop","key":{"k":"lit","v":"tag"},"v":{"k":"var","n":"tag"}},{"k":"prop","key":{"k":"lit","v":"big"},"v":{"k":"call","f":{"k":"get","o":{"k":"new","f":{"k":"global","n":"Array"},"a":[{"k":"lit","v":64}]},"p":{"k":"lit","v":"fill"},"opt":false,"chain":false},"a":[{"k":"var","n":"tag"}],"opt":false,"chain":false}}]}},{"k":"try","body":[{"k":"for-of","pat":{"k":"id","n":"x"},"of":{"k":"call","f":{"k":"ref","id":"app.mjs#inner@13"},"a":[{"k":"obj","props":[{"k":"prop","key":{"k":"lit","v":"k"},"v":{"k":"get","o":{"k":"var","n":"held"},"p":{"k":"lit","v":"tag"},"opt":false,"chain":false}}]}],"opt":false,"chain":false},"body":[{"k":"try","body":[{"k":"expr","v":{"k":"yield","v":{"k":"arr","items":[{"k":"var","n":"held"},{"k":"yield","v":{"k":"var","n":"x"}}]}}}],"param":{"k":"id","n":"e"},"handler":[{"k":"expr","v":{"k":"update","op":"++","prefix":false,"t":{"k":"ref","id":"app.mjs#ran@4"}}}]}]}],"fin":[{"k":"expr","v":{"k":"update","op":"++","prefix":false,"t":{"k":"ref","id":"app.mjs#ran@4"}}}]}],"arrow":false,"gen":true,"name":"g"}},"app.mjs#ran@4":{"init":{"k":"lit","v":0}},"app.mjs#inner@13":{"fn":{"params":[{"pat":{"k":"id","n":"o"},"rest":false}],"body":[{"k":"try","body":[{"k":"expr","v":{"k":"yield","v":{"k":"get","o":{"k":"var","n":"o"},"p":{"k":"lit","v":"k"},"opt":false,"chain":false}}}],"fin":[{"k":"expr","v":{"k":"update","op":"++","prefix":false,"t":{"k":"ref","id":"app.mjs#ran@4"}}}]}],"arrow":false,"gen":true,"name":"inner"}}},"modules":{},"inits":{},"effects":{"app.mjs":[]},"boot":{"f":[]},"problems":[]}"#;

#[test]
fn generators_dropped_part_way_are_unwound_without_running_finally() {
    let logic = Logic::from_json(DROPPED).unwrap();
    let world = logic.world(&json!({}));
    let mut after_warmup = (0, 0, 0);
    for i in 1..=2000 {
        // Every other generator is left in a cycle only the collector can free; the rest reference counting frees.
        let cycle = i % 2 == 0;
        assert_eq!(world.render("f", &[json!(cycle)], 0.0).unwrap(), "x:0", "render {i}");
        if i % 100 == 0 {
            world.collect();
            let now = (world.heap_size(), fiber_stacks(), live());
            if i == 200 {
                after_warmup = now;
            } else if i > 200 {
                assert!(
                    now.0 <= after_warmup.0 + 4,
                    "{} objects and scopes after {i} renders, {} after 200",
                    now.0,
                    after_warmup.0
                );
                assert!(
                    now.1 <= after_warmup.1,
                    "{} fiber stacks after {i} renders, {} after 200",
                    now.1,
                    after_warmup.1
                );
                // A body never unwound keeps what its frames hold: the array of 64 alone is over a kilobyte a render.
                assert!(
                    now.2 <= after_warmup.2 + 64 * 1024,
                    "{} bytes live after {i} renders, {} after 200",
                    now.2,
                    after_warmup.2
                );
            }
        }
    }
    // Nothing a generator's `finally` or `catch` would do has happened, in any render.
    assert_eq!(world.render("f", &[json!(false)], 0.0).unwrap(), "x:0");
}

#[test]
fn a_world_that_ends_unwinds_its_dropped_generators() {
    let logic = Logic::from_json(DROPPED).unwrap();
    let before = fiber_stacks();
    for _ in 0..50 {
        let world = logic.world(&json!({}));
        for cycle in [false, true, false, true] {
            assert_eq!(world.render("f", &[json!(cycle)], 0.0).unwrap(), "x:0");
        }
    }
    // Stacks are kept for reuse, a few at most; none stays held by a world that has ended.
    assert!(
        fiber_stacks() <= before + 16,
        "{} fiber stacks, {before} before",
        fiber_stacks()
    );
}
