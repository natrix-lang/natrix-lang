//! Translates the IR to Cranelift IR and that to a native object file.

use crate::ir::instruction::{self as ir, Arith, Bits, Constant, Instruction, Terminator, Ty};
use crate::parser::ast::CompareOp;
use crate::runtime::{self as rt, RuntimeFn};
use cranelift_codegen::ir::condcodes::{FloatCC, IntCC};
use cranelift_codegen::ir::{
    types, AbiParam, Block, BlockArg, FuncRef, InstBuilder, InstructionData, MemFlagsData, Opcode, Signature, TrapCode,
    Type, Value,
};
use cranelift_codegen::isa::OwnedTargetIsa;
use cranelift_codegen::settings::{self, Configurable};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext, Variable};
use cranelift_module::{default_libcall_names, DataDescription, DataId, FuncId, Linkage, Module};
use cranelift_object::{ObjectBuilder, ObjectModule};
use std::collections::HashMap;

/// The symbol that the runtime calls to start the program.
pub const ENTRY: &str = "py_main";

/// The symbol for the function that a module for CPython offers.
const EXPORTED: &str = "py_call";

/// Holds the pending exception, see `py_raised` in the runtime.
pub const RAISED: &str = "py_raised";

mod hash {
    include!("../runtime/hash.rs");
}

/// Offsets in the runtime's `PyList`. The length is there in all objects.
const LIST_LEN: i32 = 8;
const LIST_ITEMS: i32 = 24;
/// Where the items of a tuple start, see `PyTuple` in the
/// runtime, and the attributes in a `PyObject`.
const TUPLE_ITEMS: i64 = 24;
/// The kind of integers of any size in the runtime.
const BIG_KIND: i64 = 21;

type Error = Box<dyn std::error::Error>;

/// The code of a program as text.
#[derive(Default)]
pub struct Listing {
    /// Cranelift's IR.
    pub clif: String,
    /// Machine code.
    pub asm: String,
}

/// Compiles a module for the host machine. Returns the object file's bytes
/// and, if `want_listing` is set, the code as text.
pub fn compile(module: &ir::Module, want_listing: bool) -> Result<(Vec<u8>, Listing), Error> {
    let isa = host_isa()?;
    let mut object = ObjectModule::new(ObjectBuilder::new(isa, "program", default_libcall_names())?);

    let mut functions = Vec::new();
    for (i, function) in module.functions.iter().enumerate() {
        let signature = signature(&object, function, i == 0);
        functions.push(if i == 0 {
            object.declare_function(ENTRY, Linkage::Export, &signature)?
        } else if module.exported == Some(i) {
            object.declare_function(EXPORTED, Linkage::Export, &signature)?
        } else {
            object.declare_function(&format!("py.{i}.{}", function.name), Linkage::Local, &signature)?
        });
    }

    let mut data = Vec::new();
    for (i, text) in module.strings.iter().enumerate() {
        // The layout of `PyStr` in the runtime: a reference count of -1, which
        // marks an immortal string, then the length, the capacity or here the hash,
        // the number of characters and the contents.
        // Big integers have a sign there instead.
        let (contents, chars, hash) = match text {
            Constant::Text(text) => (text.as_bytes().to_vec(), text.chars().count(), hash::hash_bytes(text.as_bytes())),
            Constant::Number(digits) => {
                let bytes: Vec<u8> = digits.iter().flat_map(|digit| digit.to_ne_bytes()).collect();
                let capacity = bytes.len() as u64;
                (bytes, 0, capacity)
            }
        };
        let mut bytes = (-1i64).to_ne_bytes().to_vec();
        bytes.extend_from_slice(&contents.len().to_ne_bytes());
        bytes.extend_from_slice(&hash.to_ne_bytes());
        bytes.extend_from_slice(&chars.to_ne_bytes());
        bytes.extend_from_slice(&contents);
        data.push(define_data(&mut object, &format!("str.{i}"), Linkage::Local, false, Some(bytes))?);
    }
    let strings = data;
    let mut globals = Vec::new();
    for i in 0..module.globals.len() {
        globals.push(define_data(&mut object, &format!("global.{i}"), Linkage::Local, true, None)?);
    }
    // CPython can call a module from several threads, each with its own stack.
    let linkage = if module.exported.is_some() { Linkage::Export } else { Linkage::Local };
    let stack_limit = define_data(&mut object, "stack_limit", linkage, true, None)?;
    let raised = define_data(&mut object, RAISED, Linkage::Export, true, None)?;

    let mut shared = Shared { module, object, functions, strings, globals, stack_limit, raised, runtime: HashMap::new() };
    let mut listing = Listing::default();
    let mut builder_context = FunctionBuilderContext::new();
    for (i, function) in module.functions.iter().enumerate() {
        let mut context = shared.object.make_context();
        context.func.signature = signature(&shared.object, function, i == 0);
        let builder = FunctionBuilder::new(&mut context.func, &mut builder_context);
        Translator::translate(&mut shared, function, builder, i == 0)?;
        if want_listing {
            listing.clif.push_str(&format!("; {}\n{}\n", function.name, context.func.display()));
            context.set_disasm(true);
        }
        let id = shared.functions[i];
        shared.object.define_function(id, &mut context)?;
        if let Some(asm) = context.compiled_code().and_then(|code| code.vcode.as_ref()) {
            listing.asm.push_str(&format!("; {}\n{}\n", function.name, readable(asm, &context.func, &shared.object)));
        }
    }
    Ok((shared.object.finish().emit()?, listing))
}

