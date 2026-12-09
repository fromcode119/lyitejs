//! What a loop does, in terms the lowering can emit, and what type every register has at every instruction.

use super::super::{Reg, I, K};
use crate::logic::ir::OpCode;
use crate::logic::value::V;

/// What a register holds at a point of the loop. `Any` is where two paths disagree: nothing may use it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Ty {
    Undef,
    Null,
    Bool,
    Num,
    /// A number known to be one of the 32-bit integers: kept as an integer too, so that the bit operations on it
    /// do not convert it back from a floating-point number each time.
    Int,
    Any,
}

impl Ty {
    pub(super) fn is_num(self) -> bool {
        matches!(self, Ty::Num | Ty::Int)
    }

    /// What two paths that meet agree on.
    pub(super) fn join(self, other: Ty) -> Ty {
        if self == other {
            self
        } else if self.is_num() && other.is_num() {
            Ty::Num
        } else {
            Ty::Any
        }
    }

    /// The type of a frame slot by its tag, or `None` for one that holds something with an owner.
    pub(super) fn of_tag(tag: u64) -> Option<Ty> {
        match tag {
            0 => Some(Ty::Undef),
            1 => Some(Ty::Null),
            2 => Some(Ty::Bool),
            3 => Some(Ty::Num),
            _ => None,
        }
    }

    pub(super) fn tag(self) -> u64 {
        match self {
            Ty::Undef => 0,
            Ty::Null => 1,
            Ty::Bool => 2,
            Ty::Num | Ty::Int => 3,
            Ty::Any => unreachable!("a register no path agrees on is never written"),
        }
    }
}

/// A binary operation on two numbers.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Bk {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Lt,
    Gt,
    Le,
    Ge,
    Eq,
    Ne,
    And,
    Or,
    Xor,
    Shl,
    Shr,
    UShr,
}

impl Bk {
    pub(super) fn of(code: OpCode) -> Option<Bk> {
        Some(match code {
            OpCode::Add => Bk::Add,
            OpCode::Sub => Bk::Sub,
            OpCode::Mul => Bk::Mul,
            OpCode::Div => Bk::Div,
            OpCode::Rem => Bk::Rem,
            OpCode::Lt => Bk::Lt,
            OpCode::Gt => Bk::Gt,
            OpCode::Le => Bk::Le,
            OpCode::Ge => Bk::Ge,
            OpCode::StrictEq | OpCode::Eq => Bk::Eq,
            OpCode::StrictNe | OpCode::Ne => Bk::Ne,
            OpCode::BitAnd => Bk::And,
            OpCode::BitOr => Bk::Or,
            OpCode::BitXor => Bk::Xor,
            OpCode::Shl => Bk::Shl,
            OpCode::Shr => Bk::Shr,
            OpCode::UShr => Bk::UShr,
            _ => return None,
        })
    }

    /// Whether the result is a boolean.
    pub(super) fn compares(self) -> bool {
        matches!(self, Bk::Lt | Bk::Gt | Bk::Le | Bk::Ge | Bk::Eq | Bk::Ne)
    }

    /// Whether it works on the operands as 32-bit integers and gives one (`>>>` gives an unsigned one, which is not).
    pub(super) fn ints(self) -> bool {
        matches!(self, Bk::And | Bk::Or | Bk::Xor | Bk::Shl | Bk::Shr)
    }
}

/// One instruction the tier knows.
#[derive(Clone, Copy, Debug)]
pub(super) enum Op {
    Undef(Reg),
    Num(Reg, f64),
    Bool(Reg, bool),
    Nil(Reg),
    Move(Reg, Reg),
    Bin(Reg, Reg, Reg, Bk),
    /// `===` or `!==` (the flag) on any two primitives.
    Same(Reg, Reg, Reg, bool),
    Not(Reg, Reg),
    Neg(Reg, Reg),
    Plus(Reg, Reg),
    BitNot(Reg, Reg),
    /// `++`/`--`: the value given, the register, whether it adds, whether it gives the new value.
    Step(Reg, Reg, bool, bool),
    Jmp(u32),
    /// A jump when the register is truthy (the flag), or when it is not.
    Jump(Reg, u32, bool),
}

