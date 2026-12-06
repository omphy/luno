use std::{collections::HashMap, format, sync::Arc};
use runtime::{bytecode::Chunk, errors::CompileError, ir::{IrInstruction::{self, *}, *}, ir_generator::IrGenerator, span::{Source, Span}};
use crate::ast::{Statement::*, *};

#[derive(Debug, Default)]
pub struct Scope { locals: HashMap<String, VirtualVar>, first_id: usize }

impl Scope {
    pub fn new() -> Self {
        Self::default()
    }
}

#[derive(Debug, Default)]
pub struct Loop  { continue_label: Option<JumpLabel>, break_label: Option<JumpLabel>, first_id: usize }

impl Loop {
    pub fn new(first_id: usize) -> Self { Self { first_id, ..Default::default() } }
}

#[derive(Debug, Default)]
pub struct Compiler {
    instructions: Vec<IrInstruction>,
    ir_generator: IrGenerator,
    scopes: Vec<Scope>,
    loops: Vec<Loop>,
    next_var_id: usize,
    next_label_id: usize,
    captured: Vec<usize>,
    pub parent: *mut Self,
    pub upvalues: Vec<CUpvalue>,
    spans: Vec<Span>,
    span_stack: Vec<Span>,
}

impl Compiler {
    fn emit_closes(&mut self, first_id: usize) {
        let mut ids: Vec<usize> = self.captured.iter().copied().filter(|&id| id >= first_id).collect();
        ids.sort_unstable();
        ids.dedup();
        for id in ids {
            self.instructions.push(CloseUpvalue(VirtualVar(id)));
        }
    }

    fn push_scope(&mut self) {
        self.scopes.push(Scope { first_id: self.next_var_id, ..Default::default() });
    }

    fn any_captured_since(&self, first_id: usize) -> bool {
        self.captured.iter().any(|&id| id >= first_id)
    }

    fn pop_scope(&mut self) {
        let scope = self.scopes.pop().unwrap();
        self.emit_closes(scope.first_id);
        self.captured.retain(|&id| id < scope.first_id); // don't re-close in outer scopes
    }

    fn stamp_spans(&mut self) {
        let current = self.span_stack.last().copied().unwrap_or(Span::NONE);
        self.spans.resize(self.instructions.len(), current);
    }

    fn push_span(&mut self, span: Span) {
        self.stamp_spans();
        self.span_stack.push(span);
    }

    fn pop_span(&mut self) {
        self.stamp_spans();
        self.span_stack.pop();
    }

    fn in_span<T>(&mut self, span: Option<Span>, f: impl FnOnce(&mut Self) -> T) -> T {
        if let Some(span) = span { self.push_span(span); }
        let out = f(self);
        if span.is_some() { self.pop_span(); }
        out
    }
}

impl Compiler {
    pub fn new() -> Self {
        Self::default()
    }

    /// Gets a named variable from the local scope
    fn get_local(&self, name: &str) -> Option<VirtualVar> {
        self.scopes
            .iter()
            .rev()
            .find_map(|scope| scope.locals.get(name).copied())
    }

    /// Gets the current active scope
    fn _current_scope(&self) -> &Scope {
        self.scopes.last().expect("compiler bug: no active scope")
    }

    /// Gets the current active scope
    fn current_scope_mut(&mut self) -> &mut Scope {
        self.scopes.last_mut().expect("compiler bug: no active scope")
    }

    /// Generates a new temporary variable for the current scope
    fn new_temp(&mut self) -> VirtualVar {
        let id = VirtualVar(self.next_var_id);
        self.next_var_id += 1;
        self.current_scope_mut().locals.insert(format!("#temp{}", id.0), id);
        id
    }

    /// Creates a named variable in the current scope
    fn new_var(&mut self, name: String) -> VirtualVar {
        let id = VirtualVar(self.next_var_id);
        self.next_var_id += 1;
        self.current_scope_mut().locals.insert(name, id);
        id
    }

    /// Creates a new label in the current scope
    fn new_label(&mut self) -> JumpLabel {
        let id = JumpLabel(self.next_label_id);
        self.next_label_id += 1;
        id
    }