/// Puts the names of functions and data into machine code, and leaves out notes
/// about the stack.
fn readable(asm: &str, function: &cranelift_codegen::ir::Function, object: &ObjectModule) -> String {
    let declarations = object.declarations();
    let name = |number: usize| {
        let (_, name) = function.params.user_named_funcs().iter().nth(number)?;
        Some(if name.namespace == 0 {
            let id = FuncId::from_u32(name.index);
            declarations.get_function_decl(id).linkage_name(id).into_owned()
        } else {
            let id = DataId::from_u32(name.index);
            declarations.get_data_decl(id).linkage_name(id).into_owned()
        })
    };
    let mut out = String::new();
    for line in asm.lines().filter(|line| !line.trim_start().starts_with("unwind ")) {
        let mut parts = line.split("userextname");
        out.push_str(parts.next().unwrap_or_default());
        for part in parts {
            let digits = part.find(|c: char| !c.is_ascii_digit()).unwrap_or(part.len());
            let (number, rest) = part.split_at(digits);
            match number.parse().ok().and_then(name) {
                Some(name) => out.push_str(&name),
                None => out.push_str(number),
            }
            out.push_str(rest.strip_prefix("+0").unwrap_or(rest));
        }
        out.push('\n');
    }
    out
}

/// The processor to generate code for: this one, or x86-64 in the playground.
#[cfg(not(target_family = "wasm"))]
fn target() -> Result<cranelift_codegen::isa::Builder, Error> {
    Ok(cranelift_native::builder()?)
}

#[cfg(target_family = "wasm")]
fn target() -> Result<cranelift_codegen::isa::Builder, Error> {
    Ok(cranelift_codegen::isa::lookup_by_name("x86_64-unknown-linux-gnu")?)
}

fn host_isa() -> Result<OwnedTargetIsa, Error> {
    let mut flags = settings::builder();
    flags.set("opt_level", "speed")?;
    // Executables are position-independent everywhere but on Windows, whose
    // loader relocates absolute addresses instead.
    flags.set("is_pic", if cfg!(windows) { "false" } else { "true" })?;
    // Touch large stack frames page by page, so the guard page is not skipped.
    flags.set("enable_probestack", "true")?;
    flags.set("probestack_strategy", "inline")?;
    Ok(target()?.finish(settings::Flags::new(flags))?)
}

fn clif_type(ty: Ty) -> Type {
    match ty {
        Ty::I64 | Ty::Ptr => types::I64,
        Ty::F64 => types::F64,
        Ty::Bool => types::I8,
    }
}

fn abi_param(ty: Ty) -> AbiParam {
    let param = AbiParam::new(clif_type(ty));
    if ty == Ty::Bool { param.uext() } else { param }
}

/// The entry function takes the stack limit instead of its (absent) parameters.
fn signature(object: &ObjectModule, function: &ir::Function, is_entry: bool) -> Signature {
    let mut signature = object.make_signature();
    if is_entry {
        signature.params.push(AbiParam::new(types::I64));
    } else {
        signature.params.extend(function.locals[..function.params].iter().map(|ty| abi_param(*ty)));
        signature.returns.push(abi_param(function.ret));
    }
    signature
}

/// Defines 8-byte aligned data; `None` stands for one zeroed 8-byte slot.
fn define_data(
    object: &mut ObjectModule,
    name: &str,
    linkage: Linkage,
    writable: bool,
    bytes: Option<Vec<u8>>,
) -> Result<DataId, Error> {
    let id = object.declare_data(name, linkage, writable, false)?;
    let mut description = DataDescription::new();
    description.set_align(8);
    match bytes {
        Some(bytes) => description.define(bytes.into_boxed_slice()),
        None => description.define_zeroinit(8),
    }
    object.define_data(id, &description)?;
    Ok(id)
}

/// State common to all functions of the module.
struct Shared<'a> {
    module: &'a ir::Module,
    object: ObjectModule,
    functions: Vec<FuncId>,
    strings: Vec<DataId>,
    globals: Vec<DataId>,
    stack_limit: DataId,
    raised: DataId,
    runtime: HashMap<&'static str, FuncId>,
}

struct Translator<'a, 'b> {
    shared: &'a mut Shared<'b>,
    builder: FunctionBuilder<'a>,
    registers: Vec<Option<Value>>,
    locals: Vec<Variable>,
    callees: HashMap<FuncId, FuncRef>,
    /// The blocks of the function.
    blocks: Vec<Block>,
    /// For each place where errors go, a block that reports an integer overflow
    /// first. It takes the line number as a parameter.
    overflow: Vec<(Option<ir::BlockId>, Block)>,
}

