//! A loop's instructions as Cranelift IR, and the code it makes.

use std::cell::RefCell;

use cranelift_codegen::ir::condcodes::{FloatCC, IntCC};
use cranelift_codegen::ir::{types, AbiParam, Block, InstBuilder, MemFlagsData, Signature, Value};
use cranelift_codegen::settings::{self, Configurable};
use cranelift_codegen::Context;
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext, Variable};
use cranelift_jit::{ArenaMemoryProvider, JITBuilder, JITModule};
use cranelift_module::{default_libcall_names, Linkage, Module};

use super::analysis::{region, target, Bk, Op, Region, Ty};
use super::{Entry, Stats, MAX_CODE, NO_ENTRY};
use crate::logic::value::V;
use crate::logic::vm::{Code, Reg};

// The tier reads and writes the frame's registers as the tag word and the payload next to it.
const _: () = assert!(std::mem::size_of::<V>() == 16);
const SLOT: i32 = 16;
const PAYLOAD: i32 = 8;

pub(super) struct Jit {
    module: JITModule,
    ctx: Context,
    fctx: FunctionBuilderContext,
    stats: Stats,
    serial: u32,
}

thread_local! {
    static JIT: RefCell<Option<Option<Jit>>> = const { RefCell::new(None) };
}

fn cap() -> usize {
    std::env::var("LYITE_JIT_MAX")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(MAX_CODE)
}

fn make() -> Option<Jit> {
    let mut flags = settings::builder();
    flags.set("opt_level", "speed").ok()?;
    flags.set("is_pic", "false").ok()?;
    flags.set("use_colocated_libcalls", "false").ok()?;
    flags.set("enable_verifier", "true").ok()?;
    let isa = cranelift_native::builder()
        .ok()?
        .finish(settings::Flags::new(flags))
        .ok()?;
    let mut builder = JITBuilder::with_isa(isa, default_libcall_names());
    builder.memory_provider(Box::new(ArenaMemoryProvider::new_with_size(cap()).ok()?));
    let module = JITModule::new(builder);
    Some(Jit {
        ctx: module.make_context(),
        module,
        fctx: FunctionBuilderContext::new(),
        stats: Stats::default(),
        serial: 0,
    })
}

pub(super) fn stats() -> Stats {
    JIT.with(|j| match &*j.borrow() {
        Some(Some(j)) => j.stats,
        _ => Stats::default(),
    })
}

/// Compiles the loop of `code` that starts at instruction `head` and ends at `back`, for the types `regs` hold.
pub(super) fn compile(code: &Code, head: usize, back: usize, regs: *mut V, fault: bool) -> Option<(Entry, bool)> {
    JIT.with(|cell| {
        // SAFETY: the registers named by instructions of `code` are inside its frame.
        let tag = |r: Reg| unsafe { *(regs.add(r as usize) as *const u64) };
        attempt(&mut cell.borrow_mut(), |jit| {
            if fault {
                panic!("a fault injected into the code generator");
            }
            match region(&code.ins, &code.k, head, back, tag) {
                Some(r) => jit.build(&r).map(|f| (f, false)),
                None if super::mixed() => jit.build_tmpl(code, head, back).map(|f| (f, true)),
                None => None,
            }
        })
    })
}

/// Compiles the whole of `code` as the machine does not run it: instruction by instruction, from its first.
pub(super) fn compile_whole(code: &Code, fault: bool) -> Option<Entry> {
    JIT.with(|cell| {
        attempt(&mut cell.borrow_mut(), |jit| {
            if fault {
                panic!("a fault injected into the code generator");
            }
            jit.build_tmpl(code, 0, code.ins.len() - 1)
        })
    })
}

