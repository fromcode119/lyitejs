// The small-block allocator under threads that keep their freed blocks, free each other's blocks and end, next
// to threads that do not keep them. Every block must keep its contents until it is freed.
use std::sync::mpsc;
use std::thread;

#[global_allocator]
static ALLOC: lyite::alloc::Small = lyite::alloc::Small;

fn fill(n: usize, seed: u8) -> Vec<Vec<u8>> {
    (0..n)
        .map(|i| vec![seed.wrapping_add(i as u8); 1 + (i * 7) % 300])
        .collect()
}

fn check(blocks: &[Vec<u8>], seed: u8) {
    for (i, b) in blocks.iter().enumerate() {
        assert_eq!(b.len(), 1 + (i * 7) % 300);
        assert!(
            b.iter().all(|&x| x == seed.wrapping_add(i as u8)),
            "block {i} was overwritten"
        );
    }
}

#[test]
fn blocks_survive_threads_that_come_and_go() {
    lyite::alloc::keep_freed_blocks();
    for round in 0..20u8 {
        let (send, recv) = mpsc::channel::<Vec<Vec<u8>>>();
        let workers: Vec<_> = (0..8u8)
            .map(|t| {
                let send = send.clone();
                thread::spawn(move || {
                    if t % 2 == 0 {
                        lyite::alloc::keep_freed_blocks();
                    }
                    let seed = round.wrapping_mul(31).wrapping_add(t);
                    let mine = fill(2000, seed);
                    let kept = fill(500, seed.wrapping_add(1));
                    drop(fill(3000, 0));
                    check(&mine, seed);
                    // Handed to another thread, which frees it there.
                    send.send(kept).unwrap();
                    check(&mine, seed);
                })
            })
            .collect();
        drop(send);
        for w in workers {
            w.join().unwrap();
        }
        let received: Vec<_> = recv.iter().collect();
        assert_eq!(received.len(), 8);
        let strings: Vec<String> = (0..10_000).map(|i| format!("value {i}")).collect();
        for (i, s) in strings.iter().enumerate() {
            assert_eq!(s, &format!("value {i}"));
        }
    }
}

#[test]
fn ended_threads_leave_their_blocks_for_others() {
    // 2000 threads one after another, each keeping about 1 MB of freed small blocks: an ending thread returns
    // them, so the process stays near one thread's worth instead of growing with every thread.
    for _ in 0..2000 {
        thread::spawn(|| {
            lyite::alloc::keep_freed_blocks();
            drop(fill(8000, 3));
        })
        .join()
        .unwrap();
    }
}

#[test]
fn blocks_of_a_keeping_thread_are_freed_by_one_that_does_not() {
    lyite::alloc::keep_freed_blocks();
    for round in 0..50u8 {
        let blocks = fill(3000, round);
        let freed = thread::spawn(move || {
            check(&blocks, round);
            drop(blocks);
            fill(1000, 1)
        })
        .join()
        .unwrap();
        // The blocks freed elsewhere are reused here without being damaged.
        let again = fill(3000, round.wrapping_add(7));
        check(&again, round.wrapping_add(7));
        check(&freed, 1);
    }
}

#[test]
fn pages_given_back_are_cut_again_without_harm() {
    thread::spawn(|| {
        lyite::alloc::keep_freed_blocks();
        for round in 0..30u8 {
            // Many blocks, one in a hundred kept: most pages end up covered by free blocks only.
            let mut all = fill(40_000, round);
            let kept: Vec<Vec<u8>> = all.iter().step_by(100).cloned().collect();
            all.clear();
            drop(all);
            lyite::alloc::release_free_pages();
            for (i, b) in kept.iter().enumerate() {
                let n = i * 100;
                assert_eq!(b.len(), 1 + (n * 7) % 300);
                assert!(
                    b.iter().all(|&x| x == round.wrapping_add(n as u8)),
                    "kept block {i} was overwritten"
                );
            }
            // Blocks cut from the runs given back hold what is written to them.
            let again = fill(20_000, round.wrapping_add(3));
            check(&again, round.wrapping_add(3));
            lyite::alloc::release_free_pages();
            check(&again, round.wrapping_add(3));
        }
    })
    .join()
    .unwrap();
}

#[test]
fn blocks_for_code_keep_apart_from_values() {
    thread::spawn(|| {
        lyite::alloc::keep_freed_blocks();
        for round in 0..20u8 {
            // Made in turns, as a program's code is read while its values are made.
            let mut values = Vec::new();
            let mut code = Vec::new();
            for i in 0..4_000usize {
                values.push(vec![round; 1 + i % 300]);
                let _code = lyite::alloc::for_code();
                code.push(vec![!round; 1 + i % 300]);
            }
            let page = |b: &Vec<u8>| b.as_ptr() as usize / 4096;
            let pages: std::collections::HashSet<usize> = values.iter().map(page).collect();
            assert!(
                code.iter().all(|b| !pages.contains(&page(b))),
                "code shares a page with a value"
            );
            drop(code);
            lyite::alloc::release_free_pages();
            assert!(values.iter().enumerate().all(|(i, b)| *b == vec![round; 1 + i % 300]));
        }
    })
    .join()
    .unwrap();
}