impl<'a, 'b> Translator<'a, 'b> {
    fn translate(
        shared: &'a mut Shared<'b>,
        function: &ir::Function,
        builder: FunctionBuilder<'a>,
        is_entry: bool,
    ) -> Result<(), Error> {
        let mut t = Translator {
            shared,
            builder,
            registers: vec![None; function.registers as usize],
            locals: Vec::new(),
            callees: HashMap::new(),
            blocks: Vec::new(),
            overflow: Vec::new(),
        };
        for ty in &function.locals {
            let variable = t.builder.declare_var(clif_type(*ty));
            t.locals.push(variable);
        }
        let entry = t.builder.create_block();
        t.builder.append_block_params_for_function_params(entry);
        t.builder.switch_to_block(entry);
        let params = t.builder.block_params(entry).to_vec();
        let limit_address = t.address(t.shared.stack_limit);
        let blocks: Vec<Block> = function.blocks.iter().map(|_| t.builder.create_block()).collect();
        t.blocks = blocks.clone();
        if is_entry {
            t.builder.ins().store(MemFlagsData::trusted(), params[0], limit_address, 0);
            t.builder.ins().jump(blocks[0], &[]);
        } else {
            for (variable, value) in t.locals.clone().into_iter().zip(params) {
                t.builder.def_var(variable, value);
            }
        }
        if !is_entry && function.is_leaf {
            t.builder.ins().jump(blocks[0], &[]);
        } else if !is_entry {
            let limit = t.builder.ins().load(types::I64, MemFlagsData::trusted(), limit_address, 0);
            let stack = t.builder.ins().get_stack_pointer(types::I64);
            let too_deep = t.builder.ins().icmp(IntCC::UnsignedLessThan, stack, limit);
            let fail = t.builder.create_block();
            t.builder.set_cold_block(fail);
            t.builder.ins().brif(too_deep, fail, &[], blocks[0], &[]);
            t.builder.switch_to_block(fail);
            t.call_runtime(&rt::RECURSION, &[])?;
            t.fail(function.unwind);
        }

        for (block, target) in function.blocks.iter().zip(&blocks) {
            t.builder.switch_to_block(*target);
            for instruction in &block.instructions {
                t.instruction(instruction)?;
            }
            match block.terminator {
                Terminator::Jump(to) => {
                    t.builder.ins().jump(blocks[to.0 as usize], &[]);
                }
                Terminator::Branch { condition, then_block, else_block } => {
                    let condition = t.get(condition);
                    let (then_block, else_block) = (blocks[then_block.0 as usize], blocks[else_block.0 as usize]);
                    t.builder.ins().brif(condition, then_block, &[], else_block, &[]);
                }
                Terminator::Return(_) if is_entry => {
                    t.builder.ins().return_(&[]);
                }
                Terminator::Return(value) => {
                    let value = t.get(value);
                    t.builder.ins().return_(&[value]);
                }
                Terminator::Yield(_) => unreachable!("replaced by `suspend::split`"),
                Terminator::Unreachable => t.trap(),
            }
        }
        for (target, block) in std::mem::take(&mut t.overflow) {
            t.builder.switch_to_block(block);
            let line = t.builder.block_params(block)[0];
            t.call_runtime(&rt::OVERFLOW, &[line])?;
            t.fail(target);
        }
        t.builder.seal_all_blocks();
        let config = t.shared.object.isa().frontend_config();
        t.builder.finalize(config);
        Ok(())
    }

    /// Follows the report of an error.
    fn fail(&mut self, target: Option<ir::BlockId>) {
        match target {
            Some(target) => {
                self.builder.ins().jump(self.blocks[target.0 as usize], &[]);
            }
            None => self.trap(),
        }
    }

    fn trap(&mut self) {
        self.builder.ins().trap(TrapCode::unwrap_user(1));
    }

    fn get(&self, reg: ir::Reg) -> Value {
        self.registers[reg.0 as usize].expect("registers are defined before use")
    }

    fn set(&mut self, reg: ir::Reg, value: Value) {
        self.registers[reg.0 as usize] = Some(value);
    }

    fn address(&mut self, data: DataId) -> Value {
        let global = self.shared.object.declare_data_in_func(data, self.builder.func);
        self.builder.ins().symbol_value(types::I64, global)
    }

    fn call(&mut self, function: FuncId, args: &[Value]) -> Option<Value> {
        let callee = *self
            .callees
            .entry(function)
            .or_insert_with(|| self.shared.object.declare_func_in_func(function, self.builder.func));
        let call = self.builder.ins().call(callee, args);
        self.builder.inst_results(call).first().copied()
    }

    fn call_runtime(&mut self, function: &'static RuntimeFn, args: &[Value]) -> Result<Option<Value>, Error> {
        let id = match self.shared.runtime.get(function.name) {
            Some(id) => *id,
            None => {
                let mut signature = self.shared.object.make_signature();
                signature.params.extend(function.params.iter().map(|ty| abi_param(*ty)));
                signature.returns.extend(function.ret.map(abi_param));
                let id = self.shared.object.declare_function(function.name, Linkage::Import, &signature)?;
                self.shared.runtime.insert(function.name, id);
                id
            }
        };
        Ok(self.call(id, args))
    }

