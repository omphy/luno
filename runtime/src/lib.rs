// theres this weird multi language compile bullshit from a very very very old version of the compiler that needs to get removed

// Compiler
pub mod compile {
    pub mod bytecode;
    pub mod ir;
    pub mod ir_generator;
}
pub use compile::{bytecode, ir, ir_generator};

// Rust api
pub mod api {
    pub mod globals;
    pub mod rust_functions;
    pub mod standard_lib;
}
pub use api::{globals, rust_functions, standard_lib};

// VM
pub mod vm {
    pub mod utils;
    pub mod vm;
    
    pub use self::vm::*;
}
pub use vm::utils;

// JIT compiler
#[cfg(all(not(target_arch = "wasm32"), target_pointer_width = "64", feature = "jit"))] 
pub mod jit {
    pub mod jit;
    pub mod helper;
    pub mod memory;
    
    pub use self::jit::*;
}
#[cfg(all(not(target_arch = "wasm32"), target_pointer_width = "64", feature = "jit"))] 
pub use jit::{helper, memory};

// Error handling
pub mod errors;
pub mod span;

// paste
pub use paste;

//////////////////////////////////////////////////////////////////////////////

use bytecode::Chunk;
use vm::VM;

use crate::errors::RuntimeError;

/// The main runtime of all the languages.
pub struct Runtime {
    pub vm: VM,
}

impl Runtime {
    pub fn new() -> Self {
        Self {
            vm: VM::new(),
        }
    }

    /// For building, if changing at runtime use `set_jit` instead
    #[cfg(all(not(target_arch = "wasm32"), target_pointer_width = "64", feature = "jit"))] 
    pub fn enable_jit(mut self, enabled: bool) -> Self {
        self.vm.jit_enabled = enabled;
        self
    }

    /// Just-in-time compilation is not supported on your architecture.
    #[cfg(any(target_arch = "wasm32", not(target_pointer_width = "64")))]
    #[deprecated(note = "JIT compilation is not supported on web or 32-bit architectures.")]
    pub fn enable_jit(self, enabled: bool) -> Self {
        if enabled {
            eprintln!("JIT is not supported on this architecture. Falling back to the interpreter.");
        }
        self
    }

    /// Just-in-time compilation is disabled. Enable the `jit` feature to use it.
    #[cfg(all(not(target_arch = "wasm32"), target_pointer_width = "64", not(feature = "jit")))]
    #[deprecated(note = "The 'jit' feature is disabled. Enable it in your Cargo.toml to use JIT compilation.")]
    pub fn enable_jit(self, enabled: bool) -> Self {
        if enabled {
            eprintln!("The 'jit' feature is disabled. Falling back to the interpreter.");
        }
        self
    }
    
    /// For changing JIT at runtime, if toggling when building use `enable_jit` instead
    #[cfg(all(not(target_arch = "wasm32"), target_pointer_width = "64", feature = "jit"))] 
    pub fn set_jit(&mut self, enabled: bool) {
        self.vm.jit_enabled = enabled;
    }

    /// Just-in-time compilation is not supported on your architecture.
    #[cfg(any(target_arch = "wasm32", not(target_pointer_width = "64")))]
    #[deprecated(note = "JIT compilation is not supported on web or 32-bit architectures.")]
    pub fn set_jit(&mut self, enabled: bool) {
        if enabled {
            eprintln!("JIT is not supported on this architecture. Falling back to the interpreter.");
        }
    }

    /// Just-in-time compilation is disabled. Enable the `jit` feature to use it.
    #[cfg(all(not(target_arch = "wasm32"), target_pointer_width = "64", not(feature = "jit")))]
    #[deprecated(note = "The 'jit' feature is disabled. Enable it in your Cargo.toml to use JIT compilation.")]
    pub fn set_jit(&mut self, enabled: bool) {
        if enabled {
            eprintln!("The 'jit' feature is disabled. Falling back to the interpreter.");
        }
    }

    /// Executes bytecode
    pub fn execute(&mut self, chunk: Chunk) -> Result<(), RuntimeError> {
        self.vm.execute(chunk)
    }
}

impl Default for Runtime {
    fn default() -> Self {
        Self::new()
    }
}
