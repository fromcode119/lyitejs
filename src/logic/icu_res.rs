//! A reader for ICU resource bundles (`.res`, format version 2 and 3), the tables of strings, binaries and nested
//! tables ICU keeps its locale data in. Every read is bounds-checked: data that does not fit reads as empty.

/// A resource bundle: its bytes past the ICU data header.
#[derive(Clone, Copy)]
pub struct Bundle {
    b: &'static [u8],
    root: u32,
    b16: usize,
}

/// A value in a bundle.
#[derive(Clone, Copy)]
pub struct Res {
    bundle: Bundle,
    res: u32,
}

impl Bundle {
    pub fn open(bytes: &'static [u8]) -> Option<Bundle> {
        let header = u16::from_le_bytes([*bytes.first()?, *bytes.get(1)?]) as usize;
        let b = bytes.get(header..)?;
        let mut bundle = Bundle { b, root: 0, b16: 0 };
        bundle.root = bundle.u32(0);
        bundle.b16 = bundle.u32(8) as usize * 4;
        Some(bundle)
    }

    fn u32(&self, o: usize) -> u32 {
        self.b
            .get(o..o + 4)
            .map_or(0, |x| u32::from_le_bytes([x[0], x[1], x[2], x[3]]))
    }

    fn u16(&self, o: usize) -> u16 {
        self.b.get(o..o + 2).map_or(0, |x| u16::from_le_bytes([x[0], x[1]]))
    }

    fn key(&self, o: usize) -> &'static [u8] {
        let rest = self.b.get(o..).unwrap_or(&[]);
        &rest[..rest.iter().position(|&c| c == 0).unwrap_or(rest.len())]
    }

    /// A string-v2 in the 16-bit units.
    fn string16(&self, off: usize) -> Vec<u16> {
        let mut o = self.b16 + off * 2;
        let first = self.u16(o);
        let n = if !(0xdc00..0xe000).contains(&first) {
            let mut out = Vec::new();
            while self.u16(o) != 0 && o < self.b.len() {
                out.push(self.u16(o));
                o += 2;
            }
            return out;
        } else if first < 0xdfef {
            o += 2;
            (first & 0x3ff) as usize
        } else if first < 0xdfff {
            let n = (((first - 0xdfef) as usize) << 16) | self.u16(o + 2) as usize;
            o += 4;
            n
        } else {
            let n = ((self.u16(o + 2) as usize) << 16) | self.u16(o + 4) as usize;
            o += 6;
            n
        };
        let n = n.min(self.b.len().saturating_sub(o) / 2);
        (0..n).map(|i| self.u16(o + 2 * i)).collect()
    }

    pub fn root(&self) -> Res {
        Res {
            bundle: *self,
            res: self.root,
        }
    }
}

impl Res {
    fn kind(&self) -> u32 {
        self.res >> 28
    }

    fn offset(&self) -> usize {
        (self.res & 0x0fff_ffff) as usize
    }

    /// A string or an alias's path, as UTF-16 units.
    pub fn units(&self) -> Option<Vec<u16>> {
        let b = &self.bundle;
        match self.kind() {
            6 => Some(if self.offset() == 0 {
                Vec::new()
            } else {
                b.string16(self.offset())
            }),
            0 | 3 => {
                if self.offset() == 0 {
                    return Some(Vec::new());
                }
                let o = self.offset() * 4;
                let n = (b.u32(o) as usize).min(b.b.len().saturating_sub(o + 4) / 2);
                Some((0..n).map(|i| b.u16(o + 4 + 2 * i)).collect())
            }
            _ => None,
        }
    }

    pub fn string(&self) -> Option<String> {
        (self.kind() != 3).then(|| self.units().map(|u| String::from_utf16_lossy(&u)))?
    }

    pub fn binary(&self) -> Option<&'static [u8]> {
        if self.kind() != 1 {
            return None;
        }
        if self.offset() == 0 {
            return Some(&[]);
        }
        let b = &self.bundle;
        let o = self.offset() * 4;
        let n = b.u32(o) as usize;
        b.b.get(o + 4..o + 4 + n)
    }

    /// The keys of a table, in their order (ASCII).
    pub fn keys(&self) -> Vec<String> {
        let Some((count, key_at, _)) = self.table() else {
            return Vec::new();
        };
        (0..count.min(self.bundle.b.len()))
            .map(|i| String::from_utf8_lossy(self.bundle.key(key_at(i))).into_owned())
            .collect()
    }

    /// The value under `key` in a table.
    pub fn get(&self, key: &str) -> Option<Res> {
        let b = self.bundle;
        let key = key.as_bytes();
        let (count, key_at, value_at) = self.table()?;
        // Keys are sorted in ASCII order.
        let (mut lo, mut hi) = (0, count.min(b.b.len()));
        while lo < hi {
            let mid = (lo + hi) / 2;
            match b.key(key_at(mid)).cmp(key) {
                std::cmp::Ordering::Equal => {
                    return Some(Res {
                        bundle: b,
                        res: value_at(mid),
                    })
                }
                std::cmp::Ordering::Less => lo = mid + 1,
                std::cmp::Ordering::Greater => hi = mid,
            }
        }
        None
    }

    /// A table's size and how to read its keys and values.
    #[allow(clippy::type_complexity)]
    fn table(&self) -> Option<(usize, Box<dyn Fn(usize) -> usize>, Box<dyn Fn(usize) -> u32>)> {
        let b = self.bundle;
        let o = self.offset();
        let (count, key_at, value_at): (usize, Box<dyn Fn(usize) -> usize>, Box<dyn Fn(usize) -> u32>) =
            match self.kind() {
                2 => {
                    if o == 0 {
                        return None;
                    }
                    let o = o * 4;
                    let n = b.u16(o) as usize;
                    let values = (o + 2 + 2 * n + 3) & !3;
                    (
                        n,
                        Box::new(move |i| b.u16(o + 2 + 2 * i) as usize),
                        Box::new(move |i| b.u32(values + 4 * i)),
                    )
                }
                5 => {
                    let o = b.b16 + o * 2;
                    let n = b.u16(o) as usize;
                    (
                        n,
                        Box::new(move |i| b.u16(o + 2 + 2 * i) as usize),
                        Box::new(move |i| (6 << 28) | b.u16(o + 2 + 2 * n + 2 * i) as u32),
                    )
                }
                4 => {
                    let o = o * 4;
                    let n = b.u32(o) as usize;
                    (
                        n,
                        Box::new(move |i| b.u32(o + 4 + 4 * i) as usize),
                        Box::new(move |i| b.u32(o + 4 + 4 * n + 4 * i)),
                    )
                }
                _ => return None,
            };
        Some((count, key_at, value_at))
    }
}