    fn instruction(&mut self, instruction: &Instruction) -> Result<(), Error> {
        let (dst, value) = match *instruction {
            Instruction::ConstInt { dst, value } => (dst, self.builder.ins().iconst(types::I64, value)),
            Instruction::ConstFloat { dst, value } => (dst, self.builder.ins().f64const(value)),
            Instruction::ConstBool { dst, value } => (dst, self.builder.ins().iconst(types::I8, value as i64)),
            Instruction::ConstStr { dst, value } => {
                let data = self.shared.strings[value.0 as usize];
                (dst, self.address(data))
            }
            Instruction::ConstNull { dst } => (dst, self.builder.ins().iconst(types::I64, 0)),
            Instruction::LoadLocal { dst, local } => (dst, self.builder.use_var(self.locals[local.0 as usize])),
            Instruction::StoreLocal { local, src } => {
                let value = self.get(src);
                self.builder.def_var(self.locals[local.0 as usize], value);
                return Ok(());
            }
            Instruction::LoadGlobal { dst, global } => {
                let address = self.address(self.shared.globals[global.0 as usize]);
                let ty = clif_type(self.shared.module.globals[global.0 as usize]);
                (dst, self.builder.ins().load(ty, MemFlagsData::trusted(), address, 0))
            }
            Instruction::StoreGlobal { global, src } => {
                let address = self.address(self.shared.globals[global.0 as usize]);
                let value = self.get(src);
                self.builder.ins().store(MemFlagsData::trusted(), value, address, 0);
                return Ok(());
            }
            Instruction::IntChecked { dst, op, lhs, rhs, line, target } => {
                let (lhs, rhs) = (self.get(lhs), self.get(rhs));
                (dst, self.checked(op, lhs, rhs, line, target))
            }
            Instruction::IntBits { dst, op, lhs, rhs } => {
                let (lhs, rhs) = (self.get(lhs), self.get(rhs));
                let ins = self.builder.ins();
                let value = match op {
                    Bits::And => ins.band(lhs, rhs),
                    Bits::Or => ins.bor(lhs, rhs),
                    Bits::Xor => ins.bxor(lhs, rhs),
                    Bits::Shr => ins.sshr(lhs, rhs),
                };
                (dst, value)
            }
            Instruction::IntAddWrap { dst, lhs, rhs } => {
                let (lhs, rhs) = (self.get(lhs), self.get(rhs));
                (dst, self.builder.ins().iadd(lhs, rhs))
            }
            // Native division truncates. The remainder of a floor division is
            // never negative, so a negative one means the quotient is one too
            // large. `sign` is -1 in that case and 0 otherwise.
            Instruction::IntFloorDivConst { dst, lhs, divisor } => {
                let lhs = self.get(lhs);
                let quotient = self.builder.ins().sdiv_imm_s(lhs, divisor);
                let product = self.builder.ins().imul_imm_s(quotient, divisor);
                let remainder = self.builder.ins().isub(lhs, product);
                let sign = self.builder.ins().sshr_imm_u(remainder, 63);
                (dst, self.builder.ins().iadd(quotient, sign))
            }
            Instruction::IntModConst { dst, lhs, divisor } => {
                let lhs = self.get(lhs);
                let remainder = self.builder.ins().srem_imm_s(lhs, divisor);
                let sign = self.builder.ins().sshr_imm_u(remainder, 63);
                let correction = self.builder.ins().band_imm_s(sign, divisor);
                (dst, self.builder.ins().iadd(remainder, correction))
            }
            Instruction::FloatArith { dst, op, lhs, rhs } => {
                let (lhs, rhs) = (self.get(lhs), self.get(rhs));
                let ins = self.builder.ins();
                let value = match op {
                    Arith::Add => ins.fadd(lhs, rhs),
                    Arith::Sub => ins.fsub(lhs, rhs),
                    Arith::Mul => ins.fmul(lhs, rhs),
                };
                (dst, value)
            }
            Instruction::FloatNeg { dst, src } => {
                let src = self.get(src);
                (dst, self.builder.ins().fneg(src))
            }
            Instruction::FloatAbs { dst, src } => {
                let src = self.get(src);
                (dst, self.builder.ins().fabs(src))
            }
            Instruction::IntCompare { dst, op, lhs, rhs } => {
                let condition = match op {
                    CompareOp::Eq => IntCC::Equal,
                    CompareOp::Ne => IntCC::NotEqual,
                    CompareOp::Lt => IntCC::SignedLessThan,
                    CompareOp::Le => IntCC::SignedLessThanOrEqual,
                    CompareOp::Gt => IntCC::SignedGreaterThan,
                    CompareOp::Ge => IntCC::SignedGreaterThanOrEqual,
                };
                let (lhs, rhs) = (self.get(lhs), self.get(rhs));
                (dst, self.builder.ins().icmp(condition, lhs, rhs))
            }
            Instruction::FloatCompare { dst, op, lhs, rhs } => {
                let condition = match op {
                    CompareOp::Eq => FloatCC::Equal,
                    CompareOp::Ne => FloatCC::NotEqual,
                    CompareOp::Lt => FloatCC::LessThan,
                    CompareOp::Le => FloatCC::LessThanOrEqual,
                    CompareOp::Gt => FloatCC::GreaterThan,
                    CompareOp::Ge => FloatCC::GreaterThanOrEqual,
                };
                let (lhs, rhs) = (self.get(lhs), self.get(rhs));
                (dst, self.builder.ins().fcmp(condition, lhs, rhs))
            }
            Instruction::ListLen { dst, list } => {
                let list = self.get(list);
                (dst, self.builder.ins().load(types::I64, MemFlagsData::trusted(), list, LIST_LEN))
            }
            Instruction::ListItems { dst, list } => {
                let list = self.get(list);
                (dst, self.builder.ins().load(types::I64, MemFlagsData::trusted(), list, LIST_ITEMS))
            }
            Instruction::ListItem { dst, .. } => (dst, self.list_item(instruction)?),
            Instruction::TupleItem { dst, tuple, index } => {
                let tuple = self.get(tuple);
                let offset = self.builder.ins().iconst(types::I64, TUPLE_ITEMS + 8 * index as i64);
                (dst, self.builder.ins().iadd(tuple, offset))
            }
            Instruction::LoadItem { dst, address, ty } => {
                let address = self.get(address);
                let bits = self.builder.ins().load(types::I64, MemFlagsData::trusted(), address, 0);
                (dst, self.from_item(bits, ty))
            }
            Instruction::StoreItem { address, src } => {
                let address = self.get(address);
                let value = self.get(src);
                let bits = self.to_item(value);
                self.builder.ins().store(MemFlagsData::trusted(), bits, address, 0);
                return Ok(());
            }
            Instruction::ToItem { dst, src } => {
                let src = self.get(src);
                (dst, self.to_item(src))
            }
            Instruction::FromItem { dst, src, ty } => {
                let src = self.get(src);
                (dst, self.from_item(src, ty))
            }
            Instruction::FunctionAddress { dst, function } => {
                let id = self.shared.functions[function.0 as usize];
                let function = self.shared.object.declare_func_in_func(id, self.builder.func);
                (dst, self.builder.ins().func_addr(types::I64, function))
            }
            Instruction::BoolNot { dst, src } => {
                let src = self.get(src);
                (dst, self.builder.ins().bxor_imm_u(src, 1))
            }
            Instruction::BoolToInt { dst, src } => {
                let src = self.get(src);
                (dst, self.builder.ins().uextend(types::I64, src))
            }
            Instruction::IntToFloat { dst, src } => {
                let src = self.get(src);
                (dst, self.builder.ins().fcvt_from_sint(types::F64, src))
            }
            Instruction::CheckRaised { target } => {
                let address = self.address(self.shared.raised);
                let raised = self.builder.ins().load(types::I64, MemFlagsData::trusted(), address, 0);
                let (next, target) = (self.builder.create_block(), self.blocks[target.0 as usize]);
                self.builder.set_cold_block(target);
                self.builder.ins().brif(raised, target, &[], next, &[]);
                self.builder.switch_to_block(next);
                return Ok(());
            }
            Instruction::Call { dst, function, ref args } => {
                let args: Vec<Value> = args.iter().map(|a| self.get(*a)).collect();
                let value = self.call(self.shared.functions[function.0 as usize], &args);
                (dst, value.expect("compiled functions return a value"))
            }
            Instruction::CallRuntime { dst, function, ref args } => {
                let args: Vec<Value> = args.iter().map(|a| self.get(*a)).collect();
                if self.count_reference(function, &args)? {
                    return Ok(());
                }
                if function.name == "py_mixed_renew" {
                    let value = self.renew(function, &args)?;
                    self.set(dst.expect("it returns a value"), value);
                    return Ok(());
                }
                if function.name == "py_range_len" {
                    let value = self.range_len(function, &args)?;
                    self.set(dst.expect("it returns a value"), value);
                    return Ok(());
                }
                let value = match self.small_ints(function, &args)? {
                    Some(value) => value,
                    None => self.call_runtime(function, &args)?,
                };
                match (dst, value) {
                    (Some(dst), Some(value)) => (dst, value),
                    _ => return Ok(()),
                }
            }
        };
        self.set(dst, value);
        Ok(())
    }

