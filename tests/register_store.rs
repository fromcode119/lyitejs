// A register overwritten in a loop with strings and objects, over a number, over a string: every value it held is
// dropped, so what a render allocates is freed with it and nothing grows from render to render.
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use lyite::logic::Logic;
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

// export function f(n) {
//   let a = 0, s = '';
//   for (let i = 0; i < n; i++) {
//     a = { i, pad: [i, i, i, i] };
//     s = 'x' + i + 'y'.repeat(i % 7);
//     a = [i, s];
//     s = a;
//     a = i;
//   }
//   return typeof a + typeof s;
// }
const OVERWRITTEN: &str = r#"{"version":1,"entries":{"f":"app.mjs#f@0"},"globals":{"app.mjs#f@0":{"fn":{"params":[{"pat":{"k":"id","n":"n"},"rest":false}],"body":[{"k":"let","pat":{"k":"id","n":"a"},"v":{"k":"lit","v":0}},{"k":"let","pat":{"k":"id","n":"s"},"v":{"k":"lit","v":""}},{"k":"for","init":[{"k":"let","pat":{"k":"id","n":"i"},"v":{"k":"lit","v":0}}],"c":{"k":"bin","op":"<","a":{"k":"var","n":"i"},"b":{"k":"var","n":"n"}},"step":{"k":"update","op":"++","prefix":false,"t":{"k":"var","n":"i"}},"body":[{"k":"expr","v":{"k":"assign","op":"=","t":{"k":"var","n":"a"},"v":{"k":"obj","props":[{"k":"prop","key":{"k":"lit","v":"i"},"v":{"k":"var","n":"i"}},{"k":"prop","key":{"k":"lit","v":"pad"},"v":{"k":"arr","items":[{"k":"var","n":"i"},{"k":"var","n":"i"},{"k":"var","n":"i"},{"k":"var","n":"i"}]}}]}}},{"k":"expr","v":{"k":"assign","op":"=","t":{"k":"var","n":"s"},"v":{"k":"bin","op":"+","a":{"k":"bin","op":"+","a":{"k":"lit","v":"x"},"b":{"k":"var","n":"i"}},"b":{"k":"call","f":{"k":"get","o":{"k":"lit","v":"y"},"p":{"k":"lit","v":"repeat"},"opt":false,"chain":false},"a":[{"k":"bin","op":"%","a":{"k":"var","n":"i"},"b":{"k":"lit","v":7}}],"opt":false,"chain":false}}}},{"k":"expr","v":{"k":"assign","op":"=","t":{"k":"var","n":"a"},"v":{"k":"arr","items":[{"k":"var","n":"i"},{"k":"var","n":"s"}]}}},{"k":"expr","v":{"k":"assign","op":"=","t":{"k":"var","n":"s"},"v":{"k":"var","n":"a"}}},{"k":"expr","v":{"k":"assign","op":"=","t":{"k":"var","n":"a"},"v":{"k":"var","n":"i"}}}]},{"k":"ret","v":{"k":"bin","op":"+","a":{"k":"un","op":"typeof","a":{"k":"var","n":"a"}},"b":{"k":"un","op":"typeof","a":{"k":"var","n":"s"}}}}],"arrow":false,"src":[0,7,220],"name":"f"}}},"modules":{},"inits":{},"effects":{"app.mjs":[]},"boot":{"f":[]},"problems":[],"sources":["export function f(n) {\n  let a = 0, s = '';\n  for (let i = 0; i < n; i++) {\n    a = { i, pad: [i, i, i, i] };\n    s = 'x' + i + 'y'.repeat(i % 7);\n    a = [i, s];\n    s = a;\n    a = i;\n  }\n  return typeof a + typeof s;\n}\n"]}"#;

#[test]
fn registers_overwritten_in_a_loop_free_what_they_held() {
    let logic = Logic::from_json(OVERWRITTEN).unwrap();
    let world = logic.world(&json!({}));
    let mut after_warmup = (0, 0);
    for i in 1..=40 {
        assert_eq!(
            world.render("f", &[json!(3000)], 0.0).unwrap(),
            "numberobject",
            "render {i}"
        );
        world.collect();
        let now = (world.heap_size(), live());
        if i == 10 {
            after_warmup = now;
        } else if i > 10 {
            assert!(
                now.0 <= after_warmup.0 + 4,
                "{} objects and scopes after {i} renders, {} after 10",
                now.0,
                after_warmup.0
            );
            // A value dropped by no store would keep its block each iteration: 3000 iterations are over 300 kB.
            assert!(
                now.1 <= after_warmup.1 + 32 * 1024,
                "{} bytes live after {i} renders, {} after 10",
                now.1,
                after_warmup.1
            );
        }
    }
}

#[test]
fn the_register_stack_is_reserved_not_allocated() {
    // The first call on a thread makes its register stack: room for a quarter of a million registers, of which a
    // render touches a few hundred. Reserved from the system, it is not an allocation, so it is not counted
    // against the process's memory limit; allocated, it counted over 10 MB that were never used.
    std::thread::spawn(|| {
        let logic = Logic::from_json(OVERWRITTEN).unwrap();
        let world = logic.world(&json!({}));
        let before = live();
        assert_eq!(world.render("f", &[json!(3)], 0.0).unwrap(), "numberobject");
        let grew = live() - before;
        assert!(grew < 1 << 20, "the first call allocated {grew} bytes");
    })
    .join()
    .unwrap();
}
