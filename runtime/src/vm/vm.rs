use bytecode::Opcode::{self, *};
use std::ops::{Deref, DerefMut};
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use rustc_hash::FxHashMap;
use slab::Slab;
use crate::span::{ErrorLocation, Span};
use crate::*;

// TODO: add metatables for non-table objects
// TODO: light userdata types
// CONSIDER: make the error text equal to lua's errors, this might not be done because I want to have better errors, even if it breaks compat with anything that reads the errors

/// Instruction layout (32-bit):
/// - 3-register format: [ 8-bit Opcode | 8-bit Target (A) | 8-bit Arg (B) | 8-bit Arg (C) ]
/// - Immediate format:  [ 8-bit Opcode | 8-bit Target (A) | 16-bit Constant Index (BC)   ]

#[allow(nonstandard_style)]
const __index: usize = 0;

// Update this when adding more metamethods
const METAMETHOD_COUNT: usize = 1;

/// Base variable type
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Variable {
    /// 64 bit floating point number.
    Float(f64),

    /// Boolean, true/false
    Boolean(bool),

    // Heap variables, these point to an index on the heap rather than storing it themselves
    /// Contains a pointer to a heap allocated closure
    Function(usize),

    /// Contains a pointer to a heap allocated array
    Array(usize),

    /// Contains a pointer to a heap allocated table
    Table(usize),

    /// Contains a pointer to a heap allocated string
    String(usize),

    /// Contains a pointer to a heap allocated coroutine
    Coroutine(usize),

    /// Contains a pointer to a heap allocated userdata
    Userdata(usize),

    /// Represents nothing, also known as null and none
    Nil,
}

// Hash for floats
impl Eq for Variable {}

impl Hash for Variable {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        match *self {
            Variable::Float(f) => {
                state.write_u8(0);
                let bits = (if f == 0.0 { 0.0 } else { f }).to_bits();
                state.write_u64(bits);
            }
            Variable::Boolean(b) => {
                state.write_u8(1);
                state.write_u8(b as u8);
            }
            Variable::Function(i) => {
                state.write_u8(2);
                state.write_usize(i);
            }
            Variable::Array(i) => {
                state.write_u8(3);
                state.write_usize(i);
            }
            Variable::Table(i) => {
                state.write_u8(4);
                state.write_usize(i);
            }
            Variable::String(i) => {
                state.write_u8(5);
                state.write_usize(i);
            }
            Variable::Coroutine(i) => {
                state.write_u8(6);
                state.write_usize(i);
            }
            Variable::Userdata(i) => {
                state.write_u8(7);
                state.write_usize(i);
            }
            Variable::Nil => {
                state.write_u8(8);
            }
        }
    }
}

macro_rules! impl_relational_op {
    ($fn_name:ident, $op:tt) => {
        #[inline(always)]
        pub fn $fn_name(&self, other: &Self, vm: &VM) -> Result<bool, RuntimeError> {
            match (self, other) {
                (Variable::Float(a), Variable::Float(b)) => Ok(a $op b),
                (Variable::String(a), Variable::String(b)) => {
                    // String equality fast path for <= and >=
                    if a == b {
                        return Ok("" $op ""); // evaluates true for <=, false for <
                    }
                    let str_a = &vm.strings[*a];
                    let str_b = &vm.strings[*b];
                    Ok(str_a $op str_b)
                }
                _ => Err(RuntimeError::TypeError(format!("attempt to compare {} with {}", self.type_name(), other.type_name()))),
            }
        }
    };
}

impl Variable {
    pub fn type_name(&self) -> &'static str {
        match self {
            Variable::Float(_) => "number",
            Variable::Boolean(_) => "boolean",
            Variable::Function(_) => "function",
            Variable::String(_) => "string",
            Variable::Array(_) => "array",
            Variable::Table(_) => "table",
            Variable::Coroutine(_) => "thread",
            Variable::Userdata(_) => "userdata",
            Variable::Nil => "nil",
        }
    }

    #[inline(always)]
    /// Checks if a variable is truthy according to VM rules
    pub fn is_truthy(&self) -> bool {
        match self {
            Variable::Nil => false,
            Variable::Boolean(b) => *b,
            _ => true, // Everything other than nil and false is truthy
        }
    }

    #[inline(always)]
    /// Checks if a variable is equal to another variable
    pub fn is_equal(&self, other: &Variable) -> bool {
        // This is a bit useless right now, this is because
        // its intended to prevent a rewrite if this ever does
        // do something. (e.g., string interning gets reworked)

        // Strings work because interning makes the pointers of 2 equal strings the same pointer.
        self == other
    }

    impl_relational_op!(less_than, <);
    impl_relational_op!(less_or_equal, <=);
}

/// Stores the current call frame for function calling
#[derive(Debug, Clone, Copy)]
pub struct CallFrame {
    /// The index of the function on the heap
    pub closure_idx: usize,
    /// The Instruction Pointer
    pub ip: usize,
    /// Where this function's registers start in the global register array
    pub register_base: usize, 
    /// If this CallFrame was pushed from Rust
    pub from_rust: bool,
}

/// Runtime array struct, automatically handles bounds checking and returns proper variables 
pub struct Array(pub Vec<Variable>);

impl Array {
    fn new() -> Self {
        Self(Vec::new())
    }

    pub fn get(&self, index: usize) -> Variable {
        self.0.get(index).copied().unwrap_or(Variable::Nil)
    }

    pub fn set(&mut self, index: usize, var: Variable) {
        if index >= self.0.len() {
            // Resize vector and fill missing slots with nil
            self.0.resize(index + 1, Variable::Nil);
        }
        self.0[index] = var;
    }
}