    /// Adds or removes an owner of an object without a call, unless the runtime has
    /// to do more: the object has no other owner, it is immortal, or a checked build
    /// has marked it as freed. Every object starts with its reference count. Returns
    /// false for other functions.
    fn count_reference(&mut self, function: &'static RuntimeFn, args: &[Value]) -> Result<bool, Error> {
        let (change, can_be_null) = match function.name {
            "py_retain" => (1, false),
            "py_retain_or_none" | "py_object_retain" => (1, true),
            "py_release" | "py_mixed_release" | "py_list_release" | "py_dict_release" | "py_tuple_release" | "py_set_release"
            | "py_object_release" => (-1, true),
            _ => return Ok(false),
        };
        let object = args[0];
        let (long, next) = (self.builder.create_block(), self.builder.create_block());
        if can_be_null {
            let exists = self.builder.create_block();
            self.builder.ins().brif(object, exists, &[], next, &[]);
            self.builder.switch_to_block(exists);
        }
        self.builder.set_cold_block(long);
        let count = self.builder.ins().load(types::I64, MemFlagsData::trusted(), object, 0);
        let least = if change > 0 { 0 } else { 1 };
        let usual = self.builder.ins().icmp_imm_s(IntCC::SignedGreaterThan, count, least);
        let short = self.builder.create_block();
        self.builder.ins().brif(usual, short, &[], long, &[]);
        self.builder.switch_to_block(short);
        let changed = self.builder.ins().iadd_imm_s(count, change);
        self.builder.ins().store(MemFlagsData::trusted(), changed, object, 0);
        self.builder.ins().jump(next, &[]);
        self.builder.switch_to_block(long);
        // Common for immortal texts, such as single characters.
        let is_immortal = self.builder.ins().icmp_imm_s(IntCC::Equal, count, -1);
        let call = self.builder.create_block();
        self.builder.set_cold_block(call);
        self.builder.ins().brif(is_immortal, next, &[], call, &[]);
        self.builder.switch_to_block(call);
        self.call_runtime(function, args)?;
        self.builder.ins().jump(next, &[]);
        self.builder.switch_to_block(next);
        Ok(true)
    }

