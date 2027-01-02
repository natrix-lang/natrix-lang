//! Turns the body of a generator into a function that can stop at every `yield`
//! and go on from there when it is called again.
//!
//! At a `yield`, the function stores the variables that are still needed in the
//! generator, notes where it is, and returns. It starts with jumps to all the
//! places where it can go on; there, it loads the variables again.
//!
//! Registers do not survive this. Those that are used in other blocks than the
//! one that defines them therefore become variables first.

use super::generators::{GENERATOR, PLACES, STATE};
use super::*;

/// Returns the function, which takes the generator and returns whether there was
/// a `yield`, the number of places that it needs for variables, and for each `yield`
/// the places and kinds of what the generator owns there.
pub(super) fn split(mut function: Function, globals: &[Ty], ret: &dyn Fn(FuncId) -> Ty) -> (Function, usize, Vec<Vec<(usize, i64)>>) {
    let variables = demote(&mut function, globals, ret);
    let owned = std::mem::take(&mut function.owned);
    let mut states = Vec::new();
    // The generator becomes the first variable.
    function.locals.insert(0, Ty::Ptr);
    for block in &mut function.blocks {
        for instruction in &mut block.instructions {
            if let Instruction::LoadLocal { local, .. } | Instruction::StoreLocal { local, .. } = instruction {
                local.0 = if *local == GENERATOR { 0 } else { local.0 + 1 };
            }
        }
    }
    let live = live_locals(&function);
    let params = function.params;
    let mut places: HashMap<usize, usize> = (0..params).map(|i| (i + 1, i)).collect();

    // The start is the first place to go on from. Its block moves to the end,
    // because the function has to begin with the jumps.
    let start = BlockId(function.blocks.len() as u32);
    let empty = Block { instructions: Vec::new(), terminator: Terminator::Unreachable };
    let first = std::mem::replace(&mut function.blocks[0], empty);
    function.blocks.push(first);
    // Whatever else could be used from there has no value yet; a flag says so.
    let params = (0..live[0].len()).map(|local| live[0][local] && local <= function.params).collect();
    let mut resumed = vec![(start, params)];
    for i in 0..function.blocks.len() {
        let Terminator::Yield(next) = function.blocks[i].terminator else { continue };
        let needed = &live[next.0 as usize];
        let mut out = Builder { function: &mut function, instructions: Vec::new() };
        let object = out.load(0);
        for local in (1..needed.len()).filter(|local| needed[*local]) {
            let count = places.len();
            let place = *places.entry(local).or_insert(count);
            let value = out.load(local);
            out.store_part(object, PLACES + place, value);
        }
        // The notes are from before the first block moved.
        let noted = if i == start.0 as usize { 0 } else { i };
        let owned = owned.iter().find(|(block, _)| block.0 as usize == noted).map_or(&[][..], |(_, owned)| owned);
        states.push(owned.iter().filter_map(|(owner, kind)| {
            let local = match owner {
                Owner::Local(local) => *local,
                Owner::Reg(reg) => *variables.get(reg)?,
            };
            // The generator itself comes first.
            let local = local.0 as usize + 1;
            needed[local].then(|| (places[&local], *kind))
        }).collect());
        let state = out.define(|dst| Instruction::ConstInt { dst, value: resumed.len() as i64 });
        out.store_part(object, STATE, state);
        let more = out.define(|dst| Instruction::ConstBool { dst, value: true });
        let instructions = out.instructions;
        function.blocks[i].instructions.extend(instructions);
        function.blocks[i].terminator = Terminator::Return(more);
        resumed.push((next, needed.clone()));
    }

    let mut out = Builder { function: &mut function, instructions: Vec::new() };
    let object = out.load(0);
    let address = out.define(|dst| Instruction::TupleItem { dst, tuple: object, index: STATE });
    let state = out.define(|dst| Instruction::LoadItem { dst, address, ty: Ty::I64 });
    let local = out.function.locals.len();
    out.function.locals.push(Ty::I64);
    out.instructions.push(Instruction::StoreLocal { local: LocalId(local as u32), src: state });
    let mut current = 0;
    let last = resumed.len() - 1;
    for (i, (next, needed)) in resumed.into_iter().enumerate() {
        let mut restore = Builder { function: out.function, instructions: Vec::new() };
        let object = restore.load(0);
        for (local, place) in (1..needed.len()).filter(|local| needed[*local]).map(|local| (local, places[&local])) {
            let address = restore.define(|dst| Instruction::TupleItem { dst, tuple: object, index: PLACES + place });
            let ty = restore.function.locals[local];
            let src = restore.define(|dst| Instruction::LoadItem { dst, address, ty });
            restore.instructions.push(Instruction::StoreLocal { local: LocalId(local as u32), src });
        }
        let target = restore.finish(Terminator::Jump(next));
        if i == last {
            out.function.blocks[current].instructions.append(&mut out.instructions);
            out.function.blocks[current].terminator = Terminator::Jump(target);
            break;
        }
        let state = out.load(local);
        let rhs = out.define(|dst| Instruction::ConstInt { dst, value: i as i64 });
        let condition = out.define(|dst| Instruction::IntCompare { dst, op: CompareOp::Eq, lhs: state, rhs });
        let other = BlockId(out.function.blocks.len() as u32);
        out.function.blocks.push(Block { instructions: Vec::new(), terminator: Terminator::Unreachable });
        out.function.blocks[current].instructions.append(&mut out.instructions);
        out.function.blocks[current].terminator = Terminator::Branch { condition, then_block: target, else_block: other };
        current = other.0 as usize;
    }

    // Without any stack left, nothing has been loaded yet, and the state stays
    // what it is.
    let mut out = Builder { function: &mut function, instructions: Vec::new() };
    let more = out.define(|dst| Instruction::ConstBool { dst, value: false });
    let unwind = out.finish(Terminator::Return(more));
    function.unwind = Some(unwind);
    function.params = 1;
    function.ret = Ty::Bool;
    (function, places.len(), states)
}