/// Runs `build` on the thread's compiler. A loop it cannot compile, or that the code generator or its verifier
/// reports an error for, is refused: the machine runs it. A fault inside the code generator (a panic) refuses it
/// too and turns the tier off for the thread; the process, and the loop's result, go on.
fn attempt<T>(slot: &mut Option<Option<Jit>>, build: impl FnOnce(&mut Jit) -> Option<T>) -> Option<T> {
    if slot.is_none() {
        *slot = Some(make());
    }
    let jit = slot.as_mut()?.as_mut()?;
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| build(jit))) {
        Ok(Some(f)) => {
            jit.stats.compiled += 1;
            Some(f)
        }
        Ok(None) => {
            jit.stats.refused += 1;
            None
        }
        Err(_) => {
            *slot = Some(None);
            None
        }
    }
}

extern "C" fn fmod(x: f64, y: f64) -> f64 {
    x % y
}

impl Jit {
    fn build(&mut self, r: &Region) -> Option<Entry> {
        self.define(|func, fctx, aux, cfg| {
            let mut l = Lower::new(func, fctx, r, aux);
            if l.run() {
                l.b.seal_all_blocks();
                l.b.finalize(cfg);
                true
            } else {
                false
            }
        })
    }

    /// Makes a function of the entry's signature, filled in by `fill`, which says whether it made one.
    pub(super) fn define(
        &mut self,
        fill: impl FnOnce(
            &mut cranelift_codegen::ir::Function,
            &mut FunctionBuilderContext,
            Signature,
            cranelift_codegen::isa::TargetFrontendConfig,
        ) -> bool,
    ) -> Option<Entry> {
        let mut sig = self.module.make_signature();
        sig.params.push(AbiParam::new(types::I64));
        sig.params.push(AbiParam::new(types::I64));
        sig.returns.push(AbiParam::new(types::I32));
        self.serial += 1;
        let id = self
            .module
            .declare_function(&format!("loop{}", self.serial), Linkage::Export, &sig)
            .ok()?;
        self.ctx.func.signature = sig;
        let cfg = self.module.isa().frontend_config();
        let aux = self.module.make_signature();
        let ok = fill(&mut self.ctx.func, &mut self.fctx, aux, cfg);
        if !ok {
            // Part-way: the half-built function is dropped without finishing it.
            self.fctx = FunctionBuilderContext::new();
            self.module.clear_context(&mut self.ctx);
            return None;
        }
        let defined = self.module.define_function(id, &mut self.ctx);
        let size = self.ctx.compiled_code().map_or(0, |c| c.code_buffer().len());
        self.module.clear_context(&mut self.ctx);
        defined.ok()?;
        self.module.finalize_definitions().ok()?;
        self.stats.bytes += size;
        let p = self.module.get_finalized_function(id);
        // SAFETY: the function was compiled with the signature `Entry` has.
        Some(unsafe { std::mem::transmute::<*const u8, Entry>(p) })
    }
}

struct Lower<'a, 'b> {
    b: FunctionBuilder<'a>,
    r: &'b Region,
    regs: Value,
    f: Vec<Variable>,
    i: Vec<Variable>,
    rem_sig: Signature,
}

impl<'a, 'b> Lower<'a, 'b> {
    fn new(
        func: &'a mut cranelift_codegen::ir::Function,
        fctx: &'a mut FunctionBuilderContext,
        r: &'b Region,
        mut rem_sig: Signature,
    ) -> Self {
        rem_sig.params.push(AbiParam::new(types::F64));
        rem_sig.params.push(AbiParam::new(types::F64));
        rem_sig.returns.push(AbiParam::new(types::F64));
        let mut b = FunctionBuilder::new(func, fctx);
        let f = r.regs.iter().map(|_| b.declare_var(types::F64)).collect();
        let i = r.regs.iter().map(|_| b.declare_var(types::I64)).collect();
        let entry = b.create_block();
        b.append_block_params_for_function_params(entry);
        b.switch_to_block(entry);
        let regs = b.block_params(entry)[0];
        Lower {
            b,
            r,
            regs,
            f,
            i,
            rem_sig,
        }
    }

    fn off(r: Reg) -> i32 {
        r as i32 * SLOT
    }

    fn iconst(&mut self, ty: types::Type, n: i64) -> Value {
        self.b.ins().iconst(ty, n)
    }