    /// Puts a number into a mixed value that has one owner and holds a number of the
    /// same kind, as `py_mixed_renew` does. The kind of big integers needs a look at
    /// the number, because large ones are objects.
    fn renew(&mut self, function: &'static RuntimeFn, args: &[Value]) -> Result<Value, Error> {
        let (old, kind, value) = (args[0], args[1], args[2]);
        let (exists, short, long, next) =
            (self.builder.create_block(), self.builder.create_block(), self.builder.create_block(), self.builder.create_block());
        self.builder.set_cold_block(long);
        self.builder.ins().brif(old, exists, &[], long, &[]);
        self.builder.switch_to_block(exists);
        let flags = MemFlagsData::trusted();
        let owners = self.builder.ins().load(types::I64, flags, old, 0);
        let known = self.builder.ins().load(types::I64, flags, old, LIST_LEN);
        let number = self.builder.ins().load(types::I64, flags, old, TUPLE_ITEMS as i32);
        let is_alone = self.builder.ins().icmp_imm_s(IntCC::Equal, owners, 1);
        let is_same = self.builder.ins().icmp(IntCC::Equal, known, kind);
        let is_other = self.builder.ins().icmp_imm_s(IntCC::NotEqual, kind, BIG_KIND);
        let is_odd = self.builder.ins().ireduce(types::I8, number);
        let is_odd = self.builder.ins().band_imm_u(is_odd, 1);
        let is_plain = self.builder.ins().bor(is_other, is_odd);
        let usual = self.builder.ins().band(is_alone, is_same);
        let usual = self.builder.ins().band(usual, is_plain);
        self.builder.ins().brif(usual, short, &[], long, &[]);
        self.builder.switch_to_block(short);
        let owners = self.builder.ins().iconst(types::I64, 2);
        self.builder.ins().store(flags, owners, old, 0);
        self.builder.ins().store(flags, value, old, TUPLE_ITEMS as i32);
        self.builder.ins().jump(next, &[BlockArg::Value(old)]);
        self.builder.switch_to_block(long);
        let new = self.call_runtime(function, args)?.expect("it returns a value");
        self.builder.ins().jump(next, &[BlockArg::Value(new)]);
        let result = self.builder.append_block_param(next, types::I64);
        self.builder.switch_to_block(next);
        Ok(result)
    }

    /// The number of rounds of a range. Empty ones and those that count by one are
    /// simple.
    fn range_len(&mut self, function: &'static RuntimeFn, args: &[Value]) -> Result<Value, Error> {
        let (start, stop, step) = (args[0], args[1], args[2]);
        let known = self.constant(step);
        if known.is_some_and(|step| step <= 0) {
            return Ok(self.call_runtime(function, args)?.expect("it returns a value"));
        }
        let (long, next) = (self.builder.create_block(), self.builder.create_block());
        if known.is_none() {
            let is_backward = self.builder.ins().icmp_imm_s(IntCC::SignedLessThanOrEqual, step, 0);
            self.unless(is_backward, long);
        }
        let has_rounds = self.builder.create_block();
        let some = self.builder.ins().icmp(IntCC::SignedLessThan, start, stop);
        let none = self.builder.ins().iconst(types::I64, 0);
        self.builder.ins().brif(some, has_rounds, &[], next, &[BlockArg::Value(none)]);
        self.builder.switch_to_block(has_rounds);
        if known == Some(1) {
            let (count, overflowed) = self.builder.ins().ssub_overflow(stop, start);
            self.builder.set_cold_block(long);
            self.unless(overflowed, long);
            self.builder.ins().jump(next, &[BlockArg::Value(count)]);
        } else {
            self.builder.ins().jump(long, &[]);
        }
        self.builder.switch_to_block(long);
        let count = self.call_runtime(function, args)?.expect("it returns a value");
        self.builder.ins().jump(next, &[BlockArg::Value(count)]);
        let result = self.builder.append_block_param(next, types::I64);
        self.builder.switch_to_block(next);
        Ok(result)
    }

    /// The number that a value is known to be.
    fn constant(&self, value: Value) -> Option<i64> {
        let instruction = self.builder.func.dfg.value_def(value).inst()?;
        match self.builder.func.dfg.insts[instruction] {
            InstructionData::UnaryImm { opcode: Opcode::Iconst, imm } => Some(imm.bits()),
            _ => None,
        }
    }