/// The instruction as the tier knows it, or `None` when it is one it does not.
pub(super) fn decode(i: I, ks: &[K]) -> Option<Op> {
    Some(match i {
        I::Undef(d) => Op::Undef(d),
        I::Val(d, x) => match ks.get(x as usize)? {
            K::Val(V::Num(n)) => Op::Num(d, *n),
            K::Val(V::Bool(b)) => Op::Bool(d, *b),
            K::Val(V::Undef) => Op::Undef(d),
            K::Val(V::Null) => Op::Nil(d),
            _ => return None,
        },
        I::Move(d, s) => Op::Move(d, s),
        I::Add(d, a, b, _) => Op::Bin(d, a, b, Bk::Add),
        I::Sub(d, a, b, _) => Op::Bin(d, a, b, Bk::Sub),
        I::Lt(d, a, b, _) => Op::Bin(d, a, b, Bk::Lt),
        I::Gt(d, a, b, _) => Op::Bin(d, a, b, Bk::Gt),
        I::Le(d, a, b, _) => Op::Bin(d, a, b, Bk::Le),
        I::Ge(d, a, b, _) => Op::Bin(d, a, b, Bk::Ge),
        I::Bin(d, a, b, x) => match ks.get(x as usize)? {
            K::BinOp(code, _) => Op::Bin(d, a, b, Bk::of(*code)?),
            _ => return None,
        },
        I::StrictEq(d, a, b) => Op::Same(d, a, b, false),
        I::StrictNe(d, a, b) => Op::Same(d, a, b, true),
        I::Not(d, a) => Op::Not(d, a),
        I::Neg(d, a) => Op::Neg(d, a),
        I::Plus(d, a) => Op::Plus(d, a),
        I::BitNot(d, a) => Op::BitNot(d, a),
        I::Step(d, t, inc, prefix) => Op::Step(d, t, inc, prefix),
        I::Jmp(l) | I::Back(l, _) => Op::Jmp(l),
        I::JmpT(c, l) | I::BackT(c, l, _) => Op::Jump(c, l, true),
        I::JmpF(c, l) => Op::Jump(c, l, false),
        _ => return None,
    })
}

impl Op {
    /// The registers it reads and the ones it writes.
    pub(super) fn touches(&self, reads: &mut Vec<Reg>, writes: &mut Vec<Reg>) {
        match *self {
            Op::Undef(d) | Op::Num(d, _) | Op::Bool(d, _) | Op::Nil(d) => writes.push(d),
            Op::Move(d, s) | Op::Not(d, s) | Op::Neg(d, s) | Op::Plus(d, s) | Op::BitNot(d, s) => {
                reads.push(s);
                writes.push(d);
            }
            Op::Bin(d, a, b, _) | Op::Same(d, a, b, _) => {
                reads.push(a);
                reads.push(b);
                writes.push(d);
            }
            Op::Step(d, t, ..) => {
                reads.push(t);
                writes.push(t);
                writes.push(d);
            }
            Op::Jmp(_) => {}
            Op::Jump(c, ..) => reads.push(c),
        }
    }

    /// The type state after it, from the state before; `None` where it cannot run on these types.
    pub(super) fn apply(&self, st: &mut [Ty], at: impl Fn(Reg) -> usize) -> Option<()> {
        let prim = |t: Ty| t != Ty::Any;
        match *self {
            Op::Undef(d) => st[at(d)] = Ty::Undef,
            Op::Nil(d) => st[at(d)] = Ty::Null,
            Op::Num(d, _) => st[at(d)] = Ty::Num,
            Op::Bool(d, _) => st[at(d)] = Ty::Bool,
            Op::Move(d, s) => {
                let t = st[at(s)];
                prim(t).then_some(())?;
                st[at(d)] = t;
            }
            Op::Bin(d, a, b, k) => {
                (st[at(a)].is_num() && st[at(b)].is_num()).then_some(())?;
                st[at(d)] = match k {
                    _ if k.compares() => Ty::Bool,
                    _ if k.ints() => Ty::Int,
                    _ => Ty::Num,
                };
            }
            Op::Same(d, a, b, _) => {
                (prim(st[at(a)]) && prim(st[at(b)])).then_some(())?;
                st[at(d)] = Ty::Bool;
            }
            Op::Not(d, a) => {
                prim(st[at(a)]).then_some(())?;
                st[at(d)] = Ty::Bool;
            }
            Op::Neg(d, a) => {
                st[at(a)].is_num().then_some(())?;
                st[at(d)] = Ty::Num;
            }
            Op::Plus(d, a) => {
                let t = st[at(a)];
                t.is_num().then_some(())?;
                st[at(d)] = t;
            }
            Op::BitNot(d, a) => {
                st[at(a)].is_num().then_some(())?;
                st[at(d)] = Ty::Int;
            }
            Op::Step(d, t, ..) => {
                st[at(t)].is_num().then_some(())?;
                st[at(t)] = Ty::Num;
                st[at(d)] = Ty::Num;
            }
            Op::Jmp(_) => {}
            Op::Jump(c, ..) => prim(st[at(c)]).then_some(())?,
        }
        Some(())
    }
}

