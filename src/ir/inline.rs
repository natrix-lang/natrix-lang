//! Puts the code of small functions in place of calls.
//!
//! This saves the call, its check of the stack, and saving registers. A function that
//! calls itself is put into itself a few times, so that fewer calls remain. Recursion
//! that never ends is still found, as it always gets to a call that is left.

use super::suspend::live_locals;
use super::*;

/// The most instructions a function can have to be put in place of calls.
const SMALL: usize = 20;
/// How many instructions a function can gain.
const GROWTH: usize = 120;
/// How often a function can be inside of itself, and how deep others can be.
const RECURSION: usize = 2;
const DEPTH: usize = 5;

/// A small function, ready to be copied.
struct Candidate<'a> {
    function: &'a Function,
    size: usize,
    /// Variables that can be used before they are assigned, which then are zero.
    unset: Vec<LocalId>,
}

pub(super) fn inline(functions: &mut [Function]) {
    let originals: Vec<Option<Function>> = functions.iter().enumerate().map(|(i, f)| (i > 0 && size(f) <= SMALL).then(|| copy(f))).collect();
    let candidates: Vec<Option<Candidate>> = originals.iter().map(|function| {
        let function = function.as_ref()?;
        let needed = &live_locals(function)[0];
        let unset = (function.params..function.locals.len()).filter(|local| needed[*local]).map(|local| LocalId(local as u32)).collect();
        Some(Candidate { function, size: size(function), unset })
    }).collect();
    for (i, function) in functions.iter_mut().enumerate() {
        expand(i, function, &candidates);
        function.is_leaf |= is_leaf(function);
    }
}

fn copy(function: &Function) -> Function {
    let blocks = function.blocks.iter().map(|b| Block { instructions: b.instructions.clone(), terminator: b.terminator });
    Function { name: function.name.clone(), locals: function.locals.clone(), blocks: blocks.collect(), owned: Vec::new(), ..*function }
}

/// The number of instructions that become machine code of their own.
fn size(function: &Function) -> usize {
    use Instruction::*;
    let counts = |instruction: &&Instruction| {
        !matches!(instruction, ConstInt { .. } | ConstFloat { .. } | ConstBool { .. } | ConstNull { .. } | LoadLocal { .. } | StoreLocal { .. } | FromItem { .. } | ToItem { .. })
    };
    function.blocks.iter().map(|block| block.instructions.iter().filter(counts).count()).sum()
}

/// Whether a function never leads to a call of a compiled function. Others of the
/// runtime can do that, for example to compare objects.
fn is_leaf(function: &Function) -> bool {
    function.blocks.iter().flat_map(|block| &block.instructions).all(|instruction| match instruction {
        Instruction::Call { .. } => false,
        Instruction::CallRuntime { function, .. } => {
            let name = function.name;
            name.starts_with("py_big_") || name.ends_with("_retain") || name.ends_with("_release")
                || ["py_retain_or_none", "py_range_len", "py_list_new", "py_list_append", "py_library_call"].contains(&name)
        }
        _ => true,
    })
}

