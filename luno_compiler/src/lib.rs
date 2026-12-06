mod ast;
mod compiler;
mod parser;
mod token;

use core::f64;
use std::fs;
use std::path::Path;

use runtime::bytecode::Chunk;
pub use runtime::rust_functions;
use runtime::span::Source;
pub use runtime::vm::{self, *};
pub use runtime::errors::{self, *};

use compiler::Compiler;
use parser::parse_code;
use runtime::{Runtime, standard_lib};

pub struct Lua;

// test function
pub fn callback_test(vm: &mut vm::VM) -> Result<(), runtime::errors::RuntimeError> {
    let fn_var = vm.call_stack.first().copied().unwrap_or(Variable::Nil);

    for i in 1..=10 {
        vm.call(fn_var, &[Variable::Float(i as f64)])?;
    }

    Ok(())
}

fn loadfile(vm: &mut VM) -> Result<(), RuntimeError> {
    // println!("[DEBUG] loadfile executing. Call stack size: {}", vm.call_stack.len());
    let directory = vm.get_string_idx(0)?;
    
    let path = Path::new(&vm.strings[directory]);
    let source = match fs::read_to_string(&path) {
        Ok(content) => content,
        Err(err) => {
            return Err(RuntimeError::InternalError(format!("Failed to read {}: {err}", path.display())))
        }
    };

    let chunk = match Lua::compile(&source, path.to_str().unwrap()) {
        Ok(ctx) => ctx,
        Err(err) => {
            return Err(RuntimeError::InternalError(format!("Failed to compile {}: {err}", path.display())))
        }
    };

    let func = vm.new_closure(chunk);
    vm.return_values = vec![Variable::Function(func)];

    Ok(())
}