    /// Returns an idx to an upvalue stored on the upvalues list and creates one if it doesn't exist yet.
    fn get_upvalue_idx(&mut self, name: &str) -> Option<usize> {
        // No parent means upvalue isn't possible
        if self.parent.is_null() {return None}

        // Check if this upvalue already exists
        for (idx, upvalue) in self.upvalues.iter().enumerate() {
            if upvalue.name == name {
                return Some(idx);
            }
        }
        
        unsafe {
            // Check if upvalue is a direct local of the parent
            if let Some(upval) = (*self.parent).get_local(name) {
                (*self.parent).captured.push(upval.0);

                let idx = self.upvalues.len();
                self.upvalues.push(CUpvalue { pos: upval.0, direct: true, name: name.to_string() });

                return Some(idx);
            }

            if let Some(parent_upval) = (*self.parent).get_upvalue_idx(name) {
                let idx = self.upvalues.len();
                self.upvalues.push(CUpvalue { pos: parent_upval, direct: false, name: name.to_string() });
    
                return Some(idx);
            } else {
                None
            }

        }
    }

    /// Get a named variable, works for globals, locals and upvalues
    fn get_variable(&mut self, name: String) -> VirtualVar {
        // If it's local just return its existing register
        if let Some(local_var) = self.get_local(&name) {
            return local_var;
        }

        // If its an upvalue, get it as one
        if let Some(upvalue) = self.get_upvalue_idx(&name) {
            let temp = self.new_temp();
            self.instructions.push(GetUpvalue { dest: temp, upvalue });
            return temp;
        }

        // Else it's a global, we need a temp to load it at runtime
        let temp = self.new_temp();
        self.instructions.push(GetGlobal { dest: temp, name });
        temp
    }

    /// Write to a named variable, works for globals and locals
    fn set_variable(&mut self, name: String, src: VirtualVar) {
        if let Some(local_var) = self.get_local(&name) {
            // Local write, copy into the local variable's register
            self.instructions.push(Copy { dest: local_var, src });
        } else if let Some(upvalue) = self.get_upvalue_idx(&name) {
            self.instructions.push(SetUpvalue { src, upvalue });
        } else {
            // Global write, emit SetGlobal instruction
            self.instructions.push(SetGlobal { name, src });
        }
    }

    /// Compiles the program branch
    fn compile_program(&mut self, program: Program) -> Result<(), CompileError> {
        // Ensure there's a starting scope
        self.scopes.push(Scope::new());
        for stat in program.statements {
            self.compile_statement(stat)?;
        }

        // Pop the starting scope
        self.scopes.pop();
        Ok(())
    }

