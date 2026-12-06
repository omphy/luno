use crate::{bytecode::Chunk, errors::CompileError, ir::*, span::Span, vm::Upvalue};
use std::collections::HashMap;

// CONSIDER: some sort of heuristic for pass vector allocation
// CONSIDER: the peephole and optimize passes, while reducing register count A LOT, do tend to increase the total instruction count. this is somewhat of a tradeoff but 
// i believe some of it should be fixable? we will see later 

#[derive(Default, Debug)]
pub struct IrGenerator();

impl IrGenerator {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn pass_peephole(&mut self, mut instructions: Vec<IrInstruction>, mut spans: Vec<Span>) -> Result<(Vec<IrInstruction>, Vec<Span>), CompileError> {
        let mut changed = true;
        
        // Peephole
        while changed {
            changed = false;
            
            // Count uses of each register globally
            let mut use_counts: HashMap<VirtualVar, usize> = HashMap::new();
            let mut def_counts: HashMap<VirtualVar, usize> = HashMap::new();
            for inst in &instructions {
                let mut temp = inst.clone();
                temp.visit_registers_mut(|reg, access| {
                    if matches!(access, RegAccess::Use) {
                        *use_counts.entry(*reg).or_insert(0) += 1;
                    } else if matches!(access, RegAccess::Def) {
                        *def_counts.entry(*reg).or_insert(0) += 1;
                    }
                });
            }

            // LOAD r0
            // COPY r1, r0
            // become
            // LOAD r1
            let mut i = 0;
            while i < instructions.len().saturating_sub(1) {
                let (inst1, inst2) = instructions.split_at_mut(i + 1);
                let curr = &mut inst1[i];
                let next = &mut inst2[0];
                
                if let IrInstruction::Copy { dest: next_dest, src: next_src } = next {
                    let mut can_rewrite = false;
                    if let Some(curr_dest) = curr.get_pure_dest_mut() {
                        // Safe to rewrite only if this copy is the sole reader AND curr is the sole writer
                        if curr_dest.0 == next_src.0
                            && use_counts.get(next_src).copied().unwrap_or(0) == 1
                            && def_counts.get(next_src).copied().unwrap_or(0) == 1
                        {
                            can_rewrite = true;
                        }
                    }
                    if can_rewrite {
                        let mut next_dest_is_used = false;
                        let mut temp = curr.clone();
                        temp.visit_registers_mut(|reg, access| {
                            if reg.0 == next_dest.0 && matches!(access, RegAccess::Use) {
                                next_dest_is_used = true;
                            }
                        });

                        // don't rewrite if `curr` explicitly reads `next_dest`
                        if !next_dest_is_used {
                            if let Some(curr_dest) = curr.get_pure_dest_mut() {
                                *curr_dest = *next_dest;
                                *next = IrInstruction::Noop;
                                changed = true;
                            }
                        }
                    }
                }
                i += 1;
            }
            
            // Dead Code Elimination
            for inst in &mut instructions {
                if let Some(dest) = inst.get_pure_dest_mut() {
                    if use_counts.get(dest).copied().unwrap_or(0) == 0 {
                        *inst = IrInstruction::Noop;
                        changed = true;
                        continue; // This means other if condition is false anyway
                    }
                }
                
                // Fix redundant copying
                if let IrInstruction::Copy { dest, src } = inst {
                    if dest == src {
                        *inst = IrInstruction::Noop;
                        changed = true;
                    }
                }
            }
            
            // Clean up deleted instructions
            if changed {
                let (kept, kept_spans): (Vec<_>, Vec<_>) = std::mem::take(&mut instructions)
                    .into_iter()
                    .zip(std::mem::take(&mut spans))
                    .filter(|(inst, _)| !matches!(inst, IrInstruction::Noop))
                    .unzip();
                instructions = kept;
                spans = kept_spans;
            }
        }

        Ok((instructions, spans))
    }
    