struct Builder<'f> {
    function: &'f mut Function,
    instructions: Vec<Instruction>,
}

impl Builder<'_> {
    fn define(&mut self, make: impl FnOnce(Reg) -> Instruction) -> Reg {
        let dst = Reg(self.function.registers);
        self.function.registers += 1;
        self.instructions.push(make(dst));
        dst
    }

    fn load(&mut self, local: usize) -> Reg {
        self.define(|dst| Instruction::LoadLocal { dst, local: LocalId(local as u32) })
    }

    fn store_part(&mut self, object: Reg, index: usize, src: Reg) {
        let address = self.define(|dst| Instruction::TupleItem { dst, tuple: object, index });
        self.instructions.push(Instruction::StoreItem { address, src });
    }

    fn finish(self, terminator: Terminator) -> BlockId {
        self.function.blocks.push(Block { instructions: self.instructions, terminator });
        BlockId(self.function.blocks.len() as u32 - 1)
    }
}

/// Gives every register that is used in another block a variable, and returns these.
fn demote(function: &mut Function, globals: &[Ty], ret: &dyn Fn(FuncId) -> Ty) -> HashMap<Reg, LocalId> {
    let mut home: Vec<Option<(usize, Ty)>> = vec![None; function.registers as usize];
    for (i, block) in function.blocks.iter_mut().enumerate() {
        for instruction in &mut block.instructions {
            if let Some(dst) = instruction.registers().0 {
                let ty = match instruction {
                    // On two ints or two bools.
                    Instruction::IntBits { lhs, .. } => home[lhs.0 as usize].map_or(Ty::I64, |(_, ty)| ty),
                    _ => register_type(instruction, &function.locals, globals, ret),
                };
                home[dst.0 as usize] = Some((i, ty));
            }
        }
    }
    let mut variables: HashMap<Reg, LocalId> = HashMap::new();
    let locals = &mut function.locals;
    for (i, block) in function.blocks.iter_mut().enumerate() {
        let mut visit = |reg: &Reg| {
            // Blocks that nothing leads to can use registers that do not exist.
            let Some((defined, ty)) = home[reg.0 as usize] else { return };
            if defined != i && !variables.contains_key(reg) {
                locals.push(ty);
                variables.insert(*reg, LocalId(locals.len() as u32 - 1));
            }
        };
        block.instructions.iter_mut().for_each(|instruction| instruction.registers().1.into_iter().for_each(|r| visit(r)));
        block.terminator.register().into_iter().for_each(|reg| visit(reg));
    }
    for (i, block) in function.blocks.iter_mut().enumerate() {
        let mut out = Vec::new();
        let mut loaded: HashMap<Reg, Reg> = HashMap::new();
        let registers = &mut function.registers;
        let mut replace = |reg: &mut Reg, out: &mut Vec<Instruction>| {
            let Some(local) = variables.get(reg) else { return };
            if home[reg.0 as usize].is_some_and(|(defined, _)| defined == i) {
                return;
            }
            *reg = *loaded.entry(*reg).or_insert_with(|| {
                let dst = Reg(*registers);
                *registers += 1;
                out.push(Instruction::LoadLocal { dst, local: *local });
                dst
            });
        };
        for mut instruction in std::mem::take(&mut block.instructions) {
            let (dst, used) = instruction.registers();
            used.into_iter().for_each(|reg| replace(reg, &mut out));
            out.push(instruction);
            if let Some((dst, local)) = dst.and_then(|dst| Some((dst, *variables.get(&dst)?))) {
                out.push(Instruction::StoreLocal { local, src: dst });
            }
        }
        block.terminator.register().into_iter().for_each(|reg| replace(reg, &mut out));
        block.instructions = out;
    }
    variables
}