impl Lua {
    pub fn add_library(runtime: &mut Runtime) {
        // Print stuff
        runtime.vm.set_global_function("print", standard_lib::vm_print);

        // Assert stuff
        runtime.vm.set_global_function("assert", standard_lib::assert);
        runtime.vm.set_global_function("error", standard_lib::error);
        
        runtime.vm.set_global_function("pcall", standard_lib::vm_pcall);

        runtime.vm.set_global_function("loadfile", loadfile);

        runtime.vm.set_global_function("setmetatable", standard_lib::vm_setmetatable);

        runtime.vm.set_global("_VERSION", "Luno");
        
        // Math lib
        {
            let mut math = Table::new();
    
            let abs_function = runtime.vm.new_function(standard_lib::vm_math_abs);
            math.set_field(&mut runtime.vm, "abs", abs_function);
    
            let acos_function = runtime.vm.new_function(standard_lib::vm_math_acos);
            math.set_field(&mut runtime.vm, "acos", acos_function);
    
            let asin_function = runtime.vm.new_function(standard_lib::vm_math_asin);
            math.set_field(&mut runtime.vm, "asin", asin_function);
    
            let atan_function = runtime.vm.new_function(standard_lib::vm_math_atan);
            math.set_field(&mut runtime.vm, "atan", atan_function);
    
            let atan2_function = runtime.vm.new_function(standard_lib::vm_math_atan2);
            math.set_field(&mut runtime.vm, "atan2", atan2_function);
    
            let ceil_function = runtime.vm.new_function(standard_lib::vm_math_ceil);
            math.set_field(&mut runtime.vm, "ceil", ceil_function);

            let cos_function = runtime.vm.new_function(standard_lib::vm_math_cos);
            math.set_field(&mut runtime.vm, "cos", cos_function);

            let cosh_function = runtime.vm.new_function(standard_lib::vm_math_cosh);
            math.set_field(&mut runtime.vm, "cosh", cosh_function);

            let cosh_function = runtime.vm.new_function(standard_lib::vm_math_cosh);
            math.set_field(&mut runtime.vm, "cosh", cosh_function);

            let deg_function = runtime.vm.new_function(standard_lib::vm_math_deg);
            math.set_field(&mut runtime.vm, "deg", deg_function);
    
            let exp_function = runtime.vm.new_function(standard_lib::vm_math_exp);
            math.set_field(&mut runtime.vm, "exp", exp_function);
    
            let floor_function = runtime.vm.new_function(standard_lib::vm_math_floor);
            math.set_field(&mut runtime.vm, "floor", floor_function);
    
            let fmod_function = runtime.vm.new_function(standard_lib::vm_math_fmod);
            math.set_field(&mut runtime.vm, "fmod", fmod_function);
    
            let frexp_function = runtime.vm.new_function(standard_lib::vm_math_frexp);
            math.set_field(&mut runtime.vm, "frexp", frexp_function);

            math.set_field(&mut runtime.vm, "huge", Variable::Float(f64::INFINITY));

            let ldexp_function = runtime.vm.new_function(standard_lib::vm_math_ldexp);
            math.set_field(&mut runtime.vm, "ldexp", ldexp_function);

            let log_function = runtime.vm.new_function(standard_lib::vm_math_log);
            math.set_field(&mut runtime.vm, "log", log_function);

            let log10_function = runtime.vm.new_function(standard_lib::vm_math_log10);
            math.set_field(&mut runtime.vm, "log10", log10_function);

            let max_function = runtime.vm.new_function(standard_lib::vm_math_max);
            math.set_field(&mut runtime.vm, "max", max_function);

            let min_function = runtime.vm.new_function(standard_lib::vm_math_min);
            math.set_field(&mut runtime.vm, "min", min_function);

            let modf_function = runtime.vm.new_function(standard_lib::vm_math_modf);
            math.set_field(&mut runtime.vm, "modf", modf_function);
            
            math.set_field(&mut runtime.vm, "pi", Variable::Float(f64::consts::PI));
            
            let pow_function = runtime.vm.new_function(standard_lib::vm_math_pow);
            math.set_field(&mut runtime.vm, "pow", pow_function);
            
            let rad_function = runtime.vm.new_function(standard_lib::vm_math_rad);
            math.set_field(&mut runtime.vm, "rad", rad_function);
            
            let random_function = runtime.vm.new_function(standard_lib::vm_math_random);
            math.set_field(&mut runtime.vm, "random", random_function);
            
            let randomseed_function = runtime.vm.new_function(standard_lib::vm_math_randomseed);
            math.set_field(&mut runtime.vm, "randomseed", randomseed_function);

            let sin_function = runtime.vm.new_function(standard_lib::vm_math_sin);
            math.set_field(&mut runtime.vm, "sin", sin_function);

            let sinh_function = runtime.vm.new_function(standard_lib::vm_math_sinh);
            math.set_field(&mut runtime.vm, "sinh", sinh_function);

            let sqrt_function = runtime.vm.new_function(standard_lib::vm_math_sqrt);
            math.set_field(&mut runtime.vm, "sqrt", sqrt_function);

            let tan_function = runtime.vm.new_function(standard_lib::vm_math_tan);
            math.set_field(&mut runtime.vm, "tan", tan_function);

            let tanh_function = runtime.vm.new_function(standard_lib::vm_math_tanh);
            math.set_field(&mut runtime.vm, "tanh", tanh_function);

            runtime.vm.set_global("math", math);
        }

        // Coroutines
        {
            let mut coroutine = Table::new();
    
            // .create()
            let create_function = runtime.vm.new_function(standard_lib::vm_co_create);
            coroutine.set_field(&mut runtime.vm, "create", create_function);
            
            // .resume()
            let resume_function = runtime.vm.new_function(standard_lib::vm_co_resume);
            coroutine.set_field(&mut runtime.vm, "resume", resume_function);
            
            // .yield()
            let yield_function = runtime.vm.new_function(standard_lib::vm_co_yield);
            coroutine.set_field(&mut runtime.vm, "yield", yield_function);
    
            runtime.vm.set_global("coroutine", coroutine);
        }

        // test function
        runtime.vm.set_global_function("for10", callback_test);
    }

    pub fn compile(
        source: &str,
        name: &str,
    ) -> Result<Chunk, CompileError> {
        let program = parse_code(source);

        let mut compiler = Compiler::new();

        Ok(compiler.compile(program, Source::new(name, source))?)
    }

    pub fn new() -> Runtime {
        let mut runtime = Runtime::new();
        Lua::add_library(&mut runtime);

        runtime
    }
}