    /// Goes on if the condition does not hold, and otherwise to `long`.
    fn unless(&mut self, condition: Value, long: Block) {
        let next = self.builder.create_block();
        self.builder.ins().brif(condition, long, &[], next, &[]);
        self.builder.switch_to_block(next);
    }

    /// Most integers are small, and `src/runtime/bigint.rs` keeps the number n as
    /// 2n + 1 then. This does the operations on them without a call, which is only
    /// needed if an operand or the result is larger. `None` for other functions.
    fn small_ints(&mut self, function: &'static RuntimeFn, args: &[Value]) -> Result<Option<Option<Value>>, Error> {
        let name = function.name;
        let Some(name) = name.strip_prefix("py_big_") else { return Ok(None) };
        let Some(&a) = args.first() else { return Ok(None) };
        let has_two = match name {
            "retain" | "release" | "to_int" | "to_float" | "from_int" | "int_compare" => false,
            "add" | "sub" | "mul" | "compare" | "and" | "or" | "xor" | "floor_div" | "mod" | "shr" => true,
            _ => return Ok(None),
        };
        let long = self.builder.create_block();
        self.builder.set_cold_block(long);

        // Whether the operands are small. Constants are written as odd numbers, so there
        // is nothing to check for them.
        let mut checked = Vec::new();
        if name != "from_int" && self.constant(a).is_none_or(|a| a & 1 == 0) {
            checked.push(a);
        }
        if has_two && args[1] != a && self.constant(args[1]).is_none_or(|b| b & 1 == 0) {
            checked.push(args[1]);
        }
        let both = match checked[..] {
            [one, other] => Some(self.builder.ins().band(one, other)),
            _ => checked.first().copied(),
        };
        if let Some(both) = both {
            let is_small = self.builder.ins().band_imm_u(both, 1);
            let next = self.builder.create_block();
            self.builder.ins().brif(is_small, next, &[], long, &[]);
            self.builder.switch_to_block(next);
        }

        let result = match name {
            "retain" | "release" => None,
            "to_int" => Some(self.builder.ins().sshr_imm_u(a, 1)),
            "to_float" => {
                let number = self.builder.ins().sshr_imm_u(a, 1);
                Some(self.builder.ins().fcvt_from_sint(types::F64, number))
            }
            "from_int" => {
                let (double, overflowed) = self.builder.ins().sadd_overflow(a, a);
                self.unless(overflowed, long);
                Some(self.builder.ins().bor_imm_u(double, 1))
            }
            "int_compare" => {
                let number = self.builder.ins().sshr_imm_u(a, 1);
                let (value, overflowed) = self.builder.ins().ssub_overflow(number, args[1]);
                if self.constant(args[1]).is_none_or(|b| b.unsigned_abs() > 1 << 61) {
                    self.unless(overflowed, long);
                }
                Some(value)
            }
            _ => Some(self.small_binary(name, a, args[1], long)),
        };
        let next = self.builder.create_block();
        let passed: Vec<BlockArg> = result.map(BlockArg::Value).into_iter().collect();
        self.builder.ins().jump(next, &passed);

        self.builder.switch_to_block(long);
        let value = self.call_runtime(function, args)?;
        let passed: Vec<BlockArg> = value.map(BlockArg::Value).into_iter().collect();
        self.builder.ins().jump(next, &passed);
        let result = function.ret.map(|ty| self.builder.append_block_param(next, clif_type(ty)));
        self.builder.switch_to_block(next);
        Ok(Some(result))
    }

    /// An operation on two small integers, which goes to `long` if the result is too large.
    fn small_binary(&mut self, name: &str, a: Value, b: Value, long: Block) -> Value {
        match name {
            "add" | "sub" => {
                let double = self.builder.ins().iadd_imm_s(b, -1);
                let (value, overflowed) = match name {
                    "add" => self.builder.ins().sadd_overflow(a, double),
                    _ => self.builder.ins().ssub_overflow(a, double),
                };
                self.unless(overflowed, long);
                value
            }
            "mul" => {
                let double = self.builder.ins().iadd_imm_s(a, -1);
                let number = self.builder.ins().sshr_imm_u(b, 1);
                let (value, overflowed) = self.builder.ins().smul_overflow(double, number);
                self.unless(overflowed, long);
                self.builder.ins().bor_imm_u(value, 1)
            }
            "and" => self.builder.ins().band(a, b),
            "or" => self.builder.ins().bor(a, b),
            "xor" => {
                let bits = self.builder.ins().bxor(a, b);
                self.builder.ins().bor_imm_u(bits, 1)
            }
            "compare" => {
                let number = self.builder.ins().sshr_imm_u(a, 1);
                let other = self.builder.ins().sshr_imm_u(b, 1);
                self.builder.ins().isub(number, other)
            }
            "shr" => {
                if self.constant(b).is_none_or(|b| !(1..=2 * 62 + 1).contains(&b)) {
                    let is_far = self.builder.ins().icmp_imm_u(IntCC::UnsignedGreaterThan, b, 2 * 62 + 1);
                    self.unless(is_far, long);
                }
                let places = self.builder.ins().sshr_imm_u(b, 1);
                let bits = self.builder.ins().sshr(a, places);
                self.builder.ins().bor_imm_u(bits, 1)
            }
            _ => self.small_division(name == "mod", a, b, long),
        }
    }