    fn num(&mut self, k: usize) -> Value {
        self.b.use_var(self.f[k])
    }

    fn int(&mut self, k: usize) -> Value {
        self.b.use_var(self.i[k])
    }

    /// The truth of a register of type `t`, as a byte.
    fn truthy(&mut self, k: usize, t: Ty) -> Value {
        match t {
            Ty::Bool => {
                let v = self.int(k);
                self.b.ins().icmp_imm_s(IntCC::NotEqual, v, 0)
            }
            Ty::Num | Ty::Int => {
                let v = self.num(k);
                let z = self.b.ins().f64const(0.0);
                self.b.ins().fcmp(FloatCC::OrderedNotEqual, v, z)
            }
            _ => self.iconst(types::I8, 0),
        }
    }

    fn int32(&mut self, x: Value) -> Value {
        int32(&mut self.b, x)
    }

    /// Register `k`, of type `t`, as a 32-bit integer.
    fn i32_of(&mut self, k: usize, t: Ty) -> Value {
        if t == Ty::Int {
            let v = self.int(k);
            self.b.ins().ireduce(types::I32, v)
        } else {
            let x = self.num(k);
            self.int32(x)
        }
    }

    fn bool_var(&mut self, k: usize, c: Value) {
        let v = self.b.ins().uextend(types::I64, c);
        self.b.def_var(self.i[k], v);
    }

    fn num_var(&mut self, k: usize, v: Value) {
        self.b.def_var(self.f[k], v);
    }

    /// A 32-bit integer result into register `k`: as an integer too when it is a signed one.
    fn int_result(&mut self, k: usize, v: Value, unsigned: bool) {
        if unsigned {
            let w = self.b.ins().uextend(types::I64, v);
            let f = self.b.ins().fcvt_from_sint(types::F64, w);
            self.num_var(k, f);
        } else {
            let w = self.b.ins().sextend(types::I64, v);
            self.b.def_var(self.i[k], w);
            let f = self.b.ins().fcvt_from_sint(types::F64, w);
            self.num_var(k, f);
        }
    }

    /// Writes back what the loop changed, for the types the registers have at this edge.
    fn flush(&mut self, st: &[Ty]) -> bool {
        for (k, (r, _)) in self.r.regs.iter().enumerate() {
            if !self.r.written[k] {
                continue;
            }
            let t = st[k];
            if t == Ty::Any {
                return false;
            }
            let tag = self.iconst(types::I64, t.tag() as i64);
            self.b
                .ins()
                .store(MemFlagsData::trusted(), tag, self.regs, Self::off(*r));
            match t {
                Ty::Num | Ty::Int => {
                    let v = self.num(k);
                    self.b
                        .ins()
                        .store(MemFlagsData::trusted(), v, self.regs, Self::off(*r) + PAYLOAD);
                }
                Ty::Bool => {
                    let v = self.int(k);
                    self.b
                        .ins()
                        .istore8(MemFlagsData::trusted(), v, self.regs, Self::off(*r) + PAYLOAD);
                }
                _ => {}
            }
        }
        true
    }