    /// Compiles a statement
    fn compile_statement(&mut self, stat: Statement) -> Result<(), CompileError> {
        match stat {
            Declaration { names, initial_values, scope: _ } => {
                if initial_values.is_empty() {
                    for name in names {
                        self.new_var(name);
                    }
                    return Ok(());
                }

                let mut compiled_rhs = Vec::new();
                
                let last_is_call = match initial_values.last() {
                    Some(Expression::Call { .. }) | Some(Expression::MethodCall { .. }) => true,
                    _ => false,
                };

                for val in initial_values {
                    compiled_rhs.push(self.compile_expression(val)?);
                }

                let diff = names.len().saturating_sub(compiled_rhs.len());
                
                if last_is_call && diff > 0 {
                    for i in 1..=diff {
                        let dest = self.new_temp();
                        self.instructions.push(GetReturn { dest, index: i as _ });
                        compiled_rhs.push(dest);
                    }
                } else {
                    for _ in 0..diff {
                        let dest = self.new_temp();
                        self.instructions.push(LoadNil(dest));
                        compiled_rhs.push(dest);
                    }
                }

                for (i, name) in names.into_iter().enumerate() {
                    let dest_var = self.new_var(name);
                    self.instructions.push(Copy { dest: dest_var, src: compiled_rhs[i] });
                }
            }

            Assignment { targets, values } => {
                let mut compiled_rhs = Vec::new();

                let last_is_call = match values.last() {
                    Some(Expression::Call { .. }) | Some(Expression::MethodCall { .. }) => true,
                    _ => false,
                };

                for val in values {
                    compiled_rhs.push(self.compile_expression(val)?);
                }

                let diff = targets.len().saturating_sub(compiled_rhs.len());
                
                if last_is_call && diff > 0 {
                    for i in 1..=diff {
                        let dest = self.new_temp();
                        self.instructions.push(GetReturn { dest, index: i as _ });
                        compiled_rhs.push(dest);
                    }
                } else {
                    for _ in 0..diff {
                        let dest = self.new_temp();
                        self.instructions.push(LoadNil(dest));
                        compiled_rhs.push(dest);
                    }
                }

                for (i, target) in targets.into_iter().enumerate() {
                    let val_reg = compiled_rhs[i];
                    match target {
                        Expression::Variable(name) => {
                            self.set_variable(name, val_reg);
                        }
                        Expression::Field { object, index, span, .. } => {
                            self.push_span(span);
                            let obj_reg = self.compile_expression(*object)?;
                            let idx_reg = self.compile_expression(*index)?;
                            self.instructions.push(SetField { object: obj_reg, index: idx_reg, src: val_reg });
                            self.pop_span();
                        }
                        _ => return Err(CompileError::TypeError(format!("attempted to assign to invalid target"))),
                    }
                }
            }

            // Expression statements (function ...() end, func(), foo = bar)
            Expr(ex) => {
                self.compile_expression(ex)?;
            }

            BlockScope { statements } => {
                // Create a new scope
                self.push_scope();
                
                for stat in statements {
                    self.compile_statement(stat)?;
                }

                // Pop the new scope
                self.pop_scope();
            }
            
            If { condition, then_branch, else_branch } => {
                let cond_reg = self.compile_expression(condition)?;

                let else_label = self.new_label();
                self.instructions.push(JumpIfFalse { dest: else_label, src: cond_reg });
                self.compile_statement(*then_branch)?;
                
                if let Some(else_stmt) = else_branch {
                    let end_label = self.new_label();

                    // if the if was true, skip the else branch
                    self.instructions.push(Jump(end_label));
                    self.instructions.push(Label(else_label));
                    
                    self.compile_statement(*else_stmt)?;

                    self.instructions.push(Label(end_label));
                } else {
                    self.instructions.push(Label(else_label));
                }
            }

            WhileLoop { condition, body } => {
                self.loops.push(Loop::new(self.next_var_id));

                let start_label = self.new_label();
                self.instructions.push(Label(start_label));

                let cond = self.compile_expression(condition)?;
                let end_label = self.new_label();
                self.instructions.push(JumpIfFalse{dest: end_label, src: cond});
                
                self.compile_statement(*body)?;

                let lp = self.loops.pop().unwrap();
                
                // Continue
                if let Some(continue_label) = lp.continue_label {
                    self.instructions.push(Label(continue_label));
                }

                self.instructions.push(Jump(start_label));

                // Break
                if let Some(break_label) = lp.break_label {
                    self.instructions.push(Label(break_label));
                }

                self.instructions.push(Label(end_label));
            }

            ForLoop { index, start, end, body } => {
                // so the index doesnt leak out
                self.scopes.push(Scope::new());
                let hidden_1 = self.new_temp();
                self.instructions.push(LoadFloat { dest: hidden_1, value: 1.0 });

                let start_val = self.compile_expression(*start)?;
                let counter = self.new_temp();
                self.instructions.push(Copy { dest: counter, src: start_val });
                let final_val = self.compile_expression(*end)?;
                
                let end_label = self.new_label();
                self.instructions.push(Jump(end_label));
                
                let i_var = self.new_var(index);
                let start_label = self.new_label();
                self.instructions.push(Label(start_label));
                self.instructions.push(Copy { dest: i_var, src: counter });
                
                self.compile_statement(*body)?;

                if self.captured.contains(&i_var.0) {
                    self.emit_closes(i_var.0);
                }
                
                self.instructions.push(Binary { dest: counter, left: counter, right: hidden_1, op: Operator::Add });
                
                self.instructions.push(Label(end_label));

                let m_result = self.new_temp();
                self.instructions.push(Binary { dest: m_result, left: counter, right: final_val, op: Operator::Gt });
                self.instructions.push(JumpIfFalse { dest: start_label, src: m_result });

                self.scopes.pop();
            }

            Statement::Return { mut return_values } => {
                let mut compiled_expressions = Vec::new();
                let mut expand_last = false;

                if let Some(last_expr) = return_values.pop() {
                    for val in return_values {
                        compiled_expressions.push(self.compile_expression(val)?);
                    }

                    match last_expr {
                        Expression::Call { .. } | Expression::MethodCall { .. } => {
                            self.compile_invocation(last_expr, false)?;
                            expand_last = true;
                        }
                        _ => {
                            compiled_expressions.push(self.compile_expression(last_expr)?);
                        }
                    }
                }

                self.instructions.push(IrInstruction::Return { values: compiled_expressions, multret: expand_last });
            }

            Statement::Break => {
                let lb = self.new_label();
                let Some(lp) = self.loops.last_mut() else { return Err(CompileError::SyntaxError("break statement must be inside a loop".to_string())) };
                let label = *lp.break_label.get_or_insert(lb);
                let first_id = lp.first_id;

                if self.any_captured_since(first_id) {
                    self.emit_closes(first_id);
                }
                self.instructions.push(Jump(label));
            }

            Statement::Continue => {
                let lb = self.new_label();
                let Some(lp) = self.loops.last_mut() else { return Err(CompileError::SyntaxError("continue statement must be inside a loop".to_string())) };
                let label = *lp.continue_label.get_or_insert(lb);
                let first_id = lp.first_id;

                if self.any_captured_since(first_id) {
                    self.emit_closes(first_id);
                }
                self.instructions.push(IrInstruction::Jump(label));
            }

            s => panic!("no support for '{:?}'", s),
        }
        Ok(())
    }