pub(super) fn register_type(instruction: &Instruction, locals: &[Ty], globals: &[Ty], ret: &dyn Fn(FuncId) -> Ty) -> Ty {
    use Instruction::*;
    match instruction {
        LoadLocal { local, .. } if *local == GENERATOR => Ty::Ptr,
        LoadLocal { local, .. } => locals[local.0 as usize],
        LoadGlobal { global, .. } => globals[global.0 as usize],
        LoadItem { ty, .. } | FromItem { ty, .. } => *ty,
        Call { function, .. } => ret(*function),
        CallRuntime { function, .. } => function.ret.expect("the call has a result"),
        ConstFloat { .. } | FloatArith { .. } | FloatNeg { .. } | FloatAbs { .. } | IntToFloat { .. } => Ty::F64,
        ConstBool { .. } | IntCompare { .. } | FloatCompare { .. } | BoolNot { .. } => Ty::Bool,
        _ => Ty::I64,
    }
}

/// Finds the variables that are needed from the start of each block on.
pub(super) fn live_locals(function: &Function) -> Vec<Vec<bool>> {
    let mut live = vec![vec![false; function.locals.len()]; function.blocks.len()];
    let mut changed = true;
    while changed {
        changed = false;
        for (i, block) in function.blocks.iter().enumerate().rev() {
            let mut now = vec![false; function.locals.len()];
            let add = |now: &mut Vec<bool>, from: BlockId| {
                now.iter_mut().zip(&live[from.0 as usize]).for_each(|(now, needed)| *now |= needed);
            };
            match block.terminator {
                // What is needed later is stored here.
                Terminator::Yield(next) => add(&mut now, next),
                _ => block.terminator.successors().into_iter().for_each(|next| add(&mut now, next)),
            }
            for instruction in block.instructions.iter().rev() {
                match instruction {
                    Instruction::StoreLocal { local, .. } => now[local.0 as usize] = false,
                    Instruction::LoadLocal { local, .. } => now[local.0 as usize] = true,
                    _ => {}
                }
                if let Some(target) = instruction.error_target() {
                    add(&mut now, target);
                }
            }
            if live[i] != now {
                live[i] = now;
                changed = true;
            }
        }
    }
    live
}
