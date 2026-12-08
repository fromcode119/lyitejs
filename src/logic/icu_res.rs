//! A reader for ICU resource bundles (`.res`, format version 2 and 3), the tables of strings, binaries and nested
//! tables ICU keeps its locale data in, including bundles that keep their keys and strings in their tree's pool
//! bundle (`pool.res`). Every read is bounds-checked: data that does not fit reads as empty.

/// A resource bundle: its bytes past the ICU data header, and its tree's pool when it uses one.
#[derive(Clone, Copy)]
pub struct Bundle {
    b: &'static [u8],
    root: u32,
    /// Where the 16-bit units start, in bytes.
    b16: usize,
    local_key_limit: usize,
    pool_string_limit: usize,
    pool_string16_limit: usize,
    pool: Option<Pool>,
}

/// The keys and 16-bit units of a tree's pool bundle.
#[derive(Clone, Copy)]
struct Pool {
    keys: &'static [u8],
    units: &'static [u8],
}

/// A value in a bundle.
#[derive(Clone, Copy)]
pub struct Res {
    bundle: Bundle,
    res: u32,
}

fn u32_at(b: &[u8], o: usize) -> u32 {
    b.get(o..o + 4)
        .map_or(0, |x| u32::from_le_bytes([x[0], x[1], x[2], x[3]]))
}

fn u16_at(b: &[u8], o: usize) -> u16 {
    b.get(o..o + 2).map_or(0, |x| u16::from_le_bytes([x[0], x[1]]))
}

const ATT_IS_POOL: u32 = 2;
const ATT_USES_POOL: u32 = 4;

impl Bundle {
    /// Whether a bundle's bytes say it keeps keys and strings in its tree's pool.
    pub fn uses_pool(bytes: &'static [u8]) -> bool {
        Bundle::open(bytes, None).is_some_and(|b| (b.attributes() & ATT_USES_POOL) != 0)
    }

    /// A bundle from its file's bytes, with its tree's pool bundle when it uses one.
    pub fn open(bytes: &'static [u8], pool: Option<&'static [u8]>) -> Option<Bundle> {
        let header = u16::from_le_bytes([*bytes.first()?, *bytes.get(1)?]) as usize;
        let b = bytes.get(header..)?;
        let index_length = (u32_at(b, 4) & 0xff) as usize;
        let keys_top = u32_at(b, 8) as usize * 4;
        let mut bundle = Bundle {
            b,
            root: u32_at(b, 0),
            b16: keys_top,
            local_key_limit: if keys_top > (1 + index_length) * 4 { keys_top } else { 0 },
            pool_string_limit: (u32_at(b, 4) >> 8) as usize,
            pool_string16_limit: 0,
            pool: None,
        };
        if index_length > 5 {
            let att = u32_at(b, 4 + 5 * 4);
            bundle.pool_string_limit |= ((att & 0xf000) << 12) as usize;
            bundle.pool_string16_limit = (att >> 16) as usize;
        }
        if let Some(p) = pool {
            let pool = Bundle::open(p, None)?;
            if (pool.attributes() & ATT_IS_POOL) == 0 {
                return None;
            }
            let pool_index_length = (u32_at(pool.b, 4) & 0xff) as usize;
            bundle.pool = Some(Pool {
                keys: pool.b.get((1 + pool_index_length) * 4..)?,
                units: pool.b.get(pool.b16..)?,
            });
        }
        Some(bundle)
    }

    fn attributes(&self) -> u32 {
        if (u32_at(self.b, 4) & 0xff) > 5 {
            u32_at(self.b, 4 + 5 * 4)
        } else {
            0
        }
    }

    fn u32(&self, o: usize) -> u32 {
        u32_at(self.b, o)
    }

    fn u16(&self, o: usize) -> u16 {
        u16_at(self.b, o)
    }

    fn cstr(bytes: &'static [u8], o: usize) -> &'static [u8] {
        let rest = bytes.get(o..).unwrap_or(&[]);
        &rest[..rest.iter().position(|&c| c == 0).unwrap_or(rest.len())]
    }

    /// A key by its 16-bit offset: the bundle's own, or the pool's past the local keys.
    fn key16(&self, o: usize) -> &'static [u8] {
        if o < self.local_key_limit {
            Self::cstr(self.b, o)
        } else {
            self.pool
                .map_or(&[][..], |p| Self::cstr(p.keys, o - self.local_key_limit))
        }
    }