    fn run(&mut self) -> bool {
        let n = self.r.ops.len();
        // Entry: every register holds what the loop was compiled for.
        let miss = self.b.create_block();
        let go = self.b.create_block();
        let mut bad = self.iconst(types::I8, 0);
        for (r, t) in &self.r.regs {
            let tag = self
                .b
                .ins()
                .load(types::I64, MemFlagsData::trusted(), self.regs, Self::off(*r));
            let ne = self.b.ins().icmp_imm_s(IntCC::NotEqual, tag, t.tag() as i64);
            bad = self.b.ins().bor(bad, ne);
        }
        self.b.ins().brif(bad, miss, &[], go, &[]);
        self.b.switch_to_block(miss);
        let none = self.iconst(types::I32, NO_ENTRY as i64);
        self.b.ins().return_(&[none]);
        self.b.switch_to_block(go);
        for (k, (r, t)) in self.r.regs.iter().enumerate() {
            match t {
                Ty::Num => {
                    let v = self
                        .b
                        .ins()
                        .load(types::F64, MemFlagsData::trusted(), self.regs, Self::off(*r) + PAYLOAD);
                    self.num_var(k, v);
                }
                Ty::Bool => {
                    let v =
                        self.b
                            .ins()
                            .uload8(types::I64, MemFlagsData::trusted(), self.regs, Self::off(*r) + PAYLOAD);
                    self.b.def_var(self.i[k], v);
                }
                _ => {}
            }
        }
        // The blocks: one at each place something jumps to or falls through to.
        let mut lead = vec![false; n + 1];
        lead[0] = true;
        for (i, op) in self.r.ops.iter().enumerate() {
            match *op {
                Op::Jmp(l) => {
                    if let Some(t) = target(l, self.r.head, n) {
                        lead[t] = true;
                    }
                }
                Op::Jump(_, l, _) => {
                    if let Some(t) = target(l, self.r.head, n) {
                        lead[t] = true;
                    }
                    lead[i + 1] = true;
                }
                _ => {}
            }
        }
        let blocks: Vec<Option<Block>> = lead.iter().take(n).map(|&l| l.then(|| self.b.create_block())).collect();
        let Some(first) = blocks[0] else { return false };
        self.b.ins().jump(first, &[]);
        let mut exits: Vec<(Block, u32, Vec<Ty>)> = Vec::new();
        let mut live = false;
        for i in 0..n {
            if let Some(bl) = blocks[i] {
                if live {
                    self.b.ins().jump(bl, &[]);
                }
                self.b.switch_to_block(bl);
                live = true;
            } else if !live {
                continue;
            }
            let Some(st) = self.r.states[i].clone() else {
                let none = self.iconst(types::I32, NO_ENTRY as i64);
                self.b.ins().return_(&[none]);
                live = false;
                continue;
            };
            let op = self.r.ops[i];
            let dest = |this: &mut Self, l: u32, exits: &mut Vec<(Block, u32, Vec<Ty>)>| -> Option<Block> {
                match target(l, this.r.head, n) {
                    Some(t) => blocks[t],
                    None => {
                        let e = this.b.create_block();
                        exits.push((e, l, st.clone()));
                        Some(e)
                    }
                }
            };
            match op {
                Op::Jmp(l) => {
                    let Some(to) = dest(self, l, &mut exits) else {
                        return false;
                    };
                    self.b.ins().jump(to, &[]);
                    live = false;
                }
                Op::Jump(c, l, when) => {
                    let Some(to) = dest(self, l, &mut exits) else {
                        return false;
                    };
                    let after = match blocks.get(i + 1).copied().flatten() {
                        Some(b) => b,
                        None => {
                            let e = self.b.create_block();
                            exits.push((e, (self.r.head + n) as u32, st.clone()));
                            e
                        }
                    };
                    let k = self.r.index(c);
                    let truth = self.truthy(k, st[k]);
                    if when {
                        self.b.ins().brif(truth, to, &[], after, &[]);
                    } else {
                        self.b.ins().brif(truth, after, &[], to, &[]);
                    }
                    live = false;
                }
                op => {
                    if !self.emit(op, &st) {
                        return false;
                    }
                }
            }
        }
        if live {
            let end = self.b.create_block();
            let st = self.r.states[n - 1].clone().unwrap_or_default();
            // The last instruction falls out of the loop only when it is not a jump, which a loop never ends on.
            self.b.ins().jump(end, &[]);
            self.b.switch_to_block(end);
            let _ = st;
            let none = self.iconst(types::I32, NO_ENTRY as i64);
            self.b.ins().return_(&[none]);
        }
        for (blk, pc, st) in exits {
            self.b.switch_to_block(blk);
            if !self.flush(&st) {
                return false;
            }
            let to = self.iconst(types::I32, pc as i64);
            self.b.ins().return_(&[to]);
        }
        true
    }