    fn small_division(&mut self, is_mod: bool, a: Value, b: Value, long: Block) -> Value {
        let divisor = self.constant(b).map(|b| b >> 1).filter(|divisor| *divisor > 0);
        // For a power of two, the lowest bits are the rest also of a negative number.
        if let Some(divisor) = divisor.filter(|divisor| divisor.count_ones() == 1) {
            if is_mod {
                return self.builder.ins().band_imm_s(a, 2 * divisor - 1);
            }
            let bits = self.builder.ins().sshr_imm_u(a, divisor.trailing_zeros() as i64);
            return self.builder.ins().bor_imm_u(bits, 1);
        }
        if divisor.is_none() {
            let is_negative = self.builder.ins().icmp_imm_s(IntCC::SignedLessThanOrEqual, b, 1);
            self.unless(is_negative, long);
        }
        // See `IntFloorDivConst`.
        let number = self.builder.ins().sshr_imm_u(a, 1);
        let other = match divisor {
            Some(divisor) => self.builder.ins().iconst(types::I64, divisor),
            None => self.builder.ins().sshr_imm_u(b, 1),
        };
        let quotient = self.builder.ins().sdiv(number, other);
        let product = self.builder.ins().imul(quotient, other);
        let rest = self.builder.ins().isub(number, product);
        let sign = self.builder.ins().sshr_imm_u(rest, 63);
        let value = if is_mod {
            let correction = self.builder.ins().band(sign, other);
            self.builder.ins().iadd(rest, correction)
        } else {
            self.builder.ins().iadd(quotient, sign)
        };
        let double = self.builder.ins().ishl_imm_u(value, 1);
        self.builder.ins().bor_imm_u(double, 1)
    }

    fn to_item(&mut self, value: Value) -> Value {
        match self.builder.func.dfg.value_type(value) {
            types::F64 => self.builder.ins().bitcast(types::I64, MemFlagsData::new(), value),
            types::I8 => self.builder.ins().uextend(types::I64, value),
            _ => value,
        }
    }

    fn from_item(&mut self, bits: Value, ty: Ty) -> Value {
        match ty {
            Ty::F64 => self.builder.ins().bitcast(types::F64, MemFlagsData::new(), bits),
            Ty::Bool => self.builder.ins().ireduce(types::I8, bits),
            Ty::I64 | Ty::Ptr => bits,
        }
    }

    fn list_item(&mut self, instruction: &Instruction) -> Result<Value, Error> {
        let Instruction::ListItem { list, index, write, line, target, positive, parts, .. } = *instruction else {
            unreachable!("only called for this one")
        };
        let (list, mut index) = (self.get(list), self.get(index));
        let len = match parts {
            Some((len, _)) => self.get(len),
            None => self.builder.ins().load(types::I64, MemFlagsData::trusted(), list, LIST_LEN),
        };
        if !positive {
            let from_end = self.builder.ins().iadd(index, len);
            let negative = self.builder.ins().icmp_imm_s(IntCC::SignedLessThan, index, 0);
            index = self.builder.ins().select(negative, from_end, index);
        }
        // As an unsigned number, an index that is still negative is too large.
        let valid = self.builder.ins().icmp(IntCC::UnsignedLessThan, index, len);
        let (next, fail) = (self.builder.create_block(), self.builder.create_block());
        self.builder.set_cold_block(fail);
        self.builder.ins().brif(valid, next, &[], fail, &[]);
        self.builder.switch_to_block(fail);
        let write = self.builder.ins().iconst(types::I8, write as i64);
        let line = self.builder.ins().iconst(types::I64, line as i64);
        self.call_runtime(&rt::INDEX_ERROR, &[write, line])?;
        self.fail(target);
        self.builder.switch_to_block(next);
        let items = match parts {
            Some((_, items)) => self.get(items),
            None => self.builder.ins().load(types::I64, MemFlagsData::trusted(), list, LIST_ITEMS),
        };
        let offset = self.builder.ins().ishl_imm_u(index, 3);
        Ok(self.builder.ins().iadd(items, offset))
    }

    fn checked(&mut self, op: Arith, lhs: Value, rhs: Value, line: u32, target: Option<ir::BlockId>) -> Value {
        let ins = self.builder.ins();
        let (value, overflowed) = match op {
            Arith::Add => ins.sadd_overflow(lhs, rhs),
            Arith::Sub => ins.ssub_overflow(lhs, rhs),
            Arith::Mul => ins.smul_overflow(lhs, rhs),
        };
        let known = self.overflow.iter().find(|(known, _)| *known == target);
        let fail = match known {
            Some((_, block)) => *block,
            None => {
                let block = self.builder.create_block();
                self.builder.append_block_param(block, types::I64);
                self.builder.set_cold_block(block);
                self.overflow.push((target, block));
                block
            }
        };
        let next = self.builder.create_block();
        let line = self.builder.ins().iconst(types::I64, line as i64);
        self.builder.ins().brif(overflowed, fail, &[BlockArg::Value(line)], next, &[]);
        self.builder.switch_to_block(next);
        value
    }
}