    fn compile_expression(&mut self, expr: Expression) -> Result<VirtualVar, CompileError> {
        let span = expr.span();
        self.in_span(span, |c| c.compile_expression_inner(expr))
    }

    /// Compiles the expression branch
    fn compile_expression_inner(&mut self, expr: Expression) -> Result<VirtualVar, CompileError> {
        match expr {
            // region:variables
            // Constansts
            Expression::Number(f) => {
                let dest = self.new_temp();
                self.instructions.push(LoadFloat { dest, value: f });
                Ok(dest)
            }
            Expression::Bool(b) => {
                let dest = self.new_temp();
                self.instructions.push(LoadBool { dest, value: b });
                Ok(dest)
            }
            Expression::Nil => {
                let dest = self.new_temp();
                self.instructions.push(LoadNil(dest));
                Ok(dest)
            }
            Expression::String(s) => {
                let dest = self.new_temp();
                self.instructions.push(LoadString { dest, value: s });
                Ok(dest)
            }

            // Variable
            Expression::Variable(name) => {
                Ok(self.get_variable(name))
            }
            // endregion:variables

            // Handles binary math operators
            Expression::Binary { left, operator, right, .. } => {
                let opstr = operator.as_str();

                let dest = self.new_temp();

                match opstr {
                    "and" => {
                        let left_reg = self.compile_expression(*left)?;
                        self.instructions.push(Copy { dest, src: left_reg });

                        let end = self.new_label();
                        self.instructions.push(JumpIfFalse { dest: end, src: dest });

                        let right_reg = self.compile_expression(*right)?;
                        self.instructions.push(Copy { dest, src: right_reg });
                        self.instructions.push(Label(end));
                        return Ok(dest)
                    }
                    "or" => {
                        let left_reg = self.compile_expression(*left)?;
                        self.instructions.push(Copy { dest, src: left_reg });

                        let end = self.new_label();
                        self.instructions.push(JumpIfTrue { dest: end, src: dest });

                        let right_reg = self.compile_expression(*right)?;
                        self.instructions.push(Copy { dest, src: right_reg });
                        self.instructions.push(Label(end));
                        return Ok(dest)
                    }
                    _ => {} // continue
                }

                // Evaluate left and right — each just returns the register it lives in!
                let left_reg = self.compile_expression(*left)?;
                let right_reg = self.compile_expression(*right)?;

                match opstr {
                    "+" => self.instructions.push(Binary { dest, left: left_reg, right: right_reg, op: Operator::Add }),
                    "-" => self.instructions.push(Binary { dest, left: left_reg, right: right_reg, op: Operator::Sub }),
                    "*" => self.instructions.push(Binary { dest, left: left_reg, right: right_reg, op: Operator::Mul }),
                    "/" => self.instructions.push(Binary { dest, left: left_reg, right: right_reg, op: Operator::Div }),
                    "^" => self.instructions.push(Binary { dest, left: left_reg, right: right_reg, op: Operator::Pow }),
                    ".." => self.instructions.push(Binary { dest, left: left_reg, right: right_reg, op: Operator::Concat }),
                    "==" => self.instructions.push(Binary { dest, left: left_reg, right: right_reg, op: Operator::Eq }),
                    "~=" => self.instructions.push(Binary { dest, left: left_reg, right: right_reg, op: Operator::Ne }),
                    "<" => self.instructions.push(Binary { dest, left: left_reg, right: right_reg, op: Operator::Lt }),
                    "<=" => self.instructions.push(Binary { dest, left: left_reg, right: right_reg, op: Operator::Le }),
                    ">" => self.instructions.push(Binary { dest, left: left_reg, right: right_reg, op: Operator::Gt }),
                    ">=" => self.instructions.push(Binary { dest, left: left_reg, right: right_reg, op: Operator::Ge }),
                    thing => unimplemented!("{thing} not an implemented operator"),
                }
                Ok(dest)
            }

            // region:functions

            Expression::Call { .. } | Expression::MethodCall { .. } => {
                self.compile_invocation(expr, true)
            }

            Expression::FunctionDecl { name, params, body } => {
                let fn_reg;
                if let Some(fn_name) = name {
                    fn_reg = self.new_var(fn_name);
                } else {
                    fn_reg = self.new_temp();
                }

                let num_params = params.len();

                let mut function = Self::new();
                function.parent = self;
                function.scopes.push(Scope::new());
                for param in params {
                    function.new_var(param);
                }
                function.compile_statement(*body)?;
                function.scopes.pop();
                function.stamp_spans();

                self.instructions.push(LoadFunction {
                    dest: fn_reg,
                    function: function.instructions,
                    upvalues: function.upvalues,
                    num_params,
                    spans: function.spans,
                });

                Ok(fn_reg)
            }

            // endregion:functions
            // region:objects
            Expression::Field { object, index, .. } => {
                let temp = self.new_temp();

                let obj = self.compile_expression(*object)?;
                let idx = self.compile_expression(*index)?;

                self.instructions.push(GetField { dest: temp, object: obj, index: idx });
                Ok(temp)
            }

            Expression::Array(values) => {
                let array = self.new_temp();
                let mut compiled_expressions = Vec::with_capacity(values.len());
                for val in values {
                    compiled_expressions.push(self.compile_expression(val)?);
                }

                self.instructions.push(Array { dest: array, values: compiled_expressions });

                Ok(array)
            }

            Expression::Table(values) => {
                let table = self.new_temp();
                let mut compiled_expressions = Vec::with_capacity(values.len());
                for val in values {
                    compiled_expressions.push(self.compile_expression(val)?);
                }

                self.instructions.push(Table { dest: table, values: compiled_expressions });

                Ok(table)
            }

            // endregion:objects

            Expression::Unary { operator, right, .. } => {
                match operator.as_str() {
                    "-" => {
                        let zero = self.new_temp();
                        self.instructions.push(LoadFloat { dest: zero, value: 0. });
                        
                        let val = self.compile_expression(*right)?;

                        let new = self.new_temp();
                        self.instructions.push(Binary { dest: new, left: zero, right: val, op: Operator::Sub } );

                        Ok(new)
                    }
                    "#" => {
                        let val = self.compile_expression(*right)?;

                        let new = self.new_temp();
                        self.instructions.push(Length { dest: new, src: val }  );

                        Ok(new)
                    }
                    "not" => {
                        let val = self.compile_expression(*right)?;

                        let new = self.new_temp();
                        self.instructions.push(LoadBool { dest: new, value: true });
                        self.instructions.push(SkipIf(val, false));
                        self.instructions.push(LoadBool { dest: new, value: false });

                        Ok(new)
                    }
                    exp => unimplemented!("expression {:?}", exp),
                }
            }

            // exp => unimplemented!("expression {:#?}", exp),
        }
    }