/// The loop `head..=back` as the tier will compile it.
pub(super) struct Region {
    pub head: usize,
    pub ops: Vec<Op>,
    /// The registers the loop touches, each with the type it is entered with.
    pub regs: Vec<(Reg, Ty)>,
    /// Which of them the loop writes (by place in `regs`).
    pub written: Vec<bool>,
    /// The types before each instruction; `None` for one nothing reaches.
    pub states: Vec<Option<Vec<Ty>>>,
}

impl Region {
    pub(super) fn index(&self, r: Reg) -> usize {
        self.regs
            .binary_search_by_key(&r, |x| x.0)
            .expect("a register the loop touches")
    }
}

/// Decodes and types the loop; `tag(r)` is the tag of what register `r` holds now. `None` if any instruction or
/// type is outside what the tier compiles.
pub(super) fn region(ins: &[I], ks: &[K], head: usize, back: usize, tag: impl Fn(Reg) -> u64) -> Option<Region> {
    let mut ops = Vec::with_capacity(back - head + 1);
    let mut touched = Vec::new();
    let mut written = std::collections::BTreeSet::new();
    for &i in &ins[head..=back] {
        let op = decode(i, ks)?;
        let (mut reads, mut writes) = (Vec::new(), Vec::new());
        op.touches(&mut reads, &mut writes);
        touched.extend(reads);
        touched.extend(&writes);
        written.extend(writes);
        ops.push(op);
    }
    touched.sort_unstable();
    touched.dedup();
    let mut regs = Vec::with_capacity(touched.len());
    for r in touched {
        regs.push((r, Ty::of_tag(tag(r))?));
    }
    let mut reg = Region {
        head,
        ops,
        written: regs.iter().map(|(r, _)| written.contains(r)).collect(),
        states: vec![None; back - head + 1],
        regs,
    };
    let n = reg.ops.len();
    reg.states[0] = Some(reg.regs.iter().map(|x| x.1).collect());
    let mut work = vec![0usize];
    let mut guard = 0usize;
    while let Some(i) = work.pop() {
        guard += 1;
        if guard > 64 * (n + 8) {
            return None;
        }
        let mut st = reg.states[i].clone()?;
        let op = reg.ops[i];
        let at = |r: Reg| reg.index(r);
        op.apply(&mut st, at)?;
        let mut next: Vec<usize> = Vec::new();
        match op {
            Op::Jmp(l) => next.extend(target(l, head, n)),
            Op::Jump(_, l, _) => {
                next.extend(target(l, head, n));
                if i + 1 < n {
                    next.push(i + 1);
                }
            }
            _ => {
                if i + 1 < n {
                    next.push(i + 1);
                }
            }
        }
        for j in next {
            let merged = match &reg.states[j] {
                None => Some(st.clone()),
                Some(old) => {
                    let m: Vec<Ty> = old.iter().zip(&st).map(|(a, b)| a.join(*b)).collect();
                    (m != *old).then_some(m)
                }
            };
            if let Some(m) = merged {
                reg.states[j] = Some(m);
                work.push(j);
            }
        }
    }
    Some(reg)
}

/// The place of a jump's target within the loop, if it is inside.
pub(super) fn target(l: u32, head: usize, n: usize) -> Option<usize> {
    let l = l as usize;
    (l >= head && l < head + n).then(|| l - head)
}