    fn emit(&mut self, op: Op, st: &[Ty]) -> bool {
        let at = |s: &Self, r: Reg| s.r.index(r);
        match op {
            Op::Undef(_) | Op::Nil(_) => {}
            Op::Num(d, n) => {
                let k = at(self, d);
                let v = self.b.ins().f64const(n);
                self.num_var(k, v);
            }
            Op::Bool(d, x) => {
                let k = at(self, d);
                let v = self.iconst(types::I64, x as i64);
                self.b.def_var(self.i[k], v);
            }
            Op::Move(d, s) => {
                let (kd, ks) = (at(self, d), at(self, s));
                match st[ks] {
                    Ty::Num | Ty::Int => {
                        let v = self.num(ks);
                        self.num_var(kd, v);
                        if st[ks] == Ty::Int {
                            let w = self.int(ks);
                            self.b.def_var(self.i[kd], w);
                        }
                    }
                    Ty::Bool => {
                        let v = self.int(ks);
                        self.b.def_var(self.i[kd], v);
                    }
                    _ => {}
                }
            }
            Op::Bin(d, a, b, k) => {
                let (kd, ka, kb) = (at(self, d), at(self, a), at(self, b));
                self.bin(kd, (ka, st[ka]), (kb, st[kb]), k);
            }
            Op::Same(d, a, b, neg) => {
                let (kd, ka, kb) = (at(self, d), at(self, a), at(self, b));
                let c = match (st[ka], st[kb]) {
                    (x, y) if x.is_num() && y.is_num() => {
                        let (x, y) = (self.num(ka), self.num(kb));
                        let cc = if neg { FloatCC::NotEqual } else { FloatCC::Equal };
                        self.b.ins().fcmp(cc, x, y)
                    }
                    (Ty::Bool, Ty::Bool) => {
                        let (x, y) = (self.int(ka), self.int(kb));
                        let cc = if neg { IntCC::NotEqual } else { IntCC::Equal };
                        self.b.ins().icmp(cc, x, y)
                    }
                    (x, y) => self.iconst(types::I8, ((x == y) != neg) as i64),
                };
                self.bool_var(kd, c);
            }
            Op::Not(d, a) => {
                let (kd, ka) = (at(self, d), at(self, a));
                let c = match st[ka] {
                    Ty::Bool => {
                        let v = self.int(ka);
                        self.b.ins().icmp_imm_s(IntCC::Equal, v, 0)
                    }
                    Ty::Num | Ty::Int => {
                        let v = self.num(ka);
                        let z = self.b.ins().f64const(0.0);
                        self.b.ins().fcmp(FloatCC::UnorderedOrEqual, v, z)
                    }
                    _ => self.iconst(types::I8, 1),
                };
                self.bool_var(kd, c);
            }
            Op::Neg(d, a) => {
                let (kd, ka) = (at(self, d), at(self, a));
                let x = self.num(ka);
                let v = self.b.ins().fneg(x);
                self.num_var(kd, v);
            }
            Op::Plus(d, a) => {
                let (kd, ka) = (at(self, d), at(self, a));
                let v = self.num(ka);
                self.num_var(kd, v);
                if st[ka] == Ty::Int {
                    let w = self.int(ka);
                    self.b.def_var(self.i[kd], w);
                }
            }
            Op::BitNot(d, a) => {
                let (kd, ka) = (at(self, d), at(self, a));
                let i = self.i32_of(ka, st[ka]);
                let v = self.b.ins().bnot(i);
                self.int_result(kd, v, false);
            }
            Op::Step(d, t, inc, prefix) => {
                let (kd, kt) = (at(self, d), at(self, t));
                let x = self.num(kt);
                let one = self.b.ins().f64const(1.0);
                let new = if inc {
                    self.b.ins().fadd(x, one)
                } else {
                    self.b.ins().fsub(x, one)
                };
                self.num_var(kt, new);
                self.num_var(kd, if prefix { new } else { x });
            }
            Op::Jmp(_) | Op::Jump(..) => return false,
        }
        true
    }

