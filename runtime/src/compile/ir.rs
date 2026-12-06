use crate::span::Span;

#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub struct JumpLabel(pub usize);

#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub struct VirtualVar(pub usize);

#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub struct FunctionId(pub usize);

/// An expanded representation of upvalues
#[derive(Debug, Default, Clone)]
pub struct CUpvalue {
    pub pos: usize,
    pub direct: bool,
    pub name: String
}

#[derive(Debug, Clone)]
pub enum Operator {
    // Arithmetic
    Add,
    Sub,
    Mul,
    Div,
    Pow,

    // String / Array
    Concat,

    // Comparisons
    Eq, // ==
    Ne, // !=
    Lt, // <
    Le, // <=
    Gt, // >
    Ge, // >=
}

#[derive(Debug, Clone)]
pub enum IrInstruction {
    // Load
    LoadString { dest: VirtualVar, value: String },
    LoadFloat { dest: VirtualVar, value: f64 },
    LoadBool { dest: VirtualVar, value: bool },
    LoadFunction { dest: VirtualVar, function: Vec<IrInstruction>, spans: Vec<Span>, upvalues: Vec<CUpvalue>, num_params: usize },
    LoadNil(VirtualVar),
    
    // Branching
    SkipIf(VirtualVar, bool),
    JumpIfFalse { dest: JumpLabel, src: VirtualVar },
    JumpIfTrue { dest: JumpLabel, src: VirtualVar },
    Jump(JumpLabel),
    Label(JumpLabel),
    
    // Functions
    Call { callee: VirtualVar, args: Vec<VirtualVar>, multret: bool },
    GetReturn { dest: VirtualVar, index: usize },
    Return { values: Vec<VirtualVar>, multret: bool },
    /// Low level version of `Return`
    Ret { start: u8, offset: u8, multret: bool },
    
    // Globals
    GetGlobal { dest: VirtualVar, name: String },
    SetGlobal { src: VirtualVar, name: String },

    // Upvalues
    GetUpvalue { dest: VirtualVar, upvalue: usize },
    SetUpvalue { src: VirtualVar, upvalue: usize },
    CloseUpvalue(VirtualVar),
    
    // Objects
    GetField { dest: VirtualVar, object: VirtualVar, index: VirtualVar },
    SetField { object: VirtualVar, index: VirtualVar, src: VirtualVar },
    Array {dest: VirtualVar, values: Vec<VirtualVar> },
    Table {dest: VirtualVar, values: Vec<VirtualVar> },
    NewArray(VirtualVar),
    NewTable(VirtualVar),
    AppendArray { dest: VirtualVar, src: VirtualVar },
    Length { dest: VirtualVar, src: VirtualVar },
    
    // Misc
    Binary { dest: VirtualVar, left: VirtualVar, right: VirtualVar, op: Operator },
    Copy { dest: VirtualVar, src: VirtualVar },
    Free(VirtualVar),
    Noop,
}

/// How the register is being used
pub enum RegAccess {
    /// The register is being written to
    Def,
    /// The register is being read from
    Use,
}

impl IrInstruction {
    /// Loop through each register in an instruction
    pub fn visit_registers_mut<F>(&mut self, mut f: F)
    where
        F: FnMut(&mut VirtualVar, RegAccess),
    {
        use RegAccess::*;
        match self {
            Self::Binary { dest, left, right, .. } => {
                f(dest, Def);
                f(left, Use);
                f(right, Use);
            }
            Self::SetField { object, index, src } => {
                f(object, Use);
                f(index, Use);
                f(src, Use);
            }
            Self::Copy { dest, src } => {
                f(dest, Def);
                f(src, Use);
            }
            Self::Array { dest, values } => {
                f(dest, Def);
                for val in values {
                    f(val, Use);
                }
            },
            Self::Table { dest, values } => {
                f(dest, Def);
                for val in values {
                    f(val, Use);
                }
            },
            Self::Call { callee, args, multret: _ } => {
                f(callee, Use); // BUGFIX: Callee is used, not defined
                for arg in args {
                    f(arg, Use);
                }
            }
            Self::Return{ values, multret: _  } => {
                for value in values {
                    f(value, Use);
                }
            }
            Self::Free(reg) => f(reg, Use),
            Self::GetField { dest, object, index } => {
                f(dest, Def);
                f(object, Use);
                f(index, Use);
            }
            Self::GetGlobal { dest, name: _ } => f(dest, Def),
            Self::GetReturn { dest, index: _ } => f(dest, Def),
            Self::JumpIfFalse { dest: _, src } => f(src, Use),
            Self::JumpIfTrue { dest: _, src } => f(src, Use),
            Self::LoadBool { dest, value: _ } => f(dest, Def),
            Self::LoadFloat { dest, value: _ } => f(dest, Def),
            Self::LoadFunction { dest, upvalues, .. } => {
                f(dest, Def);
                // direct captures name a register of this function, so they are register uses
                for uv in upvalues.iter_mut().filter(|u| u.direct) {
                    let mut var = VirtualVar(uv.pos);
                    f(&mut var, Use);
                    uv.pos = var.0; // written back, so the remap rewrites the descriptor
                }
            }
            Self::LoadNil(dest) => f(dest, Def),
            Self::LoadString { dest, value: _ } => f(dest, Def),
            Self::SetGlobal { src, name: _ } => f(src, Use),
            Self::SkipIf(src, val) => f(src, Use),
            Self::Label(_) => {},
            Self::AppendArray { dest, src } => {
                f(dest, Use); // BUGFIX: Target object is modified through its pointer, treating this solely as a `Use` in liveness
                f(src, Use);
            }
            Self::NewArray(dest) => f(dest, Def),
            Self::NewTable(dest) => f(dest, Def),
            Self::Noop => {},
            Self::Jump(_) => {},
            Self::CloseUpvalue(var) => f(var, Use),
            Self::Ret { start, offset, multret: _  } => {
                for reg in *start..*start+*offset { // BUGFIX: Correct loop bounds (.. excludes offset, ..= included an unmapped ghost register)
                    f(&mut VirtualVar(reg as usize), Use);
                }
            }
            Self::Length { dest, src } => {
                f(dest, Def);
                f(src, Use);
            }
            Self::GetUpvalue { dest, upvalue: _ } => f(dest, Def),
            Self::SetUpvalue { src, upvalue: _ } => f(src, Use),
        }
    }
}

impl IrInstruction {
    /// Gets the destination register for instructions that are safe to modify or eliminate (eg. dont trigger metamethods)
    pub fn get_pure_dest_mut(&mut self) -> Option<&mut VirtualVar> {
        match self {
            Self::LoadString { dest, .. } |
            Self::LoadFloat { dest, .. } |
            Self::LoadBool { dest, .. } |
            Self::LoadNil(dest) |
            Self::LoadFunction { dest, .. } |
            Self::Copy { dest, .. } |
            Self::Length { dest, .. } |
            Self::NewArray(dest) |
            Self::NewTable(dest) |
            Self::Array { dest, .. } |
            Self::Table { dest, .. } |
            Self::GetReturn { dest, .. } => Some(dest),
            _ => None,
        }
    }
}