    pub fn pass_optimize(&mut self, mut instructions: Vec<IrInstruction>, num_params: usize) -> Result<Vec<IrInstruction>, CompileError> {
        // CFG
        let n = instructions.len();
        let mut succs = vec![vec![]; n];
        let mut label_idx = HashMap::new();
        
        for (i, inst) in instructions.iter().enumerate() {
            if let IrInstruction::Label(l) = inst { label_idx.insert(*l, i); }
        }
        for (i, inst) in instructions.iter().enumerate() {
            match inst {
                IrInstruction::Jump(l) => {
                    if let Some(&idx) = label_idx.get(l) { succs[i].push(idx); }
                }
                IrInstruction::JumpIfFalse { dest, .. } => {
                    if let Some(&idx) = label_idx.get(dest) { succs[i].push(idx); }
                    if i + 1 < n { succs[i].push(i + 1); }
                }
                IrInstruction::Return { .. } | IrInstruction::Ret { .. } => {}
                _ => if i + 1 < n { succs[i].push(i + 1); }
            }
        }

        let mut live_in = vec![std::collections::HashSet::new(); n];
        let mut live_out = vec![std::collections::HashSet::new(); n];
        let mut changed_liveness = true;
        
        while changed_liveness {
            changed_liveness = false;
            for i in (0..n).rev() {
                let mut new_out = std::collections::HashSet::new();
                for &s in &succs[i] {
                    new_out.extend(live_in[s].iter().copied());
                }
                
                let mut new_in = new_out.clone();
                let mut temp = instructions[i].clone();
                temp.visit_registers_mut(|reg, access| {
                    if matches!(access, RegAccess::Def) { new_in.remove(reg); }
                });
                temp.visit_registers_mut(|reg, access| {
                    if matches!(access, RegAccess::Use) { new_in.insert(*reg); }
                });
                
                if live_out[i] != new_out { live_out[i] = new_out; changed_liveness = true; }
                if live_in[i] != new_in { live_in[i] = new_in; changed_liveness = true; }
            }
        }

        // realoc
        let mut lifetimes: HashMap<VirtualVar, (usize, usize)> = HashMap::new();
        for i in 0..n {
            let mut vars = live_in[i].clone();
            vars.extend(live_out[i].iter().copied());
            
            // Catch dead definitions that survive to ensure they still get mapped
            let mut temp = instructions[i].clone();
            temp.visit_registers_mut(|reg, _| { vars.insert(*reg); });

            for v in vars {
                let entry = lifetimes.entry(v).or_insert((i, i));
                entry.1 = i; // Max lifespan is continuously updated
            }
        }

        for inst in &instructions {
            if let IrInstruction::LoadFunction { upvalues, .. } = inst {
                for uv in upvalues.iter().filter(|u| u.direct) {
                    if let Some(life) = lifetimes.get_mut(&VirtualVar(uv.pos)) {
                        life.1 = n - 1;
                    }
                }
            }
        }

        let mut vars: Vec<_> = lifetimes.into_iter().collect();
        // Stabilize sort by VirtualVar ID so parameters maintain sequential assignment order!
        vars.sort_by_key(|(v, (start, _))| (*start, v.0));

        let mut mapping: HashMap<VirtualVar, VirtualVar> = HashMap::new();
        let mut free_registers: Vec<usize> = Vec::new();
        let mut active: Vec<(VirtualVar, usize, usize)> = Vec::new(); // (var, end_time, mapped_reg)
        let mut next_fresh = num_params;

        for (var, (start, end)) in vars {
            if var.0 < num_params { continue; }

            // Free any registers whose lifespans have cleanly ended before `start`
            active.retain(|&(_, active_end, mapped_reg)| {
                if active_end < start {
                    free_registers.push(mapped_reg);
                    false
                } else {
                    true
                }
            });
            
            // Take the smallest available physical register to tightly pack usage
            free_registers.sort_unstable();
            free_registers.reverse();
            free_registers.dedup();

            let allocated_reg = if let Some(reg) = free_registers.pop() {
                reg
            } else {
                let reg = next_fresh;
                next_fresh += 1;
                reg
            };
            
            mapping.insert(var, VirtualVar(allocated_reg));
            active.push((var, end, allocated_reg));
        }

        // Apply remap
        for inst in &mut instructions {
            inst.visit_registers_mut(|reg, _| {
                if let Some(new_reg) = mapping.get(reg) {
                    *reg = *new_reg;
                }
            });
        }

        Ok(instructions)
    }