    fn bin(&mut self, kd: usize, a: (usize, Ty), b: (usize, Ty), k: Bk) {
        if k.ints() || k == Bk::UShr {
            let (x, y) = (self.i32_of(a.0, a.1), self.i32_of(b.0, b.1));
            let v = match k {
                Bk::And => self.b.ins().band(x, y),
                Bk::Or => self.b.ins().bor(x, y),
                Bk::Xor => self.b.ins().bxor(x, y),
                Bk::Shl => self.b.ins().ishl(x, y),
                Bk::Shr => self.b.ins().sshr(x, y),
                _ => self.b.ins().ushr(x, y),
            };
            // The machine masks a shift count to 5 bits for a 32-bit operand, as the language does.
            self.int_result(kd, v, k == Bk::UShr);
            return;
        }
        let (x, y) = (self.num(a.0), self.num(b.0));
        let fcc = |s: &mut Self, cc| {
            let c = s.b.ins().fcmp(cc, x, y);
            s.bool_var(kd, c);
        };
        match k {
            Bk::Add => {
                let v = self.b.ins().fadd(x, y);
                self.num_var(kd, v);
            }
            Bk::Sub => {
                let v = self.b.ins().fsub(x, y);
                self.num_var(kd, v);
            }
            Bk::Mul => {
                let v = self.b.ins().fmul(x, y);
                self.num_var(kd, v);
            }
            Bk::Div => {
                let v = self.b.ins().fdiv(x, y);
                self.num_var(kd, v);
            }
            Bk::Rem => {
                let v = self.rem(x, y);
                self.num_var(kd, v);
            }
            Bk::Lt => fcc(self, FloatCC::LessThan),
            Bk::Gt => fcc(self, FloatCC::GreaterThan),
            Bk::Le => fcc(self, FloatCC::LessThanOrEqual),
            Bk::Ge => fcc(self, FloatCC::GreaterThanOrEqual),
            Bk::Eq => fcc(self, FloatCC::Equal),
            Bk::Ne => fcc(self, FloatCC::NotEqual),
            _ => {}
        }
    }

    fn rem(&mut self, x: Value, y: Value) -> Value {
        rem(&mut self.b, &self.rem_sig, x, y)
    }
}

/// `ToInt32` of a floating-point number, as `to_i32` computes it. A number that is a 32-bit integer already (the
/// usual one) takes a short way; any other is cut to its integer modulo 2^32, which is exact in floating point,
/// and a value that is not finite makes that `NaN`, which converts to 0.
pub(super) fn int32(b: &mut FunctionBuilder<'_>, x: Value) -> Value {
    let quick = b.ins().fcvt_to_sint_sat(types::I32, x);
    let back = b.ins().fcvt_from_sint(types::F64, quick);
    let exact = b.ins().fcmp(FloatCC::Equal, back, x);
    let (slow, done) = (b.create_block(), b.create_block());
    b.append_block_param(done, types::I32);
    b.set_cold_block(slow);
    b.ins().brif(exact, done, &[quick.into()], slow, &[]);
    b.switch_to_block(slow);
    let scale = b.ins().f64const(4_294_967_296.0);
    let inv = b.ins().f64const(1.0 / 4_294_967_296.0);
    let hi = b.ins().fmul(x, inv);
    let hi = b.ins().trunc(hi);
    let hi = b.ins().fmul(hi, scale);
    let low = b.ins().fsub(x, hi);
    let wide = b.ins().fcvt_to_sint_sat(types::I64, low);
    let cut = b.ins().ireduce(types::I32, wide);
    b.ins().jump(done, &[cut.into()]);
    b.switch_to_block(done);
    b.block_params(done)[0]
}