// Derefs so that you dont have to type .0
impl Deref for Array {
    type Target = [Variable];

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl DerefMut for Array {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl From<Vec<Variable>> for Array {
    fn from(vec: Vec<Variable>) -> Self {
        Self(vec)
    }
}

#[derive(Debug, PartialEq, Clone, Copy)]
pub enum CoroutineState {
    Suspended,
    Running,
    Dead,
}

#[derive(Debug)]
pub struct Coroutine {
    pub registers: Vec<Variable>,
    pub frames: Vec<CallFrame>,
    pub state: CoroutineState,
    pub caller: Option<usize>,
    pub open_upvalues: Vec<usize>, 
}

/// Cached metamethods for faster lookup
#[derive(Debug)]
pub struct Metamethods([Variable; METAMETHOD_COUNT]);

impl Metamethods {
    pub fn new() -> Self {
        Self([Variable::Nil])
    }

    pub fn get(&self, idx: usize) -> Variable {
        self.0[idx]
    }
}

#[derive(Debug)]
pub enum UserDataPayload {
    Value(u64), 
    Pointer(Box<dyn std::any::Any>), 
}

#[derive(Debug)]
pub struct Userdata {
    pub payload: UserDataPayload,
    pub metatable: Option<usize>,
}

/// Runtime table struct
#[derive(Default, Debug)]
pub struct Table {
    pub map: FxHashMap<Variable, Variable>,
    pub array: Vec<Variable>,
    pub metamethods: Option<Box<Metamethods>>,
    pub metatable: Option<usize>,
}

impl Table {
    pub fn new() -> Self {
        Default::default()
    }

    /// Get the variable stored at the index.
    /// 
    /// Note that this acts like rawget as it is guaranteed to **not** invoke any metamethods.
    pub fn get(&self, index: Variable) -> Variable {
        match index {
            Variable::Float(f) if f.fract() == 0.0 && f >= 0.0 => {
                let idx = f as usize;
                if idx < self.array.len() {
                    self.array[idx]
                } else {
                    self.map.get(&index).copied().unwrap_or(Variable::Nil)
                }
            } 
            _ => self.map.get(&index).copied().unwrap_or(Variable::Nil),
        }
    }

    /// Sets a variable on the table, but forces it to be on the hashmap.
    /// 
    /// This is **not** recommended for normal usage as it can easily cause memory leaks.
    pub fn set_map(&mut self, index: Variable, var: Variable) {
        self.map.insert(index, var);

        if let Some(mt) = &mut self.metamethods {
            Self::try_move_to_metamethods(mt.deref_mut(), &index, &var); 
        }
    }

    /// Sets the field to a variable. Note that this acts like rawset as it is guaranteed to **not** invoke any metamethods.
    pub fn set_field(&mut self, vm: &mut VM, field: &str, var: Variable) {
        let idx = vm.new_string(field);
        self.set(idx, var);
    }

    /// Sets a variable on the table at the desired index.
    /// 
    /// Note that this acts like rawset as it is guaranteed to **not** invoke any metamethods.
    pub fn set(&mut self, index: Variable, var: Variable) {
        match index {
            Variable::Float(f) => {
                if f.fract() == 0.0 && f >= 0.0 {
                    let idx = f as usize;
                    let cap = self.array.capacity();

                    // Sparse indices
                    if idx > cap {
                        self.set_map(index, var);
                    } 
                    // Resize the array if its at max capacity
                    else if idx == cap {
                        self.array.reserve(1); 
                        self.array.resize(idx + 1, Variable::Nil);
                        self.array[idx] = var;

                        self.map.remove(&index);

                        for i in (cap + 1)..self.array.capacity() {
                            if let Some(migrated) = self.map.remove(&Variable::Float(i as f64)) {
                                if self.array.len() <= i {
                                    self.array.resize(i + 1, Variable::Nil);
                                }
                                self.array[i] = migrated;
                            }
                        }
                    } 
                    // Put it in the array
                    else {
                        if self.array.len() <= idx {
                            self.array.resize(idx + 1, Variable::Nil);
                        }
                        self.array[idx] = var;
                    }
                } else {
                    // Negatives and decimals
                    self.set_map(index, var);
                }
            }
            _ => self.set_map(index, var),
        }
    }

    #[inline(always)]
    fn try_move_to_metamethods(mt: &mut Metamethods, key: &Variable, value: &Variable) {
        if let Variable::String(idx) = *key {
            if idx < METAMETHOD_COUNT {
                mt.0[idx] = *value;
            }
        }
    }

    pub fn activate_metamethods(&mut self) {
        let mut mt = Metamethods::new();

        for (key, value) in self.map.iter() {
            Self::try_move_to_metamethods(&mut mt, key, value); 
        }

        self.metamethods = Some(Box::new(mt));
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct Upvalue { pub pos: u8, pub direct: bool }

#[derive(Debug, Default, Clone)]
pub struct Closure {
    pub upvalues: Vec<usize>,
    pub chunk: usize,
}

#[derive(Debug, Clone, Copy)]
pub enum VMUpvalue {
    Open { co: usize, slot: usize },
    Closed(Variable),
}

/// Virtual Machine
#[derive(Default)]
pub struct VM {
    /* Registers */
    /// Every global
    /// TODO: Make this a table when they are implented.
    pub globals: HashMap<String, Variable>,
    /// The call stack is where arguments are pushed on function calls, these are used specifically for the rust api.
    pub call_stack: Vec<Variable>,
    /// Every register stored on the VM
    pub registers: Vec<Variable>,
    /// Return values when a function returns
    pub return_values: Vec<Variable>,

    /// The call frames
    pub frames: Vec<CallFrame>,
    
    /* Heap */
    /// Function related stuff
    pub functions: Slab<Chunk>,
    pub closures: Slab<Closure>,
    pub upvalues: Slab<VMUpvalue>,

    /// Every allocated array
    pub arrays: Slab<Array>,

    /// Every allocated table
    pub tables: Slab<Table>,
    
    /// Every allocated string
    pub strings: Slab<String>,

    /// Every allocated userdata
    pub userdatas: Slab<Userdata>,

    /// Every allocated coroutine
    pub coroutines: Slab<Coroutine>,
    /// The index of the currently executing coroutine
    pub current_co: usize,
    /// The depth of native calls
    pub native_depth: usize,

    /// String storage used by the string interner
    /// TODO: Optimize/replace this
    pub interned_strings: FxHashMap<String, usize>,

    /// UNUSED: Intended for when JIT is implemented
    pub jit: bool,

    /// UNUSED: Intended for when things like spanning is implemented so theres better runtime error handling, 
    /// but you can turn it off for better performance. Spanning has been added but not this yet
    pub debug: bool,

    /// Custom user defined data, this is intended so that the host application can store data on the VM.
    pub userdata: *mut std::ffi::c_void,

    pub registry: FxHashMap<String, Variable>,

    pub yielded: bool,
    pub co_yielded: bool,
    pub error_location: Option<ErrorLocation>,
}

impl VM {
    /// Creates a new VM with default values and JIT disabled.
    pub fn new() -> Self {
        let mut vm = VM {
            debug: true,
            jit: false,
            ..Default::default()
        };
        
        // Setup the Main Thread at index 0
        let main_co = Coroutine {
            registers: Vec::new(),
            frames: Vec::new(),
            state: CoroutineState::Running,
            caller: None,
            open_upvalues: Vec::new(),
        };
        vm.current_co = vm.coroutines.insert(main_co);

        // Setup default interned strings
        assert_eq!(vm.intern_string("__index"), __index);
        
        vm
    }

    pub fn format_error(&self, err: &RuntimeError) -> String {
        match &self.error_location {
            Some(loc) => loc.render(&err.to_string()),
            None => err.to_string(),
        }
    }

    // region:exec

    /// Swaps the frames from the coroutine and the VM
    pub fn swap_context(&mut self, target_co: usize) {
        let current_id = self.current_co;
        if current_id == target_co {
            return;
        }

        // Store the active state into the outgoing coroutine
        std::mem::swap(&mut self.registers, &mut self.coroutines[current_id].registers);
        std::mem::swap(&mut self.frames, &mut self.coroutines[current_id].frames);

        // Load the target coroutine's state into the VM
        std::mem::swap(&mut self.registers, &mut self.coroutines[target_co].registers);
        std::mem::swap(&mut self.frames, &mut self.coroutines[target_co].frames);

        self.current_co = target_co;
    }

    /// Execute a chunk on the VM.
    pub fn execute(&mut self, main_chunk: Chunk) -> Result<(), RuntimeError> {
        self.error_location = None;

        // Put the main chunk on the heap so the VM can reference it by index
        let closure_idx = self.new_closure(main_chunk);

        // Push the very first CallFrame
        self.frames.push(CallFrame {
            closure_idx,
            ip: 0,
            register_base: 0, // Starts at register 0
            from_rust: true,
        });

        self.run()
    }

    pub fn run(&mut self) -> Result<(), RuntimeError> {
        let mut frame = CallFrame { closure_idx: usize::MAX, ip: 0, register_base: 0, from_rust: false };
        let result = self.run_inner(&mut frame);

        // Innermost run() wins (nested runs from metamethods/pcall get here first).
        // frame.ip already points one past the instruction that failed.
        if result.is_err() && self.error_location.is_none() {
            self.error_location = self.location_at(frame.closure_idx, frame.ip.saturating_sub(1));
        }
        result
    }

    pub fn location_at(&self, closure_idx: usize, pc: usize) -> Option<ErrorLocation> {
        let chunk = self.get_chunk(closure_idx).ok()?;
        let span = *chunk.spans.get(pc)?;
        if span.is_none() { return None; }
        Some(ErrorLocation { span, source: chunk.source.clone()? })
    }

    /// Start executing from a main function index
    fn run_inner(&mut self, frame: &mut CallFrame) -> Result<(), RuntimeError> {
        // Grab top frame
        loop {
            *frame = match self.frames.last().copied() {   // was: let mut frame = match ...
                Some(f) => f,
                None => break,
            };

            let current_closure_idx = frame.closure_idx;

            // Execute instructions for this frame
            loop {
                if self.yielded {
                    return Ok(());
                }
                if self.co_yielded {
                    self.co_yielded = false;
                    return Ok(());
                }

                let instruction = {
                    let chunk = self.get_chunk(current_closure_idx)?;
                    
                    chunk.code[frame.ip]
                };
                
                frame.ip += 1;
                
                let opcode_byte = (instruction >> 24) as u8;
                let opcode: Opcode = unsafe { std::mem::transmute(opcode_byte) };

                // eprintln!("[{:>3}] {} base={} frames={}",
                // frame.ip - 1, bytecode::opcode_name(opcode_byte), frame.register_base, self.frames.len());

                // Math macro
                macro_rules! binary_op {
                    // Shorthand for standard operators (+, -, *, /, %)
                    ($op:tt) => {
                        binary_op!(|a, b| a $op b, stringify!($op))
                    };

                    // The core implementation that accepts any function/closure
                    ($func:expr, $name:expr) => {{
                        let target = (instruction >> 16) as u8;
                        let a = (instruction >> 8) as u8;
                        let b = instruction as u8;

                        let var_a = self.get_register(a);
                        let var_b = self.get_register(b);

                        match (var_a, var_b) {
                            (Variable::Float(f1), Variable::Float(f2)) => {
                                // Call the function/closure
                                let result = ($func)(f1, f2);
                                self.set_register(target as usize, Variable::Float(result));
                            }
                            (left, right) => {
                                return Err(RuntimeError::TypeError(format!(
                                    "Cannot perform binary operation '{}' on {} and {}",
                                    $name,
                                    left.type_name(),
                                    right.type_name()
                                )));
                            }
                        }
                    }};
                }

                match opcode {
                    /* LOAD OPCODES */
                    // region:load

                    LOADFLOAT => {
                        let target = (instruction >> 16) as u8;
                        let arg = instruction as u16;
                        
                        // Temporarily borrow the chunk to get the constant
                        let float_val = {
                            let chunk = self.get_chunk(current_closure_idx)?;
                            f64::from_bits(chunk.constants[arg as usize])
                        };
                        
                        self.set_register(target as usize, Variable::Float(float_val));
                    }

                    LOADSTR => {
                        let target = (instruction >> 16) as u8;
                        let arg = instruction as u16;

                        // Temporarily borrow the chunk to get the constant
                        let s = {
                            let chunk = self.get_chunk(current_closure_idx)?;
                            // TODO: get rid of .clone
                            chunk.string_constants[arg as usize].clone()
                        };

                        let str_idx = self.intern_string(&s);
                        self.set_register(target as usize, Variable::String(str_idx));
                    }

                    LOADFUNC => {
                        let target = (instruction >> 16) as u8;
                        let child = instruction as u16;

                        let closure = self.make_closure(current_closure_idx, child as usize, frame.register_base)?;
                        self.set_register(target as usize, Variable::Function(closure));
                    }

                    GET_UPVALUE => {
                        let target = (instruction >> 16) as u8;
                        let idx = (instruction >> 8) as u8;

                        let id = self.upvalue_id(current_closure_idx, idx)?;
                        let value = self.read_upvalue(id);
                        self.set_register(target as usize, value);
                    }

                    SET_UPVALUE => {
                        let src = (instruction >> 16) as u8;
                        let idx = (instruction >> 8) as u8;

                        let id = self.upvalue_id(current_closure_idx, idx)?;
                        let value = self.get_register(src);
                        self.write_upvalue(id, value);
                    }

                    CLOSE_UPVALUE => {
                        let reg = (instruction >> 16) as u8;
                        self.close_upvalue_at(self.current_co, frame.register_base + reg as usize);
                    }

                    LOADBOOL => {
                        let target = (instruction >> 16) as u8;
                        let arg = (instruction >> 8) as u8;

                        self.set_register(target as usize, Variable::Boolean(arg != 0));
                    }

                    LOADNIL => {
                        let target = (instruction >> 16) as u8;
                        self.set_register(target as usize, Variable::Nil);
                    }

                    // endregion:load
                    
                    // Binary ops
                    ADD => binary_op!(+),
                    MIN => binary_op!(-),
                    DIV => binary_op!(/),
                    MUL => binary_op!(*),
                    POW => binary_op!(f64::powf, "^"),
                    CONCAT => {
                        let target = (instruction >> 16) as u8;
                        let a = (instruction >> 8) as u8;
                        let b = instruction as u8;

                        let var_a = self.get_register(a);
                        let var_b = self.get_register(b);

                        let left = self.num_to_str(var_a)?;
                        let right = self.num_to_str(var_b)?;

                        let str_idx = self.intern_string(&(left + &right));
                        self.set_register(target as usize, Variable::String(str_idx));
                    }

                    MOV => {
                        let target = (instruction >> 16) as u8;
                        let arg = (instruction >> 8) as u8;

                        let var = self.get_register(arg);
                        self.set_register(target as usize, var);
                    }

                    // region:branching
                    
                    TEST => {
                        let condition = (instruction >> 16) as u8;
                        let val = (instruction >> 8) as u8;

                        if self.get_register(condition).is_truthy() as u8 == val {
                            frame.ip += 1;
                        }
                    }
                    
                    JMP => {
                        let offset = ((instruction << 8) as i32) >> 8;
                        frame.ip = frame.ip.wrapping_add_signed((offset - 1) as isize);
                    }
                    
                    // endregion:branching
                    // region:comparison

                    EQ => {
                        let target = (instruction >> 16) as u8;
                        let left = (instruction >> 8) as u8;
                        let right = instruction as u8;

                        let equal = self.get_register(left).is_equal(&self.get_register(right));
                        self.set_register(target as usize, Variable::Boolean(equal));
                    }

                    NOTEQ => {
                        let target = (instruction >> 16) as u8;
                        let left = (instruction >> 8) as u8;
                        let right = instruction as u8;

                        let equal = self.get_register(left).is_equal(&self.get_register(right));
                        self.set_register(target as usize, Variable::Boolean(!equal));
                    }

                    LT => {
                        let target = (instruction >> 16) as u8;
                        let left = (instruction >> 8) as u8;
                        let right = instruction as u8;

                        let equal = self.get_register(left).less_than(&self.get_register(right), self)?;
                        self.set_register(target as usize, Variable::Boolean(equal));
                    }

                    LTEQ => {
                        let target = (instruction >> 16) as u8;
                        let left = (instruction >> 8) as u8;
                        let right = instruction as u8;

                        let equal = self.get_register(left).less_or_equal(&self.get_register(right), self)?;
                        self.set_register(target as usize, Variable::Boolean(equal));
                    }

                    // endregion:comparison
                    // region:globals

                    GET_GLOBAL => {
                        let target = (instruction >> 16) as u8;
                        let name_pos = instruction as u16;

                        // Temporarily borrow heap to get the string name
                        let name = {
                            let chunk = self.get_chunk(current_closure_idx)?;
                            &chunk.string_constants[name_pos as usize]
                        };
                        
                        // Get the variable, or return nil if it doesn't exist
                        let variable = self.globals.get(name).copied().unwrap_or(Variable::Nil);
                        self.set_register(target as usize, variable);
                    }

                    SET_GLOBAL => {
                        let value = (instruction >> 16) as u8;
                        let name_pos = instruction as u16;
                        
                        let name = {
                            let chunk = self.get_chunk(current_closure_idx)?;
                            &chunk.string_constants[name_pos as usize]
                        };
                        
                        self.globals.insert(name.to_string(), self.get_register(value));
                    }

                    // endregion:globals
                    // region:functions

                    CALL => {
                        let target = (instruction >> 16) as u8;
                        let start = (instruction >> 8) as u8;
                        let arg_count = instruction as u8;

                        // Decode if there are multiple return values
                        let multret = (arg_count & 0x80) != 0;
                        let fixed_arg_count = arg_count & 0x7F;

                        self.frames.last_mut().unwrap().ip = frame.ip;
                        let func_var = self.get_register(target);

                        let mut args = Vec::with_capacity(fixed_arg_count as usize + if multret { self.return_values.len() } else { 0 });
                        for i in 0..fixed_arg_count {
                            let arg_reg = start + i;
                            args.push(self.get_register(arg_reg));
                        }
                        
                        // if multiret is true append whatever results are currently in the buffer
                        if multret {
                            args.extend_from_slice(&self.return_values);
                        }

                        let context_changed = self.rcall(func_var, &args, false)?;
                        if context_changed {
                            break;
                        } else {
                            *frame = *self.frames.last().unwrap();
                        }
                    }

                    RET => {
                        let start = (instruction >> 8) as u8;
                        let arg_count = instruction as u8;
                        
                        let multret = (arg_count & 0x80) != 0;
                        let fixed_arg_count = arg_count & 0x7F;
                            
                        let mut final_returns = Vec::with_capacity(fixed_arg_count as usize + if multret { self.return_values.len() } else { 0 });
                        for i in 0..fixed_arg_count {
                            final_returns.push(self.get_register(start + i));
                        }
                        if multret {
                            final_returns.extend_from_slice(&self.return_values);
                        }
                        self.return_values = final_returns;

                        let popped = self.frames.pop().unwrap();
                        self.close_upvalues(self.current_co, popped.register_base);
                        self.registers.truncate(popped.register_base);

                        // If this specific frame was pushed by Rust, exit run() to hand control back
                        if popped.from_rust {
                            return Ok(()); 
                        }

                        // Otherwise resume standard bytecode execution
                        break;
                    }

                    GET_RET => {
                        let target = (instruction >> 16) as u8;
                        let index = (instruction >> 8) as u8;

                        let var = self.return_values.get(index as usize).copied().unwrap_or(Variable::Nil);
                        self.set_register(target as usize, var);
                    }

                    // endregion:functions
                    // region:objects
                    NEW_ARRAY => {
                        let target = (instruction >> 16) as u8;
                        
                        // Allocate array and set the target to the pointer
                        let array_idx = self.arrays.insert(Array::new());
                        self.set_register(target as usize, Variable::Array(array_idx));
                    }
                    NEW_TABLE => {
                        let target = (instruction >> 16) as u8;
                        
                        // Allocate array and set the target to the pointer
                        let table_idx = self.tables.insert(Table::new());
                        self.set_register(target as usize, Variable::Table(table_idx));
                    }
                    GET_FIELD => {
                        let dest = (instruction >> 16) as u8;
                        let arr_reg = (instruction >> 8) as u8;
                        let idx_reg = instruction as u8;

                        let indexing = self.get_chunk(current_closure_idx)?.array_indexing;

                        let arr = self.get_register(arr_reg);
                        let idx = self.get_register(idx_reg);

                        self.get_field(arr, idx, indexing, dest as usize)?;
                    }
                    SET_FIELD => {
                        let target = (instruction >> 16) as u8;
                        let index = (instruction >> 8) as u8;
                        let val = instruction as u8;

                        let target_var = self.get_register(target);
                        let idx_var = self.get_register(index);
                        let value_to_set = self.get_register(val);

                        let indexing = self.get_chunk(current_closure_idx)?.array_indexing;

                        // Read and validate the target register
                        match target_var {
                            Variable::Array(array_idx) => {
                                // Read and validate the index register
                                let idx = match idx_var {
                                    Variable::Float(f) => (f - indexing as f64) as usize,
                                    var => {
                                        return Err(RuntimeError::TypeError(format!(
                                            "attempted to index array with {}",
                                            var.type_name()
                                        )));
                                    }
                                };

                                // Read the value to insert
                                let array = match self.arrays.get_mut(array_idx) {
                                    Some(a) => a,
                                    None => {
                                        return Err(RuntimeError::InternalError(format!(
                                            "Invalid array handle {array_idx}"
                                        )));
                                    }
                                };

                                array.set(idx, value_to_set);
                            }
                            Variable::Table(table_idx) => {
                                let idx = match idx_var {
                                    Variable::Float(f) => Variable::Float(f - indexing as f64),
                                    var => var
                                };

                                let table = match self.tables.get_mut(table_idx) {
                                    Some(a) => a,
                                    None => {
                                        return Err(RuntimeError::InternalError(format!(
                                            "Invalid table handle {table_idx}"
                                        )));
                                    }
                                };

                                table.set(idx, value_to_set);
                            }
                            var => {
                                return Err(RuntimeError::TypeError(format!(
                                    "attempted to index {}",
                                    var.type_name()
                                )));
                            }
                        };
                    }
                    APPEND_ARRAY => {
                        let target = (instruction >> 16) as u8;
                        let val = (instruction >> 8) as u8;

                        let target_var = self.get_register(target);
                        let value_to_set = self.get_register(val);

                        // Match on the target variable
                        match target_var {
                            Variable::Array(array_idx) => {
                                let array = match self.arrays.get_mut(array_idx) {
                                    Some(a) => a,
                                    None => {
                                        return Err(RuntimeError::InternalError(format!(
                                            "invalid array handle {array_idx}"
                                        )));
                                    }
                                };

                                array.set(array.len(), value_to_set);
                            }
                            Variable::Table(table_idx) => {
                                let table = match self.tables.get_mut(table_idx) {
                                    Some(t) => t,
                                    None => {
                                        return Err(RuntimeError::InternalError(format!(
                                            "invalid table handle {table_idx}"
                                        )));
                                    }
                                };

                                table.set(Variable::Float(table.array.len() as f64), value_to_set);
                            }
                            var => {
                                return Err(RuntimeError::TypeError(format!(
                                    "attempted to append to {}",
                                    var.type_name()
                                )));
                            }
                        }
                    }
                    LEN => {
                        let target = (instruction >> 16) as u8;
                        let src = (instruction >> 8) as u8;

                        let len = match self.get_register(src) {
                            Variable::Table(tb_idx) => {
                                let table = match self.tables.get(tb_idx) {
                                    Some(t) => t,
                                    None => {
                                        return Err(RuntimeError::InternalError(format!(
                                            "invalid table handle {tb_idx}"
                                        )));
                                    }
                                };

                                // If index 0 is nil, the table length is 0
                                if table.get(Variable::Float(0.0)) == Variable::Nil {
                                    0
                                } else {
                                    // find a `high` where table[high] == nil
                                    let mut low: usize = 0;
                                    let mut high: usize = 1;

                                    while table.get(Variable::Float(high as f64)) != Variable::Nil {
                                        low = high;
                                        high = high.checked_mul(2).unwrap_or(usize::MAX);
                                        if high == usize::MAX {
                                            break;
                                        }
                                    }

                                    // Binary search between low and high
                                    while high - low > 1 {
                                        let mid = low + (high - low) / 2;
                                        if table.get(Variable::Float(mid as f64)) == Variable::Nil {
                                            high = mid;
                                        } else {
                                            low = mid;
                                        }
                                    }

                                    // low is the index of the last non-nil element
                                    low + 1
                                }
                            }

                            Variable::Array(array_idx) => {
                                let array = match self.arrays.get(array_idx) {
                                    Some(t) => t,
                                    None => {
                                        return Err(RuntimeError::InternalError(format!(
                                            "invalid table handle {array_idx}"
                                        )));
                                    }
                                };

                                let mut len = array.len();
                                while len > 0 && array.get(len - 1) == Variable::Nil {
                                    len -= 1;
                                }

                                len
                            }
                            Variable::String(s) => match self.strings.get(s) {
                                    Some(string) => string.len(),
                                    None => {
                                        return Err(RuntimeError::InternalError(format!(
                                            "invalid string handle {s}"
                                        )));
                                    }
                                },
                            ty => {
                                return Err(RuntimeError::TypeError(format!(
                                    "attempt to get length of a {} value",
                                    ty.type_name()
                                )));
                            }
                        };

                        self.set_register(target as usize, Variable::Float(len as f64));
                    }
                    // endregion:arrays

                    // This is intended for debugging
                    // It cannot catch opcodes that are undefined, only unimplemented ones.
                    #[allow(unreachable_patterns)]
                    unimplemented_op => return Err(RuntimeError::NotFound(format!("Could not execute opcode `{}`, as no functionality is defined for it.", bytecode::opcode_name(unimplemented_op as u8))))
                }
            } 
        }
        Ok(())
    }

    // CONSIDER: merge rcall and call somehow maybe?? idk its just a bit weird to have 2 functions for calling that only swap one single variable
    fn rcall(&mut self, func: Variable, args: &[Variable], from_rust: bool) -> Result<bool, RuntimeError> {
        let closure_idx = match func {
            Variable::Function(idx) => idx,
            _ => return Err(RuntimeError::TypeError(
                format!("attempt to call a {} value", func.type_name())
            )),
        };

        let rust_func = self.get_chunk(closure_idx)?.rust_function;

        if let Some(func) = rust_func {
            self.call_stack.clear();
            self.call_stack.extend_from_slice(args);
            
            self.native_depth += 1;
            let result = func(self);
            self.native_depth -= 1;
            result?;

            // Only break out of the instruction loop if yielding the VM or coroutine
            Ok(self.yielded || self.co_yielded)
        } else {
            let new_base = self.registers.len();
            self.registers.extend_from_slice(args);
            
            self.frames.push(CallFrame {
                closure_idx,
                ip: 0,
                register_base: new_base,
                from_rust,
            });

            // If invoked from Rust (pcall, metamethod, host API), run until done
            if from_rust {
                self.native_depth += 1;
                let res = self.run();
                self.native_depth -= 1;
                res?;
            }
            
            // Break inner loop so outer loop loads the new CallFrame
            Ok(true) 
        }
    }

    /// Calls a function from Rust synchronously
    pub fn call(&mut self, func: Variable, args: &[Variable]) -> Result<(), RuntimeError> {
        if self.native_depth == 0 { self.error_location = None; }
        self.rcall(func, args, true)?;
        Ok(())
    }

    // endregion:exec

    pub fn get_field(&mut self, arr: Variable, idx: Variable, indexing: u8, dest: usize) -> Result<(), RuntimeError> {
        match arr {
            Variable::Array(array_idx) => {
                let array = match self.arrays.get(array_idx) {
                    Some(a) => a,
                    None => {
                        return Err(RuntimeError::InternalError(
                            format!("Invalid array handle {array_idx}")
                        ))
                    }
                };

                match idx {
                    Variable::Float(f) => {
                        self.set_register(dest, array.get((f - indexing as f64) as usize));
                    }
                    var => {
                        return Err(RuntimeError::TypeError(format!(
                            "attempted to index array with {}",
                            var.type_name()
                        )));
                    }
                }
            }
            Variable::Table(table_idx) => {
                let table = match self.tables.get(table_idx) {
                    Some(a) => a,
                    None => {
                        return Err(RuntimeError::InternalError(
                            format!("Invalid table handle {table_idx}")
                        ))
                    }
                };
                let val = match idx {
                    Variable::Float(f) => table.get(Variable::Float(f - indexing as f64)),
                    var => table.get(var),
                };
                
                if let Variable::Nil = val {
                    if let Some(mt) = table.metatable {
                        let metamethods = self
                            .tables
                            .get(mt)
                            .ok_or_else(|| RuntimeError::InternalError(format!("Invalid metatable handle {mt}")))?
                            .metamethods
                            .as_ref()
                            .ok_or_else(|| RuntimeError::InternalError(format!("Table {mt} was not activated with activate_metamethods()")))?;
                        
                        let method = metamethods.get(__index);
                        match method {
                            Variable::Function(_) => {
                                self.call(method, &[arr, idx])?;

                                let result = self.return_values.first().copied().unwrap_or(Variable::Nil);
                                self.set_register(dest, result);
                            }
                            Variable::Nil => {
                                self.set_register(dest, Variable::Nil);
                            }
                            _ => {self.get_field(method, idx, indexing, dest)?;},
                        };

                        return Ok(());
                    }
                }

                self.set_register(dest, val);
            }
            Variable::Userdata(userdata_idx) => {
                let userdata = match self.userdatas.get(userdata_idx) {
                    Some(a) => a,
                    None => {
                        return Err(RuntimeError::InternalError(
                            format!("Invalid userdata handle {userdata_idx}")
                        ))
                    }
                };
                
                if let Some(mt) = userdata.metatable {
                    let metamethods = self
                        .tables
                        .get(mt)
                        .ok_or_else(|| RuntimeError::InternalError(format!("Invalid metatable handle {mt}")))?
                        .metamethods
                        .as_ref()
                        .ok_or_else(|| RuntimeError::InternalError(format!("Table {mt} was not activated with activate_metamethods()")))?;
                    
                    let method = metamethods.get(__index);
                    match method {
                        Variable::Function(_) => {
                            self.call(method, &[arr, idx])?;

                            let result = self.return_values.first().copied().unwrap_or(Variable::Nil);
                            self.set_register(dest, result);
                        }
                        Variable::Nil => {} // fall through (so it doesnt do a lookup on nil)
                        _ => {self.get_field(method, idx, indexing, dest)?;},
                    };

                    return Ok(());
                }

                return Err(RuntimeError::TypeError("attempted to index userdata".to_string()));
            }
            var => {
                return Err(RuntimeError::TypeError(format!(
                    "attempted to index {}",
                    var.type_name()
                )));
            }
        }

        Ok(())
    }

    // UNUSED: this is for later
    pub fn collect_garbage(&mut self) {
        use std::collections::HashSet;

        let mut marked_arrays = HashSet::new();
        let mut marked_strings = HashSet::new();

        // Mark, find all reachable variables
        let mut worklist: Vec<Variable> = Vec::new();

        // Collect roots from registers, globals, and stack
        worklist.extend(self.registers.iter().copied());
        worklist.extend(self.globals.values().copied());
        worklist.extend(self.call_stack.iter().copied());

        // Not sure if this needs to run on return values, but im concerned about a situation like:
        // `var["a" .. "b"] = func()` where it might call the gc between RET and GET_RET.
        // Either way, this is basically free compared to the rest of the gc so preventing edge cases that may or may not exist is a better idea i think.
        worklist.extend(self.return_values.iter().copied());

        // Traverse the worklist
        while let Some(var) = worklist.pop() {
            match var {
                Variable::Array(idx) => {
                    if marked_arrays.insert(idx) {
                        // If it hasn't seen this array yet, trace its elements too
                        if let Some(arr) = self.arrays.get(idx) {
                            worklist.extend(arr.0.iter().copied());
                        }
                    }
                }
                Variable::String(idx) => {
                    marked_strings.insert(idx);
                }
                _ => {}
            }
        }

        // Sweep, remove unreferenced slots from the Slabs
        self.arrays.retain(|idx, _| marked_arrays.contains(&idx));

        self.interned_strings.retain(|_, idx| marked_strings.contains(idx));
        self.strings.retain(|idx, _| marked_strings.contains(&idx));
    }

    pub fn table_get(&mut self, table_idx: usize, key: Variable) -> Result<Variable, RuntimeError> {
        // We use a block to strictly scope the immutable borrow of `self.tables`.
        // This is necessary because calling an __index function requires a mutable borrow of `self`.
        let (raw_val, metatable_idx) = {
            let table = self.tables.get(table_idx).ok_or_else(|| {
                RuntimeError::InternalError(format!("Invalid table handle {table_idx}"))
            })?;
            
            (table.get(key), table.metatable)
        };

        // If it's found in the table directly, return it.
        if raw_val != Variable::Nil {
            return Ok(raw_val);
        }

        // Fall back to the __index metamethod if it exists.
        if let Some(mt) = metatable_idx {
            let method = {
                let metamethods = self.tables.get(mt)
                    .ok_or_else(|| RuntimeError::InternalError(format!("Invalid metatable handle {mt}")))?
                    .metamethods.as_ref()
                    .ok_or_else(|| RuntimeError::InternalError(format!("Table {mt} was not activated with activate_metamethods()")))?;
                
                metamethods.get(__index)
            };

            match method {
                // If __index is a function, call it with (table, key)
                Variable::Function(_) => {
                    let table_var = Variable::Table(table_idx);
                    self.call(method, &[table_var, key])?;
                    
                    // Grab the result from the return buffer
                    Ok(self.return_values.first().copied().unwrap_or(Variable::Nil))
                }
                // If __index is nil, it falls through and returns Nil
                Variable::Nil => Ok(Variable::Nil),
                // If __index is another table (or object), recursively index it!
                _ => self.index_object(method, key),
            }
        } else {
            Ok(Variable::Nil)
        }
    }

    /// General object indexing helper for resolving chains of `__index` lookups.
    pub fn index_object(&mut self, obj: Variable, key: Variable) -> Result<Variable, RuntimeError> {
        match obj {
            Variable::Table(table_idx) => self.table_get(table_idx, key),
            Variable::Userdata(userdata_idx) => {
                let metatable_idx = {
                    let ud = self.userdatas.get(userdata_idx).ok_or_else(|| {
                        RuntimeError::InternalError(format!("Invalid userdata handle {userdata_idx}"))
                    })?;
                    ud.metatable
                };

                if let Some(mt) = metatable_idx {
                    let method = {
                        let metamethods = self.tables.get(mt)
                            .ok_or_else(|| RuntimeError::InternalError(format!("Invalid metatable handle {mt}")))?
                            .metamethods.as_ref()
                            .ok_or_else(|| RuntimeError::InternalError(format!("Table {mt} was not activated with activate_metamethods()")))?;
                        
                        metamethods.get(__index)
                    };

                    match method {
                        Variable::Function(_) => {
                            self.call(method, &[obj, key])?;
                            Ok(self.return_values.first().copied().unwrap_or(Variable::Nil))
                        }
                        Variable::Nil => Ok(Variable::Nil),
                        _ => self.index_object(method, key),
                    }
                } else {
                    Err(RuntimeError::TypeError("attempted to index userdata".to_string()))
                }
            }
            _ => Err(RuntimeError::TypeError(format!(
                "attempted to index {}",
                obj.type_name()
            )))
        }
    }

    fn get_chunk(&self, closure_idx: usize) -> Result<&Chunk, RuntimeError> {
        let closure = match self.closures.get(closure_idx) {
            Some(c) => c,
            None => return Err(RuntimeError::InternalError("Invalid frame closure".to_string())),
        };
        
        match self.functions.get(closure.chunk) {
            Some(c) => Ok(c),
            None => return Err(RuntimeError::InternalError("Invalid chunk handle".to_string())),
        }
    }

    /// Used for adding new chunks to the VM.
    /// 
    /// Recursively flattens a Chunk tree into the VM's function list, 
    /// returning the index of the root chunk.
    pub fn load_chunk(&mut self, mut chunk: Chunk) -> usize {
        // If this chunk has nested child chunks, process them first
        let mut functions_idx = Vec::with_capacity(chunk.functions.len());
        
        // We drain the `functions` array so we take ownership of the child chunks
        for child in chunk.functions.drain(..) {
            // Recursively load the child and get its Slab ID
            let child_idx = self.load_chunk(child);
            functions_idx.push(child_idx);
        }
        
        // Store the idx in the chunk
        chunk.functions_idx = functions_idx;
        self.functions.insert(chunk)
    }

    pub fn new_closure(&mut self, chunk: Chunk) -> usize {
        let chunk_idx = self.load_chunk(chunk);
        self.closures.insert(Closure { upvalues: Vec::new(), chunk: chunk_idx })
    }

    fn stack(&self, co: usize) -> &Vec<Variable> {
        if co == self.current_co { &self.registers } else { &self.coroutines[co].registers }
    }
    fn stack_mut(&mut self, co: usize) -> &mut Vec<Variable> {
        if co == self.current_co { &mut self.registers } else { &mut self.coroutines[co].registers }
    }

    fn upvalue_id(&self, closure: usize, idx: u8) -> Result<usize, RuntimeError> {
        self.closures[closure].upvalues.get(idx as usize).copied()
            .ok_or_else(|| RuntimeError::InternalError(format!("invalid upvalue index {idx}")))
    }

    pub fn read_upvalue(&self, id: usize) -> Variable {
        match self.upvalues[id] {
            VMUpvalue::Open { co, slot } => self.stack(co).get(slot).copied().unwrap_or(Variable::Nil),
            VMUpvalue::Closed(v) => v,
        }
    }

    pub fn write_upvalue(&mut self, id: usize, value: Variable) {
        let uv = self.upvalues[id];
        match uv {
            VMUpvalue::Open { co, slot } => {
                let stack = self.stack_mut(co);
                if slot >= stack.len() { stack.resize(slot + 1, Variable::Nil); }
                stack[slot] = value;
            }
            VMUpvalue::Closed(_) => self.upvalues[id] = VMUpvalue::Closed(value),
        }
    }

    /// Finds or creates the open upvalue for an absolute slot in the running coroutine.
    /// `open_upvalues` is kept sorted by slot, ascending.
    fn capture_upvalue(&mut self, slot: usize) -> usize {
        let co = self.current_co;

        // `local x` with no initializer emits nothing, so the register may not exist yet.
        // Materialize it, otherwise a callee frame (base = registers.len()) lands on top of it.
        if self.registers.len() <= slot {
            self.registers.resize(slot + 1, Variable::Nil);
        }

        let mut insert_at = self.coroutines[co].open_upvalues.len();
        for (i, &id) in self.coroutines[co].open_upvalues.iter().enumerate().rev() {
            if let VMUpvalue::Open { slot: s, .. } = self.upvalues[id] {
                if s == slot { return id; } // already captured, share it
                if s < slot { break; }
                insert_at = i;
            }
        }

        let id = self.upvalues.insert(VMUpvalue::Open { co, slot });
        self.coroutines[co].open_upvalues.insert(insert_at, id);
        id
    }

    /// Closes every open upvalue of `co` at or above `from_slot`.
    pub fn close_upvalues(&mut self, co: usize, from_slot: usize) {
        while let Some(&id) = self.coroutines[co].open_upvalues.last() {
            let VMUpvalue::Open { slot, .. } = self.upvalues[id] else {
                self.coroutines[co].open_upvalues.pop();
                continue;
            };
            if slot < from_slot { break; }

            let value = self.stack(co).get(slot).copied().unwrap_or(Variable::Nil);
            self.upvalues[id] = VMUpvalue::Closed(value);
            self.coroutines[co].open_upvalues.pop();
        }
    }

    pub fn close_upvalue_at(&mut self, co: usize, slot: usize) {
        let found = self.coroutines[co].open_upvalues.iter().position(|&id| {
            matches!(self.upvalues[id], VMUpvalue::Open { slot: s, .. } if s == slot)
        });
        if let Some(i) = found {
            let id = self.coroutines[co].open_upvalues.remove(i);
            let value = self.stack(co).get(slot).copied().unwrap_or(Variable::Nil);
            self.upvalues[id] = VMUpvalue::Closed(value);
        }
    }

    fn make_closure(&mut self, parent: usize, child_no: usize, base: usize) -> Result<usize, RuntimeError> {
        let child_chunk = self.get_chunk(parent)?
            .functions_idx.get(child_no).copied()
            .ok_or_else(|| RuntimeError::InternalError(format!("invalid function index {child_no}")))?;

        let descs = self.functions[child_chunk].upvalues.clone();
        let mut upvalues = Vec::with_capacity(descs.len());

        for desc in descs {
            let id = if desc.direct {
                // A local of the function running right now
                self.capture_upvalue(base + desc.pos as usize)
            } else {
                // One of the running closure's own upvalues
                self.upvalue_id(parent, desc.pos)?
            };
            upvalues.push(id);
        }

        Ok(self.closures.insert(Closure { upvalues, chunk: child_chunk }))
    }

}