    /// This pass turns pseudo-instructions into native instructions, for example `JumpIfFalse` would expand into `SkipOnTrue` and `Jump`.
    pub fn pass_extend(&mut self, instructions: Vec<IrInstruction>, spans: Vec<Span>) -> Result<(Vec<IrInstruction>, Vec<Span>), CompileError> {
        // Find the absolute highest register in use to safely append new ones without clashing
        let mut highest_reg = 0;
        for inst in &instructions {
            let mut temp = inst.clone();
            temp.visit_registers_mut(|reg, _| {
                if reg.0 > highest_reg { highest_reg = reg.0; }
            });
        }

        let mut out: Vec<IrInstruction> = Vec::with_capacity(instructions.len() * 2);
        let mut out_spans: Vec<Span> = Vec::with_capacity(instructions.len() * 2);

        for (instruction, span) in instructions.into_iter().zip(spans) {
            match instruction {
                IrInstruction::Array { dest, values } => {
                    out.push(IrInstruction::NewArray(dest));
                    for src in values { out.push(IrInstruction::AppendArray { dest, src }); }
                }
                IrInstruction::Table { dest, values } => {
                    out.push(IrInstruction::NewTable(dest));
                    for src in values { out.push(IrInstruction::AppendArray { dest, src }); }
                }
                IrInstruction::JumpIfFalse { dest, src } => {
                    out.push(IrInstruction::SkipIf(src, true));
                    out.push(IrInstruction::Jump(dest));
                }
                IrInstruction::JumpIfTrue { dest, src } => {
                    out.push(IrInstruction::SkipIf(src, false));
                    out.push(IrInstruction::Jump(dest));
                }
                IrInstruction::Call { callee, args, multret } => {
                    if args.is_empty() || args.windows(2).all(|w| w[1].0 == w[0].0 + 1) {
                        out.push(IrInstruction::Call { callee, args, multret });
                    } else {
                        let start = highest_reg + 1;

                        let mut new_args = Vec::with_capacity(args.len());
                        for (i, &src) in args.iter().enumerate() {
                            let dest = VirtualVar(start + i);
                            out.push(IrInstruction::Copy { dest, src });
                            new_args.push(dest);
                        }

                        out.push(IrInstruction::Call { callee, args: new_args, multret });
                    }
                }
                IrInstruction::Return { values, multret } => {
                    if values.is_empty() {
                        out.push(IrInstruction::Ret { start: 0, offset: 0, multret });
                    } else if values.windows(2).all(|w| w[1].0 == w[0].0 + 1) {
                        out.push(IrInstruction::Ret {
                            start: values[0].0 as u8,
                            offset: values.len() as u8,
                            multret
                        });
                    } else {
                        let start = highest_reg + 1;

                        for (i, &src) in values.iter().enumerate() {
                            let dest = VirtualVar(start + i);
                            out.push(IrInstruction::Copy { dest, src });
                        }

                        out.push(IrInstruction::Ret {
                            start: start as u8,
                            offset: values.len() as u8,
                            multret
                        });
                    }
                }
                any => out.push(any),
            }
            out_spans.resize(out.len(), span);
        }

        Ok((out, out_spans))
    }