/// `x % y`: two positive integers (the usual case) by the integer remainder; anything else, including a zero
/// or a negative number, whose sign and `-0` the integer remainder does not give, by the library's.
pub(super) fn rem(b: &mut FunctionBuilder<'_>, rem_sig: &Signature, x: Value, y: Value) -> Value {
    let (xi, yi) = (
        b.ins().fcvt_to_sint_sat(types::I32, x),
        b.ins().fcvt_to_sint_sat(types::I32, y),
    );
    let (xb, yb) = (
        b.ins().fcvt_from_sint(types::F64, xi),
        b.ins().fcvt_from_sint(types::F64, yi),
    );
    let (ex, ey) = (b.ins().fcmp(FloatCC::Equal, xb, x), b.ins().fcmp(FloatCC::Equal, yb, y));
    let (px, py) = (
        b.ins().icmp_imm_s(IntCC::SignedGreaterThan, xi, 0),
        b.ins().icmp_imm_s(IntCC::SignedGreaterThan, yi, 0),
    );
    let ok = b.ins().band(ex, ey);
    let ok = b.ins().band(ok, px);
    let ok = b.ins().band(ok, py);
    let (fast, slow, done) = (b.create_block(), b.create_block(), b.create_block());
    b.append_block_param(done, types::F64);
    b.set_cold_block(slow);
    b.ins().brif(ok, fast, &[], slow, &[]);
    b.switch_to_block(fast);
    let r = b.ins().srem(xi, yi);
    let w = b.ins().sextend(types::I64, r);
    let f = b.ins().fcvt_from_sint(types::F64, w);
    b.ins().jump(done, &[f.into()]);
    b.switch_to_block(slow);
    let sig = b.import_signature(rem_sig.clone());
    let callee = b.ins().iconst(types::I64, fmod as *const () as usize as i64);
    let call = b.ins().call_indirect(sig, callee, &[x, y]);
    let v = b.inst_results(call)[0];
    b.ins().jump(done, &[v.into()]);
    b.switch_to_block(done);
    b.block_params(done)[0]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_error_from_the_compiler_refuses_the_loop() {
        let mut slot = None;
        assert!(attempt(&mut slot, |_| None::<()>).is_none());
        assert_eq!(stats_of(&slot).refused, 1);
    }

    #[test]
    fn a_fault_in_the_compiler_refuses_the_loop_and_switches_the_tier_off_for_the_thread() {
        let mut slot = None;
        let hush = std::panic::take_hook();
        std::panic::set_hook(Box::new(|_| {}));
        let made: Option<()> = attempt(&mut slot, |_| panic!("a fault in the code generator"));
        std::panic::set_hook(hush);
        assert!(made.is_none());
        assert!(matches!(slot, Some(None)));
        assert!(attempt(&mut slot, |_| -> Option<()> { unreachable!("the tier is off") }).is_none());
    }

    fn stats_of(slot: &Option<Option<Jit>>) -> Stats {
        slot.as_ref()
            .and_then(|j| j.as_ref())
            .map(|j| j.stats)
            .unwrap_or_default()
    }

    /// The tier reads a register as a tag word and the payload 8 bytes on: this is the layout it relies on.
    #[test]
    fn a_value_is_its_tag_and_its_payload() {
        let at = |v: &V| unsafe { *(v as *const V as *const u64) };
        let payload = |v: &V| unsafe { (v as *const V as *const u8).add(PAYLOAD as usize) };
        for (v, ty) in [
            (V::Undef, Ty::Undef),
            (V::Null, Ty::Null),
            (V::Bool(true), Ty::Bool),
            (V::Num(1.5), Ty::Num),
        ] {
            assert_eq!(Ty::of_tag(at(&v)), Some(ty));
            assert_eq!(at(&v), ty.tag());
        }
        assert_eq!(unsafe { *payload(&V::Bool(true)) }, 1);
        assert_eq!(unsafe { *payload(&V::Bool(false)) }, 0);
        assert_eq!(unsafe { *(payload(&V::Num(1.5)) as *const f64) }, 1.5);
        assert_eq!(Ty::of_tag(at(&V::Str(crate::logic::jstr::Str::from("a")))), None);
    }
}