    fn compile_invocation(&mut self, expr: Expression, truncate: bool) -> Result<VirtualVar, CompileError> {
        let span = expr.span();
        self.in_span(span, |c| c.compile_invocation_inner(expr, truncate))
    }

    fn compile_invocation_inner(&mut self, expr: Expression, truncate: bool) -> Result<VirtualVar, CompileError> {
        // ultra effecient code
        match expr {
            Expression::Call { callee, mut arguments, .. } => {
                let callee_reg = self.compile_expression(*callee)?;
                let mut eval_arg_regs = Vec::new();
                let mut expand_last = false;

                if let Some(last_expr) = arguments.pop() {
                    for arg in arguments {
                        eval_arg_regs.push(self.compile_expression(arg)?);
                    }
                    match last_expr {
                        Expression::Call { .. } | Expression::MethodCall { .. } => {
                            self.compile_invocation(last_expr, false)?;
                            expand_last = true;
                        }
                        _ => {
                            eval_arg_regs.push(self.compile_expression(last_expr)?);
                        }
                    }
                }

                let mut contiguous_args = Vec::new();
                for arg_reg in eval_arg_regs {
                    let temp = self.new_temp();
                    self.instructions.push(Copy { dest: temp, src: arg_reg });
                    contiguous_args.push(temp);
                }

                self.instructions.push(Call { callee: callee_reg, args: contiguous_args, multret: expand_last });

                let dest = self.new_temp();
                if truncate {
                    self.instructions.push(GetReturn { dest, index: 0 });
                }
                Ok(dest)
            }
            Expression::MethodCall { object, method_name, mut arguments, .. } => {
                let obj_reg = self.compile_expression(*object)?;

                let method_str_reg = self.new_temp();
                self.instructions.push(LoadString { dest: method_str_reg, value: method_name });

                let callee_reg = self.new_temp();
                self.instructions.push(GetField { dest: callee_reg, object: obj_reg, index: method_str_reg });

                let mut eval_arg_regs = Vec::new();
                let mut expand_last = false;

                if let Some(last_expr) = arguments.pop() {
                    for arg in arguments {
                        eval_arg_regs.push(self.compile_expression(arg)?);
                    }
                    match last_expr {
                        Expression::Call { .. } | Expression::MethodCall { .. } => {
                            self.compile_invocation(last_expr, false)?;
                            expand_last = true;
                        }
                        _ => {
                            eval_arg_regs.push(self.compile_expression(last_expr)?);
                        }
                    }
                }

                let mut contiguous_args = Vec::new();
                let self_temp = self.new_temp();
                self.instructions.push(Copy { dest: self_temp, src: obj_reg });
                contiguous_args.push(self_temp);

                for arg_reg in eval_arg_regs {
                    let temp = self.new_temp();
                    self.instructions.push(Copy { dest: temp, src: arg_reg });
                    contiguous_args.push(temp);
                }

                self.instructions.push(Call { callee: callee_reg, args: contiguous_args, multret: expand_last });

                let dest = self.new_temp();
                if truncate {
                    self.instructions.push(GetReturn { dest, index: 0 });
                }
                Ok(dest)
            }
            _ => unreachable!(),
        }
    }

    /// Compiles a program to IR and then to bytecode
    pub fn compile(&mut self, ast: Program, source: Arc<Source>) -> Result<Chunk, CompileError> {
        self.compile_program(ast)?;
        self.stamp_spans();

        let mut chunk = self.ir_generator.compile(
            std::mem::take(&mut self.instructions),
            std::mem::take(&mut self.spans),
            std::mem::take(&mut self.upvalues),
            0,
        )?;

        fn finalize(c: &mut Chunk, source: &Arc<Source>) {
            c.array_indexing = 1;
            c.source = Some(source.clone());
            for child in &mut c.functions {
                finalize(child, source);
            }
        }
        finalize(&mut chunk, &source);

        Ok(chunk)
    }
}