    /// A key by its 32-bit offset: the bundle's own, or the pool's when negative.
    fn key32(&self, o: u32) -> &'static [u8] {
        if (o as i32) >= 0 {
            Self::cstr(self.b, o as usize)
        } else {
            self.pool
                .map_or(&[][..], |p| Self::cstr(p.keys, (o & 0x7fff_ffff) as usize))
        }
    }

    /// A string-v2: in the pool's 16-bit units below the pool limit, in the bundle's own above it.
    fn string16(&self, off: usize) -> Vec<u16> {
        let (units, mut o): (&[u8], usize) = if off < self.pool_string_limit {
            match self.pool {
                Some(p) => (p.units, off * 2),
                None => return Vec::new(),
            }
        } else {
            (
                self.b.get(self.b16..).unwrap_or(&[]),
                (off - self.pool_string_limit) * 2,
            )
        };
        let first = u16_at(units, o);
        let n = if !(0xdc00..0xe000).contains(&first) {
            let mut out = Vec::new();
            while o + 1 < units.len() && u16_at(units, o) != 0 {
                out.push(u16_at(units, o));
                o += 2;
            }
            return out;
        } else if first < 0xdfef {
            o += 2;
            (first & 0x3ff) as usize
        } else if first < 0xdfff {
            let n = (((first - 0xdfef) as usize) << 16) | u16_at(units, o + 2) as usize;
            o += 4;
            n
        } else {
            let n = ((u16_at(units, o + 2) as usize) << 16) | u16_at(units, o + 4) as usize;
            o += 6;
            n
        };
        let n = n.min(units.len().saturating_sub(o) / 2);
        (0..n).map(|i| u16_at(units, o + 2 * i)).collect()
    }

    /// A string-v2 resource from a 16-bit item of a Table16 or Array16.
    fn from16(&self, res16: usize) -> u32 {
        let off = if res16 < self.pool_string16_limit {
            res16
        } else {
            res16 - self.pool_string16_limit + self.pool_string_limit
        };
        (6 << 28) | (off as u32 & 0x0fff_ffff)
    }

    pub fn root(&self) -> Res {
        Res {
            bundle: *self,
            res: self.root,
        }
    }
}

/// How to read a table: its size, each key and each value.
type Table = (usize, Box<dyn Fn(usize) -> &'static [u8]>, Box<dyn Fn(usize) -> u32>);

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

    /// A string.
    pub fn string(&self) -> Option<String> {
        (self.kind() != 3).then(|| self.units().map(|u| String::from_utf16_lossy(&u)))?
    }

    /// An alias's path (`/LOCALE/unitsShort/length`).
    pub fn alias(&self) -> Option<String> {
        (self.kind() == 3).then(|| self.units().map(|u| String::from_utf16_lossy(&u)))?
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
        (0..count)
            .map(|i| String::from_utf8_lossy(key_at(i)).into_owned())
            .collect()
    }

    /// The entries of a table, in key order.
    pub fn entries(&self) -> Vec<(String, Res)> {
        let Some((count, key_at, value_at)) = self.table() else {
            return Vec::new();
        };
        (0..count)
            .map(|i| {
                (
                    String::from_utf8_lossy(key_at(i)).into_owned(),
                    Res {
                        bundle: self.bundle,
                        res: value_at(i),
                    },
                )
            })
            .collect()
    }

    /// Whether this is a table.
    pub fn is_table(&self) -> bool {
        matches!(self.kind(), 2 | 4 | 5)
    }

    /// The value under `key` in a table.
    pub fn get(&self, key: &str) -> Option<Res> {
        let key = key.as_bytes();
        let (count, key_at, value_at) = self.table()?;
        // Keys are sorted in ASCII order.
        let (mut lo, mut hi) = (0, count);
        while lo < hi {
            let mid = (lo + hi) / 2;
            match key_at(mid).cmp(key) {
                std::cmp::Ordering::Equal => {
                    return Some(Res {
                        bundle: self.bundle,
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
    fn table(&self) -> Option<Table> {
        let b = self.bundle;
        let o = self.offset();
        let limit = b.b.len();
        let table: Table = match self.kind() {
            2 => {
                if o == 0 {
                    return None;
                }
                let o = o * 4;
                let n = (b.u16(o) as usize).min(limit / 2);
                let values = (o + 2 + 2 * n + 3) & !3;
                (
                    n,
                    Box::new(move |i| b.key16(b.u16(o + 2 + 2 * i) as usize)),
                    Box::new(move |i| b.u32(values + 4 * i)),
                )
            }
            5 => {
                let o = b.b16 + o * 2;
                let n = (b.u16(o) as usize).min(limit / 2);
                (
                    n,
                    Box::new(move |i| b.key16(b.u16(o + 2 + 2 * i) as usize)),
                    Box::new(move |i| b.from16(b.u16(o + 2 + 2 * n + 2 * i) as usize)),
                )
            }
            4 => {
                let o = o * 4;
                let n = (b.u32(o) as usize).min(limit / 4);
                (
                    n,
                    Box::new(move |i| b.key32(b.u32(o + 4 + 4 * i))),
                    Box::new(move |i| b.u32(o + 4 + 4 * n + 4 * i)),
                )
            }
            _ => return None,
        };
        Some(table)
    }
}