fn expand(index: usize, function: &mut Function, candidates: &[Option<Candidate>]) {
    // For each block, the functions whose copies it is in.
    let mut inside: Vec<Vec<usize>> = vec![vec![index]; function.blocks.len()];
    let mut room = GROWTH;
    let mut at = 0;
    let before = function.blocks.len();
    while at < function.blocks.len() {
        let found = function.blocks[at].instructions.iter().position(|instruction| match instruction {
            Instruction::Call { function: callee, .. } => candidates[callee.0 as usize].as_ref().is_some_and(|candidate| {
                let times = inside[at].iter().filter(|i| **i == callee.0 as usize).count();
                candidate.size <= room && times <= RECURSION && inside[at].len() <= DEPTH
            }),
            _ => false,
        });
        let Some(place) = found else {
            at += 1;
            continue;
        };
        let mut rest = function.blocks[at].instructions.split_off(place);
        let Instruction::Call { dst, function: callee, args } = rest.remove(0) else { unreachable!("found above") };
        let candidate = candidates[callee.0 as usize].as_ref().expect("checked above");
        room -= candidate.size;
        let source = candidate.function;

        let (locals, registers) = (function.locals.len() as u32, function.registers);
        function.locals.extend(&source.locals);
        function.registers += source.registers;
        let result = LocalId(function.locals.len() as u32);
        function.locals.push(source.ret);
        let next = BlockId(function.blocks.len() as u32);
        let first = next.0 + 1;

        let mut chain = inside[at].clone();
        rest.insert(0, Instruction::LoadLocal { dst, local: result });
        let block = &mut function.blocks[at];
        let terminator = std::mem::replace(&mut block.terminator, Terminator::Jump(BlockId(first)));
        for (i, src) in args.into_iter().enumerate() {
            block.instructions.push(Instruction::StoreLocal { local: LocalId(locals + i as u32), src });
        }
        for local in &candidate.unset {
            let dst = Reg(function.registers);
            function.registers += 1;
            block.instructions.push(match source.locals[local.0 as usize] {
                Ty::I64 => Instruction::ConstInt { dst, value: 0 },
                Ty::F64 => Instruction::ConstFloat { dst, value: 0.0 },
                Ty::Bool => Instruction::ConstBool { dst, value: false },
                Ty::Ptr => Instruction::ConstNull { dst },
            });
            block.instructions.push(Instruction::StoreLocal { local: LocalId(locals + local.0), src: dst });
        }
        function.blocks.push(Block { instructions: rest, terminator });
        inside.push(chain.clone());
        chain.push(callee.0 as usize);
        for block in &source.blocks {
            let mut instructions = block.instructions.clone();
            for instruction in &mut instructions {
                renumber(instruction, registers, locals, first);
            }
            let to = |block: BlockId| BlockId(block.0 + first);
            let terminator = match block.terminator {
                Terminator::Return(value) => {
                    instructions.push(Instruction::StoreLocal { local: result, src: Reg(value.0 + registers) });
                    Terminator::Jump(next)
                }
                Terminator::Jump(block) => Terminator::Jump(to(block)),
                Terminator::Branch { condition, then_block, else_block } => {
                    Terminator::Branch { condition: Reg(condition.0 + registers), then_block: to(then_block), else_block: to(else_block) }
                }
                Terminator::Yield(_) => unreachable!("replaced by `suspend::split`"),
                Terminator::Unreachable => Terminator::Unreachable,
            };
            function.blocks.push(Block { instructions, terminator });
            inside.push(chain.clone());
        }
        at += 1;
    }
    if function.blocks.len() > before {
        sort(function);
    }
}

fn renumber(instruction: &mut Instruction, registers: u32, locals: u32, blocks: u32) {
    use Instruction::*;
    if let Some(dst) = instruction.defined() {
        dst.0 += registers;
    }
    instruction.registers().1.into_iter().for_each(|reg| reg.0 += registers);
    match instruction {
        LoadLocal { local, .. } | StoreLocal { local, .. } => local.0 += locals,
        _ => instruction.error_target_mut().into_iter().for_each(|target| target.0 += blocks),
    }
}

/// Puts the blocks in an order in which registers are defined before their use, and
/// removes those that nothing leads to.
pub(super) fn sort(function: &mut Function) {
    let next = |function: &Function, at: usize| {
        let block = &function.blocks[at];
        let mut next = block.terminator.successors();
        next.extend(block.instructions.iter().filter_map(Instruction::error_target));
        if at == 0 {
            next.extend(function.unwind);
        }
        next
    };
    let mut seen = vec![false; function.blocks.len()];
    seen[0] = true;
    let mut order = Vec::new();
    let mut open = vec![(0, next(function, 0))];
    while let Some((at, left)) = open.last_mut() {
        match left.pop() {
            Some(to) if seen[to.0 as usize] => {}
            Some(to) => {
                seen[to.0 as usize] = true;
                let to = to.0 as usize;
                open.push((to, next(function, to)));
            }
            None => {
                order.push(*at);
                open.pop();
            }
        }
    }
    order.reverse();
    let mut places = vec![BlockId(0); function.blocks.len()];
    order.iter().enumerate().for_each(|(new, old)| places[*old] = BlockId(new as u32));
    let mut old: Vec<Option<Block>> = std::mem::take(&mut function.blocks).into_iter().map(Some).collect();
    let moved = |block: &mut BlockId| *block = places[block.0 as usize];
    function.unwind.iter_mut().for_each(moved);
    for at in order {
        let mut block = old[at].take().expect("each block is there once");
        block.instructions.iter_mut().filter_map(Instruction::error_target_mut).for_each(moved);
        match &mut block.terminator {
            Terminator::Jump(to) => moved(to),
            Terminator::Branch { then_block, else_block, .. } => {
                moved(then_block);
                moved(else_block);
            }
            _ => {}
        }
        function.blocks.push(block);
    }
}
