//! The tier's second form, for a loop that is not all numbers: every instruction becomes the machine code of its own
//! case, working on the frame's registers where they are, so nothing needs to be carried across instructions and
//! nothing needs writing back when the loop leaves.
//!
//! The instructions it knows (numbers, booleans, moves, jumps) run in place, each behind a check of the tags it
//! needs; when a tag is not the expected one, or the instruction is one the tier does not know, the machine runs
//! that one instruction itself (`Env::step`) and the loop goes on from where it says. So a loop with a call or a
//! property read in it is compiled too, and what the machine does for those is exactly what it did before.

use std::collections::HashMap;

use cranelift_codegen::ir::condcodes::{FloatCC, IntCC};
use cranelift_codegen::ir::{types, AbiParam, Block, InstBuilder, MemFlagsData, SigRef, Signature, Value};
use cranelift_frontend::FunctionBuilder;

use super::analysis::{decode, target, Bk, Op};
use super::lower::{int32, rem, Jit};
use super::{Entry, Env, RET};
use crate::logic::value::V;
use crate::logic::vm::{Code, Reg, I, NONE};

const SLOT: i32 = 16;
const PAYLOAD: i32 = 8;

/// The tags of the values that own nothing: `undefined`, `null`, booleans, numbers.
const BOUND: i64 = 4;
const NUM: u64 = 3;
const BOOL: u64 = 2;

extern "C" fn opaque(env: *mut Env<'static>, pc: u32) -> u32 {
    // SAFETY: the loop was entered with an `Env` that outlives the call.
    unsafe { ((*env).step)(pc) }
}

extern "C" fn quick(env: *mut Env<'static>, pc: u32) -> u32 {
    // SAFETY: as for `opaque`.
    unsafe { ((*env).quick)(pc) }
}

extern "C" fn drop_reg(p: *mut V) {
    // SAFETY: a register of the frame the loop runs on.
    unsafe { *p = V::Undef };
}

extern "C" fn clone_reg(dst: *mut V, src: *const V) {
    // SAFETY: two registers of the frame.
    unsafe { *dst = (*src).clone() };
}

extern "C" fn truthy_reg(p: *const V) -> u32 {
    // SAFETY: a register of the frame.
    unsafe { (*p).truthy() as u32 }
}

impl Jit {
    /// Compiles the loop `head..=back` of `code` as the machine does not run it, or `None` when it holds an
    /// instruction the tier cannot hand back to the machine.
    pub(super) fn build_tmpl(&mut self, code: &Code, head: usize, back: usize) -> Option<Entry> {
        for i in &code.ins[head..=back] {
            if matches!(i, I::Try(_) | I::TryEnd | I::CatchEnd | I::FinallyEnd) {
                return None;
            }
        }
        self.define(|func, fctx, aux, cfg| {
            let mut t = Tmpl::new(func, fctx, aux, code, head, back);
            if t.run() {
                t.b.seal_all_blocks();
                t.b.finalize(cfg);
                true
            } else {
                false
            }
        })
    }
}

struct Tmpl<'a, 'b> {
    b: FunctionBuilder<'a>,
    code: &'b Code,
    head: usize,
    n: usize,
    regs: Value,
    env: Value,
    blocks: Vec<Option<Block>>,
    /// The registers whose tag is known at this point, by tag; forgotten wherever the way in is not one.
    known: HashMap<Reg, u64>,
    sig_opaque: SigRef,
    sig_ptr: SigRef,
    sig_two: SigRef,
    sig_truthy: SigRef,
    sig_fmod: Signature,
}

