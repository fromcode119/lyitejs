//! A list that only grows, whose items never move: what was handed out of it stays where it is while more is added.
//!
//! A program that is loaded once and then extended by another (a prelude, then the program built against it) keeps
//! what it read of the first: the declarations already read stay in place, and the second's are added after them.

use std::cell::UnsafeCell;

pub struct Grow<T> {
    /// The items, in blocks that are never moved once made; only the list of blocks is.
    blocks: UnsafeCell<Vec<Box<[T]>>>,
    /// Where each block begins among all the items, and how many there are.
    starts: UnsafeCell<Vec<usize>>,
    len: std::cell::Cell<usize>,
}

impl<T> Grow<T> {
    pub fn new(items: impl IntoIterator<Item = T>) -> Grow<T> {
        let grow = Grow {
            blocks: UnsafeCell::new(Vec::new()),
            starts: UnsafeCell::new(Vec::new()),
            len: std::cell::Cell::new(0),
        };
        grow.extend(items);
        grow
    }

    pub fn len(&self) -> usize {
        self.len.get()
    }

    /// Adds `items` after the ones there are. What was handed out before stays valid: no item moves.
    pub fn extend(&self, items: impl IntoIterator<Item = T>) {
        let block: Box<[T]> = items.into_iter().collect();
        if block.is_empty() {
            return;
        }
        let n = block.len();
        // SAFETY: only these two lists are changed, never a block; nothing holds a reference into either list
        // itself across a call (`get` hands out references into the blocks).
        unsafe {
            (*self.starts.get()).push(self.len.get());
            (*self.blocks.get()).push(block);
        }
        self.len.set(self.len.get() + n);
    }

    pub fn get(&self, i: usize) -> Option<&T> {
        if i >= self.len.get() {
            return None;
        }
        // SAFETY: the lists are only pushed to (`extend`), and a block's items never move, so the item lives as
        // long as `self` does.
        unsafe {
            let starts = &*self.starts.get();
            let k = starts.partition_point(|&s| s <= i) - 1;
            let blocks: &Vec<Box<[T]>> = &*self.blocks.get();
            let block: &Box<[T]> = &blocks[k];
            Some(&*(&block[i - starts[k]] as *const T))
        }
    }
}

impl<T> std::ops::Index<usize> for Grow<T> {
    type Output = T;
    fn index(&self, i: usize) -> &T {
        self.get(i).expect("an index inside the list")
    }
}

#[cfg(test)]
mod tests {
    use super::Grow;

    #[test]
    fn an_item_stays_where_it_was_while_more_are_added() {
        let g = Grow::new([1, 2, 3]);
        let first: *const i32 = &g[0];
        for k in 0..100 {
            g.extend([k; 7]);
        }
        assert_eq!(first, &g[0] as *const i32);
        assert_eq!(g.len(), 703);
        assert_eq!(g[2], 3);
        assert_eq!(g[3], 0);
        assert_eq!(g[702], 99);
        assert!(g.get(703).is_none());
    }
}