    /// This pass directly converts the IR to bytecode. Note that it only supports native instructions and will throw an error on pseudo-instructions.
    // IMPORTANT: With the exception of labels, every instruction must add one thing to the chunk, no more or less. Otherwise jumps will break.
    pub fn pass_emit_bytecode(&mut self, instructions: Vec<IrInstruction>, spans: Vec<Span>, upvalues: Vec<Upvalue>) -> Result<Chunk, CompileError> {
        let mut chunk = Chunk::new();

        chunk.upvalues = upvalues;

        // Maps labels
        let mut label_positions: HashMap<JumpLabel, usize> = HashMap::new();
        // Maps jump that need patching
        let mut forward_jumps: HashMap<JumpLabel, Vec<usize>> = HashMap::new();

        for (instruction, span) in instructions.into_iter().zip(spans) {
            let current_pos = chunk.code.len();

            match instruction {
                IrInstruction::SetGlobal { src, name } => chunk.add_set_global(&name, src.0 as u8),
                IrInstruction::GetGlobal { dest, name } => chunk.add_get_global(&name, dest.0 as u8),
                IrInstruction::LoadFloat { dest, value } => chunk.add_loadfloat(dest.0 as u8, value),
                IrInstruction::LoadString { dest, value } => chunk.add_loadstr(dest.0 as u8, &value),
                IrInstruction::LoadBool { dest, value } => chunk.add_loadbool(dest.0 as u8, value),
                IrInstruction::LoadNil(dest) => chunk.add_loadnil(dest.0 as u8),
                IrInstruction::Binary { dest, left, right , op} => {
                    match op {
                        Operator::Add => chunk.add_add(dest.0 as u8, left.0 as u8, right.0 as u8),
                        Operator::Sub => chunk.add_min(dest.0 as u8, left.0 as u8, right.0 as u8),
                        Operator::Mul => chunk.add_mul(dest.0 as u8, left.0 as u8, right.0 as u8),
                        Operator::Div => chunk.add_div(dest.0 as u8, left.0 as u8, right.0 as u8),
                        Operator::Pow => chunk.add_pow(dest.0 as u8, left.0 as u8, right.0 as u8),
                        Operator::Concat => chunk.add_concat(dest.0 as u8, left.0 as u8, right.0 as u8),
                        Operator::Eq => chunk.add_eq(dest.0 as u8, left.0 as u8, right.0 as u8),
                        Operator::Ne => chunk.add_noteq(dest.0 as u8, left.0 as u8, right.0 as u8),
                        Operator::Lt => chunk.add_lt(dest.0 as u8, left.0 as u8, right.0 as u8),
                        Operator::Le => chunk.add_lteq(dest.0 as u8, left.0 as u8, right.0 as u8),
                        Operator::Gt => chunk.add_lt(dest.0 as u8, right.0 as u8, left.0 as u8),
                        Operator::Ge => chunk.add_lteq(dest.0 as u8, right.0 as u8, left.0 as u8),
                    }
                }
                IrInstruction::Copy { dest, src } => chunk.add_mov(dest.0 as u8, src.0 as u8),
                // CONSIDER: Move call to `pass_extend` and then make a low level version, similar to Return.
                IrInstruction::Call { callee, args, multret } => {
                    let target = callee.0 as u8;

                    // pack the multret flag into the most significant bit
                    let arg_count = (args.len() as u8 & 0x7F) | if multret { 0x80 } else { 0 };
                    
                    let start = args.first().map(|v| v.0).unwrap_or(0) as u8;
                    chunk.add_call(target, start, arg_count);
                }
                IrInstruction::GetReturn { dest, index } => chunk.add_get_ret(dest.0 as u8, index as u8),
                IrInstruction::SkipIf(cond, val) => chunk.add_test(cond.0 as u8, val),
                IrInstruction::Jump(label) => {
                    if let Some(target) = label_positions.get(&label) {
                        let offset = (*target as i32) - (current_pos as i32);
                        chunk.add_jump(offset);
                    } else {
                        forward_jumps.entry(label).or_default().push(current_pos);
                        chunk.add_jump(0); 
                    }
                }
                IrInstruction::Label(label) => {
                    label_positions.insert(label, current_pos);

                    if let Some(jumps) = forward_jumps.get(&label) {
                        for jump_pos in jumps {
                            let offset = (current_pos as i32) - (*jump_pos as i32);
                            
                            chunk.code[*jump_pos] = crate::bytecode::pack_u32_2x8_1x16(
                                crate::bytecode::Opcode::JMP as u8,
                                (offset >> 16) as u8,
                                offset as u16,
                            );
                        }
                    }
                }
                IrInstruction::LoadFunction { dest, function, spans: fn_spans, upvalues, num_params } => {
                    let compiled_code = IrGenerator::new().compile(function, fn_spans, upvalues, num_params)?;
                    chunk.add_loadfunc(dest.0 as u8, compiled_code);
                }
                IrInstruction::SetField { object, index, src } => chunk.add_set_field(object.0 as u8, index.0 as u8, src.0 as u8),
                IrInstruction::GetField { dest, object, index } => chunk.add_get_field(dest.0 as u8, object.0 as u8, index.0 as u8),
                IrInstruction::Ret { start, offset, multret } => {
                    // Pack the multret flag into the most significant bit like call
                    let arg_count = (offset & 0x7F) | if multret { 0x80 } else { 0 };
                    chunk.add_ret(start, arg_count);
                }
                IrInstruction::NewArray(dest) => chunk.add_newarray(dest.0 as u8),
                IrInstruction::NewTable(dest) => chunk.add_newtable(dest.0 as u8),
                IrInstruction::AppendArray { dest, src } => chunk.add_append_array(dest.0 as u8, src.0 as u8),
                IrInstruction::Length { dest, src } => chunk.add_len(dest.0 as u8, src.0 as u8),
                IrInstruction::GetUpvalue { dest, upvalue } => chunk.add_get_upvalue(upvalue as u8, dest.0 as u8),
                IrInstruction::SetUpvalue { src, upvalue } => chunk.add_set_upvalue(upvalue as u8, src.0 as u8),
                IrInstruction::CloseUpvalue(var) => chunk.add_close_upvalue(var.0 as u8),
                f => unimplemented!("{:?}", f)
            }
            chunk.spans.resize(chunk.code.len(), span);
        }

        Ok(chunk)
    }

    pub fn compile(&mut self, instructions: Vec<IrInstruction>, spans: Vec<Span>, upvalues: Vec<CUpvalue>, num_params: usize) -> Result<Chunk, CompileError> {
        debug_assert_eq!(instructions.len(), spans.len());

        // print!("{instructions:#?}");
        let (instructions, spans) = self.pass_peephole(instructions, spans)?;
        let instructions = self.pass_optimize(instructions, num_params)?;
        let (mut instructions, mut spans) = self.pass_extend(instructions, spans)?;
        
        // Ensure that every function ends with RET to satisfy the VM
        if !matches!(instructions.last(), Some(IrInstruction::Ret { .. })) {
            instructions.push(IrInstruction::Ret { start: 0, offset: 0, multret: false });
            spans.push(Span::NONE);
        }

        let mut vm_upval = Vec::new();
        for upvalue in upvalues {
            vm_upval.push(Upvalue {
                direct: upvalue.direct,
                pos: upvalue.pos as u8
            });
        }

        let mut highest = 0;
        for inst in instructions.iter_mut() {
            inst.visit_registers_mut(|reg, _| highest = highest.max(reg.0));
        }
        if highest > 255 {
            return Err(CompileError::InternalError(
                format!("function or expression too complex"),
            ));
        }

        self.pass_emit_bytecode(instructions, spans, vm_upval)
    }
}