impl<'a, 'b> Tmpl<'a, 'b> {
    fn new(
        func: &'a mut cranelift_codegen::ir::Function,
        fctx: &'a mut cranelift_frontend::FunctionBuilderContext,
        aux: Signature,
        code: &'b Code,
        head: usize,
        back: usize,
    ) -> Self {
        let mut b = FunctionBuilder::new(func, fctx);
        let entry = b.create_block();
        b.append_block_params_for_function_params(entry);
        b.switch_to_block(entry);
        let (regs, env) = (b.block_params(entry)[0], b.block_params(entry)[1]);
        let sig = |b: &mut FunctionBuilder<'_>, params: &[types::Type], ret: Option<types::Type>| {
            let mut s = aux.clone();
            s.params.clear();
            s.returns.clear();
            for p in params {
                s.params.push(AbiParam::new(*p));
            }
            if let Some(r) = ret {
                s.returns.push(AbiParam::new(r));
            }
            b.import_signature(s)
        };
        let sig_opaque = sig(&mut b, &[types::I64, types::I32], Some(types::I32));
        let sig_ptr = sig(&mut b, &[types::I64], None);
        let sig_two = sig(&mut b, &[types::I64, types::I64], None);
        let sig_truthy = sig(&mut b, &[types::I64], Some(types::I32));
        let mut sig_fmod = aux;
        sig_fmod.params.clear();
        sig_fmod.returns.clear();
        sig_fmod.params.push(AbiParam::new(types::F64));
        sig_fmod.params.push(AbiParam::new(types::F64));
        sig_fmod.returns.push(AbiParam::new(types::F64));
        Tmpl {
            b,
            code,
            head,
            n: back - head + 1,
            regs,
            env,
            blocks: Vec::new(),
            known: HashMap::new(),
            sig_opaque,
            sig_ptr,
            sig_two,
            sig_truthy,
            sig_fmod,
        }
    }

    fn off(r: Reg) -> i32 {
        r as i32 * SLOT
    }

    fn iconst(&mut self, ty: types::Type, n: i64) -> Value {
        self.b.ins().iconst(ty, n)
    }

    fn tag(&mut self, r: Reg) -> Value {
        self.b
            .ins()
            .load(types::I64, MemFlagsData::trusted(), self.regs, Self::off(r))
    }

    fn f64_of(&mut self, r: Reg) -> Value {
        self.b
            .ins()
            .load(types::F64, MemFlagsData::trusted(), self.regs, Self::off(r) + PAYLOAD)
    }

    fn byte_of(&mut self, r: Reg) -> Value {
        self.b
            .ins()
            .uload8(types::I64, MemFlagsData::trusted(), self.regs, Self::off(r) + PAYLOAD)
    }

    fn ptr(&mut self, r: Reg) -> Value {
        self.b.ins().iadd_imm_s(self.regs, Self::off(r) as i64)
    }

    fn call(&mut self, sig: SigRef, f: usize, args: &[Value]) -> Option<Value> {
        let callee = self.iconst(types::I64, f as i64);
        let c = self.b.ins().call_indirect(sig, callee, args);
        self.b.inst_results(c).first().copied()
    }

    /// Before a primitive is written to `r`: whatever it held that owns something is let go.
    fn release(&mut self, r: Reg) {
        if self.known.get(&r).is_some_and(|t| (*t as i64) < BOUND) {
            return;
        }
        let tag = self.tag(r);
        let (gone, done) = (self.b.create_block(), self.b.create_block());
        self.b.set_cold_block(gone);
        let owns = self.b.ins().icmp_imm_s(IntCC::SignedGreaterThanOrEqual, tag, BOUND);
        self.b.ins().brif(owns, gone, &[], done, &[]);
        self.b.switch_to_block(gone);
        let p = self.ptr(r);
        self.call(self.sig_ptr, drop_reg as *const () as usize, &[p]);
        self.b.ins().jump(done, &[]);
        self.b.switch_to_block(done);
    }

    fn put_tag(&mut self, r: Reg, tag: u64) {
        let t = self.iconst(types::I64, tag as i64);
        self.b.ins().store(MemFlagsData::trusted(), t, self.regs, Self::off(r));
        self.known.insert(r, tag);
    }

    /// A number into `r`.
    fn put_num(&mut self, r: Reg, v: Value) {
        self.release(r);
        self.put_tag(r, NUM);
        self.b
            .ins()
            .store(MemFlagsData::trusted(), v, self.regs, Self::off(r) + PAYLOAD);
    }

    /// A boolean (a 0 or 1 of any integer width) into `r`.
    fn put_bool(&mut self, r: Reg, v: Value) {
        self.release(r);
        self.put_tag(r, BOOL);
        let w = if self.b.func.dfg.value_type(v) == types::I64 {
            v
        } else {
            self.b.ins().uextend(types::I64, v)
        };
        self.b
            .ins()
            .istore8(MemFlagsData::trusted(), w, self.regs, Self::off(r) + PAYLOAD);
    }

    /// A value with no payload (`undefined`, `null`) into `r`.
    fn put_bare(&mut self, r: Reg, tag: u64) {
        self.release(r);
        self.put_tag(r, tag);
    }

    /// Branches to a block that goes on, or to one that has the machine run the instruction at `pc` when `bad` holds.
    /// Returns the block for the machine's way and the one both ways rejoin at.
    fn guard(&mut self, bad: Value) -> (Block, Block) {
        let (slow, fast, done) = (self.b.create_block(), self.b.create_block(), self.b.create_block());
        self.b.set_cold_block(slow);
        self.b.ins().brif(bad, slow, &[], fast, &[]);
        self.b.switch_to_block(fast);
        (slow, done)
    }

    /// `1` when any of `regs` does not hold a number.
    fn not_numbers(&mut self, regs: &[Reg]) -> Value {
        let mut bad = self.iconst(types::I8, 0);
        let mut seen: Vec<Reg> = Vec::new();
        for &r in regs {
            if seen.contains(&r) || self.known.get(&r) == Some(&NUM) {
                continue;
            }
            seen.push(r);
            let t = self.tag(r);
            let ne = self.b.ins().icmp_imm_s(IntCC::NotEqual, t, NUM as i64);
            bad = self.b.ins().bor(bad, ne);
        }
        bad
    }

    /// The machine's way for the instruction at `pc`, from `slow`: it runs, and the loop goes on at `done`, or leaves
    /// where the machine says.
    fn machine(&mut self, slow: Block, done: Block, pc: usize, to: Option<u32>) {
        self.b.switch_to_block(slow);
        self.hand_over(pc, to, done);
        self.b.switch_to_block(done);
    }

    /// Has the machine run the instruction at `pc`, then goes on at `next` when it went on to the next instruction,
    /// to `to` when it jumped there, and otherwise leaves the loop with what the machine answered.
    fn hand_over(&mut self, pc: usize, to: Option<u32>, next: Block) {
        let at = self.iconst(types::I32, pc as i64);
        let ret = self
            .call(self.sig_opaque, opaque as *const () as usize, &[self.env, at])
            .expect("a place to go on at");
        let ok = self.b.ins().icmp_imm_s(IntCC::Equal, ret, pc as i64 + 1);
        let off = self.b.create_block();
        self.b.set_cold_block(off);
        self.b.ins().brif(ok, next, &[], off, &[]);
        self.b.switch_to_block(off);
        if let Some(l) = to {
            if let Some(Some(tb)) = target(l, self.head, self.n).map(|t| self.blocks[t]) {
                let hit = self.b.ins().icmp_imm_s(IntCC::Equal, ret, l as i64);
                let out = self.b.create_block();
                self.b.ins().brif(hit, tb, &[], out, &[]);
                self.b.switch_to_block(out);
            }
        }
        self.b.ins().return_(&[ret]);
    }

    fn jump_to(&mut self, l: u32) {
        match target(l, self.head, self.n).and_then(|t| self.blocks[t]) {
            Some(b) => {
                self.b.ins().jump(b, &[]);
            }
            None => {
                let to = self.iconst(types::I32, l as i64);
                self.b.ins().return_(&[to]);
            }
        }
    }

    /// Branches to the place `l` when `cond`, else to `after`.
    fn branch(&mut self, cond: Value, l: u32, after: Block) {
        match target(l, self.head, self.n).and_then(|t| self.blocks[t]) {
            Some(b) => {
                self.b.ins().brif(cond, b, &[], after, &[]);
            }
            None => {
                let out = self.b.create_block();
                self.b.set_cold_block(out);
                self.b.ins().brif(cond, out, &[], after, &[]);
                self.b.switch_to_block(out);
                let to = self.iconst(types::I32, l as i64);
                self.b.ins().return_(&[to]);
            }
        }
    }

    /// The truth of register `c`, as a byte.
    fn truth(&mut self, c: Reg) -> Value {
        let tag = self.tag(c);
        let (isb, other, done) = (self.b.create_block(), self.b.create_block(), self.b.create_block());
        self.b.append_block_param(done, types::I64);
        let known = self.known.get(&c) == Some(&BOOL);
        if known {
            self.b.ins().jump(isb, &[]);
        } else {
            let yes = self.b.ins().icmp_imm_s(IntCC::Equal, tag, BOOL as i64);
            self.b.ins().brif(yes, isb, &[], other, &[]);
        }
        self.b.switch_to_block(isb);
        let v = self.byte_of(c);
        self.b.ins().jump(done, &[v.into()]);
        self.b.switch_to_block(other);
        if known {
            // Nothing jumps here.
            let z = self.iconst(types::I64, 0);
            self.b.ins().jump(done, &[z.into()]);
        } else {
            self.b.set_cold_block(other);
            let p = self.ptr(c);
            let v = self
                .call(self.sig_truthy, truthy_reg as *const () as usize, &[p])
                .expect("a truth");
            let v = self.b.ins().uextend(types::I64, v);
            self.b.ins().jump(done, &[v.into()]);
        }
        self.b.switch_to_block(done);
        self.b.block_params(done)[0]
    }

    fn run(&mut self) -> bool {
        let (head, n) = (self.head, self.n);
        let ins = &self.code.ins[head..head + n];
        let mut lead = vec![false; n + 1];
        lead[0] = true;
        let mark = |l: u32, lead: &mut Vec<bool>| {
            if let Some(t) = target(l, head, n) {
                lead[t] = true;
            }
        };
        for (i, ins) in ins.iter().enumerate() {
            let jumps = jump_of(ins);
            if let Some(l) = jumps {
                mark(l, &mut lead);
                lead[i + 1] = true;
            }
        }
        self.blocks = lead.iter().take(n).map(|&l| l.then(|| self.b.create_block())).collect();
        let Some(first) = self.blocks[0] else { return false };
        self.b.ins().jump(first, &[]);
        let mut live = false;
        for i in 0..n {
            if let Some(bl) = self.blocks[i] {
                if live {
                    self.b.ins().jump(bl, &[]);
                }
                self.b.switch_to_block(bl);
                self.known.clear();
            } else if !live {
                continue;
            }
            let ins = self.code.ins[head + i];
            live = self.one(head + i, ins);
        }
        if live {
            let to = self.iconst(types::I32, (head + n) as i64);
            self.b.ins().return_(&[to]);
        }
        true
    }

    /// The instruction at `pc`; whether the one after it can be reached from it.
    fn one(&mut self, pc: usize, ins: I) -> bool {
        let Some(op) = decode(ins, &self.code.k) else {
            return self.other(pc, ins);
        };
        match op {
            Op::Undef(d) => self.put_bare(d, 0),
            Op::Nil(d) => self.put_bare(d, 1),
            Op::Num(d, x) => {
                let v = self.b.ins().f64const(x);
                self.put_num(d, v);
            }
            Op::Bool(d, x) => {
                let v = self.iconst(types::I64, x as i64);
                self.put_bool(d, v);
            }
            Op::Move(d, s) => self.mov(pc, d, s),
            Op::Bin(d, a, b, k) => self.bin(pc, d, a, b, k),
            Op::Same(d, a, b, neg) => {
                let bad = self.not_numbers(&[a, b]);
                let (slow, done) = self.guard(bad);
                let (x, y) = (self.f64_of(a), self.f64_of(b));
                let cc = if neg { FloatCC::NotEqual } else { FloatCC::Equal };
                let c = self.b.ins().fcmp(cc, x, y);
                self.put_bool(d, c);
                self.b.ins().jump(done, &[]);
                self.machine(slow, done, pc, None);
                self.known.clear();
                self.known.insert(d, BOOL);
            }
            Op::Not(d, a) => {
                let t = self.tag(a);
                let bad = self.b.ins().icmp_imm_s(IntCC::NotEqual, t, BOOL as i64);
                let (slow, done) = self.guard(bad);
                let v = self.byte_of(a);
                let c = self.b.ins().icmp_imm_s(IntCC::Equal, v, 0);
                self.put_bool(d, c);
                self.b.ins().jump(done, &[]);
                self.machine(slow, done, pc, None);
                self.known.clear();
                self.known.insert(d, BOOL);
            }
            Op::Neg(d, a) | Op::Plus(d, a) => {
                let bad = self.not_numbers(&[a]);
                let (slow, done) = self.guard(bad);
                let x = self.f64_of(a);
                let v = if matches!(op, Op::Neg(..)) {
                    self.b.ins().fneg(x)
                } else {
                    x
                };
                self.put_num(d, v);
                self.b.ins().jump(done, &[]);
                self.machine(slow, done, pc, None);
                self.known.clear();
                // Unary `+` of a BigInt throws; `-` of one gives a BigInt.
                if matches!(op, Op::Plus(..)) {
                    self.known.insert(d, NUM);
                }
            }
            Op::BitNot(d, a) => {
                let bad = self.not_numbers(&[a]);
                let (slow, done) = self.guard(bad);
                let x = self.f64_of(a);
                let i = int32(&mut self.b, x);
                let v = self.b.ins().bnot(i);
                let w = self.b.ins().sextend(types::I64, v);
                let f = self.b.ins().fcvt_from_sint(types::F64, w);
                self.put_num(d, f);
                self.b.ins().jump(done, &[]);
                self.machine(slow, done, pc, None);
                self.known.clear();
            }
            Op::Step(d, t, inc, prefix) => {
                let bad = self.not_numbers(&[t]);
                let (slow, done) = self.guard(bad);
                let x = self.f64_of(t);
                let one = self.b.ins().f64const(1.0);
                let new = if inc {
                    self.b.ins().fadd(x, one)
                } else {
                    self.b.ins().fsub(x, one)
                };
                self.put_num(t, new);
                self.put_num(d, if prefix { new } else { x });
                self.b.ins().jump(done, &[]);
                self.machine(slow, done, pc, None);
                self.known.clear();
            }
            Op::Jmp(l) => {
                self.jump_to(l);
                return false;
            }
            Op::Jump(c, l, when) => {
                let truth = self.truth(c);
                let after = self.after(pc);
                let cond = if when {
                    self.b.ins().icmp_imm_s(IntCC::NotEqual, truth, 0)
                } else {
                    self.b.ins().icmp_imm_s(IntCC::Equal, truth, 0)
                };
                self.branch(cond, l, after);
                self.close(pc, after);
                return false;
            }
        }
        true
    }

    /// An instruction the tier does not compile, or compiles by its tag.
    fn other(&mut self, pc: usize, ins: I) -> bool {
        match ins {
            I::JmpNullish(c, l) | I::JmpNotNullish(c, l) => {
                let t = self.tag(c);
                let nullish = self.b.ins().icmp_imm_s(IntCC::UnsignedLessThan, t, 2);
                let after = self.after(pc);
                let cond = if matches!(ins, I::JmpNullish(..)) {
                    nullish
                } else {
                    self.b.ins().icmp_imm_s(IntCC::Equal, nullish, 0)
                };
                self.branch(cond, l, after);
                self.close(pc, after);
                false
            }
            I::JmpDef(c, l) => {
                let t = self.tag(c);
                let cond = self.b.ins().icmp_imm_s(IntCC::NotEqual, t, 0);
                let after = self.after(pc);
                self.branch(cond, l, after);
                self.close(pc, after);
                false
            }
            I::Lookup { exit, .. } | I::LookupIdx { exit, .. } => {
                let to = (exit != NONE).then_some(exit);
                self.generic(pc, to)
            }
            I::ForInNext(_, _, l) | I::ForOfNext(_, l) => self.generic(pc, Some(l)),
            I::Ret(r) => {
                // The value goes to where the caller looks for it, and the register it was in is left empty.
                let t = self.tag(r);
                let w = self
                    .b
                    .ins()
                    .load(types::I64, MemFlagsData::trusted(), self.regs, Self::off(r) + PAYLOAD);
                self.b.ins().store(MemFlagsData::trusted(), t, self.env, 0);
                self.b.ins().store(MemFlagsData::trusted(), w, self.env, PAYLOAD);
                self.put_tag(r, 0);
                let done = self.iconst(types::I32, RET as i64);
                self.b.ins().return_(&[done]);
                false
            }
            I::RetUndef => {
                let z = self.iconst(types::I64, 0);
                self.b.ins().store(MemFlagsData::trusted(), z, self.env, 0);
                let done = self.iconst(types::I32, RET as i64);
                self.b.ins().return_(&[done]);
                false
            }
            I::Get(..) | I::Set(..) => {
                let at = self.iconst(types::I32, pc as i64);
                let hit = self
                    .call(self.sig_opaque, quick as *const () as usize, &[self.env, at])
                    .expect("an answer");
                let (next, miss) = (self.b.create_block(), self.b.create_block());
                self.b.set_cold_block(miss);
                self.b.ins().brif(hit, next, &[], miss, &[]);
                self.b.switch_to_block(miss);
                self.hand_over(pc, None, next);
                self.b.switch_to_block(next);
                self.known.clear();
                true
            }
            I::Throw(_) | I::Tdz(_) => {
                self.generic(pc, None);
                false
            }
            _ => self.generic(pc, None),
        }
    }

    /// The block after the instruction at `pc`: its own when something jumps there, else a fresh one that leaves.
    fn after(&mut self, pc: usize) -> Block {
        match self.blocks.get(pc - self.head + 1).copied().flatten() {
            Some(b) => b,
            None => self.b.create_block(),
        }
    }

    /// Finishes a conditional jump at `pc` whose way on was `after`: when no block of the loop starts there, the
    /// loop leaves to it.
    fn close(&mut self, pc: usize, after: Block) {
        if self.blocks.get(pc - self.head + 1).copied().flatten().is_none() {
            self.b.switch_to_block(after);
            let to = self.iconst(types::I32, pc as i64 + 1);
            self.b.ins().return_(&[to]);
        }
    }

    /// The machine runs the instruction; the loop goes on at the next one, or at `to`.
    fn generic(&mut self, pc: usize, to: Option<u32>) -> bool {
        let next = self.b.create_block();
        self.hand_over(pc, to, next);
        self.b.switch_to_block(next);
        self.known.clear();
        true
    }

    fn mov(&mut self, pc: usize, d: Reg, s: Reg) {
        if d == s {
            return;
        }
        let t = self.tag(s);
        let (prim, heap, done) = (self.b.create_block(), self.b.create_block(), self.b.create_block());
        self.b.set_cold_block(heap);
        let owns = self.b.ins().icmp_imm_s(IntCC::SignedGreaterThanOrEqual, t, BOUND);
        self.b.ins().brif(owns, heap, &[], prim, &[]);
        self.b.switch_to_block(heap);
        let (pd, ps) = (self.ptr(d), self.ptr(s));
        self.call(self.sig_two, clone_reg as *const () as usize, &[pd, ps]);
        self.b.ins().jump(done, &[]);
        self.b.switch_to_block(prim);
        self.release(d);
        let w = self
            .b
            .ins()
            .load(types::I64, MemFlagsData::trusted(), self.regs, Self::off(s) + PAYLOAD);
        self.b.ins().store(MemFlagsData::trusted(), t, self.regs, Self::off(d));
        self.b
            .ins()
            .store(MemFlagsData::trusted(), w, self.regs, Self::off(d) + PAYLOAD);
        self.b.ins().jump(done, &[]);
        self.b.switch_to_block(done);
        self.known.remove(&d);
        let _ = pc;
    }

    fn bin(&mut self, pc: usize, d: Reg, a: Reg, b: Reg, k: Bk) {
        let bad = self.not_numbers(&[a, b]);
        let (slow, done) = self.guard(bad);
        let (x, y) = (self.f64_of(a), self.f64_of(b));
        let mut result = NUM;
        match k {
            Bk::Add | Bk::Sub | Bk::Mul | Bk::Div | Bk::Rem => {
                let v = match k {
                    Bk::Add => self.b.ins().fadd(x, y),
                    Bk::Sub => self.b.ins().fsub(x, y),
                    Bk::Mul => self.b.ins().fmul(x, y),
                    Bk::Div => self.b.ins().fdiv(x, y),
                    _ => {
                        let sig = self.sig_fmod.clone();
                        rem(&mut self.b, &sig, x, y)
                    }
                };
                self.put_num(d, v);
            }
            Bk::Lt | Bk::Gt | Bk::Le | Bk::Ge | Bk::Eq | Bk::Ne => {
                let cc = match k {
                    Bk::Lt => FloatCC::LessThan,
                    Bk::Gt => FloatCC::GreaterThan,
                    Bk::Le => FloatCC::LessThanOrEqual,
                    Bk::Ge => FloatCC::GreaterThanOrEqual,
                    Bk::Eq => FloatCC::Equal,
                    _ => FloatCC::NotEqual,
                };
                let c = self.b.ins().fcmp(cc, x, y);
                self.put_bool(d, c);
                result = BOOL;
            }
            _ => {
                let (xi, yi) = (int32(&mut self.b, x), int32(&mut self.b, y));
                let v = match k {
                    Bk::And => self.b.ins().band(xi, yi),
                    Bk::Or => self.b.ins().bor(xi, yi),
                    Bk::Xor => self.b.ins().bxor(xi, yi),
                    Bk::Shl => self.b.ins().ishl(xi, yi),
                    Bk::Shr => self.b.ins().sshr(xi, yi),
                    _ => self.b.ins().ushr(xi, yi),
                };
                let w = if k == Bk::UShr {
                    self.b.ins().uextend(types::I64, v)
                } else {
                    self.b.ins().sextend(types::I64, v)
                };
                let f = self.b.ins().fcvt_from_sint(types::F64, w);
                self.put_num(d, f);
            }
        }
        self.b.ins().jump(done, &[]);
        self.machine(slow, done, pc, None);
        self.known.clear();
        // The machine's own way may give anything but for a comparison (`-` of a BigInt gives a BigInt, `+` may join
        // strings), so only a boolean is known after it.
        if result == BOOL {
            self.known.insert(d, BOOL);
        }
    }
}

/// The place the instruction jumps to, when it can.
fn jump_of(i: &I) -> Option<u32> {
    match *i {
        I::Jmp(l)
        | I::Back(l, _)
        | I::JmpT(_, l)
        | I::BackT(_, l, _)
        | I::JmpF(_, l)
        | I::JmpNullish(_, l)
        | I::JmpNotNullish(_, l)
        | I::JmpDef(_, l)
        | I::ForInNext(_, _, l)
        | I::ForOfNext(_, l) => Some(l),
        I::Lookup { exit, .. } | I::LookupIdx { exit, .. } if exit != NONE => Some(exit),
        _ => None,
    }
}
