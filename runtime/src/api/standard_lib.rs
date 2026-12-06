use core::f64;

use crate::{vm::{self, *}, *};

/// Turns a VM variable into a string
pub fn var_tostring(vm: &crate::VM, var: &vm::Variable) -> String {
    match var {
        Variable::Float(f) => format!("{f}"),
        Variable::Boolean(b) => format!("{b}"),
        Variable::String(s) => vm.strings[*s].to_string(),
        Variable::Function(func) => format!("function: {:p}", &vm.functions[*func]),
        Variable::Array(arr) => format!("array: {:p}", &vm.arrays[*arr]),
        Variable::Table(tb) => format!("table: {:p}", &vm.tables[*tb]),
        Variable::Coroutine(tb) => format!("thread: {:p}", &vm.coroutines[*tb]),
        Variable::Userdata(tb) => format!("userdata: {:p}", &vm.userdatas[*tb]),
        Variable::Nil => "nil".to_string(), // truly some crazy stuff
    }
}

/// Turns every input VM variable into a string and prints it to the console with a `\t` in between
pub fn vm_print(vm: &mut crate::VM) -> Result<(), RuntimeError> {
    let mut output = String::new();

    for (i, var) in vm.call_stack.iter().enumerate() {
        if i > 0 {
            output += "\t"; 
        }

        output += &var_tostring(vm, var);
    }

    #[cfg(not(target_arch = "wasm32"))]
    println!("{}", output);

    #[cfg(target_arch = "wasm32")]
    log::info!("{}", output);
    Ok(())
}

pub fn vm_setmetatable(vm: &mut VM) -> Result<(), RuntimeError> {
    let tb_idx = vm.get_table_idx(0)?;
    let mt_idx = vm.get_table_idx(1)?; // metatable
    
    vm.tables[mt_idx].activate_metamethods();
    vm.tables[tb_idx].metatable = Some(mt_idx);
    
    // Return the table
    vm.return_values = vec![Variable::Table(tb_idx)];
    Ok(())
}

// region:coroutines

/// Create a new coroutine with a function as input
pub fn vm_co_create(vm: &mut VM) -> Result<(), RuntimeError> {
    let closure_idx = vm.get_function_idx(0)?;
    
    let mut co = Coroutine {
        registers: Vec::new(),
        frames: Vec::new(),
        state: CoroutineState::Suspended,
        caller: None,
        open_upvalues: Vec::new(),
    };
    
    co.frames.push(CallFrame {
        closure_idx,
        ip: 0,
        register_base: 0,
        from_rust: true,
    });
    
    let co_idx = vm.coroutines.insert(co);
    vm.return_values = vec![Variable::Coroutine(co_idx)];
    Ok(())
}

/// Resumes the inputted coroutine synchronously (blocking)
pub fn vm_co_resume(vm: &mut VM) -> Result<(), RuntimeError> {
    let co_idx = vm.get_coroutine_idx(0)?;

    let co = match vm.coroutines.get_mut(co_idx) {
        Some(c) => c,
        None => return Err(RuntimeError::InternalError(format!("Invalid coroutine handle {co_idx}"))),
    };

    if co.state == CoroutineState::Dead {
        let err_str = vm.intern_string("cannot resume dead coroutine");
        vm.return_values = vec![Variable::Boolean(false), Variable::String(err_str)];
        return Ok(());
    }

    co.caller = Some(vm.current_co);
    co.state = CoroutineState::Running;

    let args = vm.call_stack[1..].to_vec();
    let is_started = !(co.frames.len() == 1 && co.frames[0].ip == 0);
    if !is_started {
        co.registers.extend(args);
    } else {
        vm.return_values = args;
    }

    let caller_co = vm.current_co;
    vm.swap_context(co_idx);

    let prev_depth = vm.native_depth;
    vm.native_depth = 0;

    // Synchronously run the coroutine!
    let res = vm.run();

    vm.native_depth = prev_depth;

    // Swap context back to caller immediately
    vm.swap_context(caller_co);

    // If the entire VM yielded to your host engine (vm.yielded == true), bubble exit to Rust
    if vm.yielded {
        return Ok(());
    }

    match res {
        Ok(()) => {
            // If all frames were popped, the coroutine finished
            if vm.coroutines[co_idx].frames.is_empty() {
                vm.coroutines[co_idx].state = CoroutineState::Dead;
            }
            // Prepend true for success
            let mut rets = vec![Variable::Boolean(true)];
            rets.extend_from_slice(&vm.return_values);
            vm.return_values = rets;
            Ok(())
        }
        Err(e) => {
            // Coroutine error: mark dead and return false, err
            vm.coroutines[co_idx].state = CoroutineState::Dead;
            vm.coroutines[co_idx].frames.clear();
            let err_str = vm.intern_string(&e.to_string());
            vm.return_values = vec![Variable::Boolean(false), Variable::String(err_str)];
            Ok(())
        }
    }
}

/// Yield the inputted coroutine
pub fn vm_co_yield(vm: &mut VM) -> Result<(), RuntimeError> {
    if vm.current_co == 0 {
        return Err(RuntimeError::ThreadError("attempt to yield from outside a coroutine".into()));
    }

    if vm.native_depth > 1 {
        return Err(RuntimeError::ThreadError(
            "attempt to yield across a metamethod/native call boundary".to_string()
        ));
    }

    vm.coroutines[vm.current_co].state = CoroutineState::Suspended;
    vm.return_values = vm.call_stack.clone();
    
    // Signal run() to exit back to vm_co_resume
    vm.co_yielded = true;
    Ok(())
}

// dont work, i think i might have to resort to bytecode?
// pub fn vm_co_wrap(vm: &mut VM) -> Result<(), RuntimeError> {
//     vm_co_create(vm)?;
//     let co = vm.return_values[0];

//     let wrap = |vm: &mut VM| -> Result<(), RuntimeError> {
//         vm.call_stack.insert(0, co);
//         vm_co_resume(vm)?;
//         Ok(())
//     };

//     vm.return_values = vec![vm.new_function(wrap)];

//     Ok(())
// }

// endregion:coroutines

pub fn vm_pcall(vm: &mut VM) -> Result<(), RuntimeError> {
    if vm.call_stack.is_empty() {
        return Err(RuntimeError::TypeError("bad argument #1 to 'pcall' (value expected)".into()));
    }

    let func = vm.call_stack[0];
    let args = vm.call_stack[1..].to_vec();

    let prev_frames = vm.frames.len();
    let prev_regs = vm.registers.len();

    let res = vm.call(func, &args);

    if vm.yielded {
        return Ok(());
    }

    match res {
        Ok(()) => {
            let mut rets = vec![Variable::Boolean(true)];
            rets.extend_from_slice(&vm.return_values);
            vm.return_values = rets;
            Ok(())
        }
        Err(e) => {
            let msg = match &vm.error_location {
                Some(loc) => format!("{}:{}: {}", loc.source.name, loc.line_col().0, e),
                None => e.to_string(),
            };
            vm.error_location = None;

            // Anything the failed call captured must be closed before its registers go away
            let co = vm.current_co;
            vm.close_upvalues(co, prev_regs);

            vm.frames.truncate(prev_frames);
            vm.registers.truncate(prev_regs);

            let err_str = vm.intern_string(&msg);
            vm.return_values = vec![Variable::Boolean(false), Variable::String(err_str)];
            Ok(())
        }
    }
}

// region:coroutines

pub fn vm_math_abs(vm: &mut VM) -> Result<(), RuntimeError> {
    let x = vm.get_f64(0)?;
    vm.return_values = vec![Variable::Float(x.abs())];
    Ok(())
}

pub fn vm_math_acos(vm: &mut VM) -> Result<(), RuntimeError> {
    let x = vm.get_f64(0)?;
    vm.return_values = vec![Variable::Float(x.acos())];
    Ok(())
}

pub fn vm_math_asin(vm: &mut VM) -> Result<(), RuntimeError> {
    let x = vm.get_f64(0)?;
    vm.return_values = vec![Variable::Float(x.asin())];
    Ok(())
}

pub fn vm_math_atan(vm: &mut VM) -> Result<(), RuntimeError> {
    let x = vm.get_f64(0)?;
    vm.return_values = vec![Variable::Float(x.atan())];
    Ok(())
}

pub fn vm_math_atan2(vm: &mut VM) -> Result<(), RuntimeError> {
    let y = vm.get_f64(0)?;
    let x = vm.get_f64(1)?;
    vm.return_values = vec![Variable::Float(y.atan2(x))];
    Ok(())
}

pub fn vm_math_ceil(vm: &mut VM) -> Result<(), RuntimeError> {
    let x = vm.get_f64(0)?;
    vm.return_values = vec![Variable::Float(x.ceil())];
    Ok(())
}

pub fn vm_math_cos(vm: &mut VM) -> Result<(), RuntimeError> {
    let x = vm.get_f64(0)?;
    vm.return_values = vec![Variable::Float(x.cos())];
    Ok(())
}

pub fn vm_math_cosh(vm: &mut VM) -> Result<(), RuntimeError> {
    let x = vm.get_f64(0)?;
    vm.return_values = vec![Variable::Float(x.cosh())];
    Ok(())
}

pub fn vm_math_deg(vm: &mut VM) -> Result<(), RuntimeError> {
    let x = vm.get_f64(0)?;
    vm.return_values = vec![Variable::Float(x.to_degrees())];
    Ok(())
}

pub fn vm_math_exp(vm: &mut VM) -> Result<(), RuntimeError> {
    let x = vm.get_f64(0)?;
    vm.return_values = vec![Variable::Float(x.exp())];
    Ok(())
}

pub fn vm_math_floor(vm: &mut VM) -> Result<(), RuntimeError> {
    let x = vm.get_f64(0)?;
    vm.return_values = vec![Variable::Float(x.floor())];
    Ok(())
}

pub fn vm_math_fmod(vm: &mut VM) -> Result<(), RuntimeError> {
    let x = vm.get_f64(0)?;
    let y = vm.get_f64(1)?;
    vm.return_values = vec![Variable::Float(x % y)];
    Ok(())
}

fn frexp(x: f64) -> (f64, i32) {
    if !x.is_finite() || x == 0.0 {
        return (x, 0);
    }

    let bits = x.to_bits();
    let mut exp = ((bits >> 52) & 0x7FF) as i32;
    let mut mantissa_bits = bits & 0x000F_FFFF_FFFF_FFFF;

    // Handle subnormal numbers (exponent bits are all 0)
    if exp == 0 {
        // Normalize the subnormal by scaling it up
        let x_scaled = x * 9007199254740992.0; // 2^53
        let bits_scaled = x_scaled.to_bits();
        exp = (((bits_scaled >> 52) & 0x7FF) as i32) - 53;
        mantissa_bits = bits_scaled & 0x000F_FFFF_FFFF_FFFF;
    }

    // Set exponent to 1022 (which represents an unbiased exponent of -1, so the value is in [0.5, 1.0))
    let out_bits = (bits & 0x8000_0000_0000_0000) | (1022 << 52) | mantissa_bits;
    
    (f64::from_bits(out_bits), exp - 1022)
}

pub fn vm_math_frexp(vm: &mut VM) -> Result<(), RuntimeError> {
    let x = vm.get_f64(0)?;
    let (var1, var2) = frexp(x);
    vm.return_values = vec![Variable::Float(var1), Variable::Float(var2 as f64)];
    Ok(())
}

pub fn vm_math_ldexp(vm: &mut VM) -> Result<(), RuntimeError> {
    let m = vm.get_f64(0)?;
    let e = vm.get_f64(1)?;
    vm.return_values = vec![Variable::Float(m * 2.0_f64.powi(e as i32))];
    Ok(())
}

pub fn vm_math_log(vm: &mut VM) -> Result<(), RuntimeError> {
    let x = vm.get_f64(0)?;
    let base = vm.get_f64(1).unwrap_or(f64::consts::E);
    vm.return_values = vec![Variable::Float(x.log(base))];
    Ok(())
}

pub fn vm_math_log10(vm: &mut VM) -> Result<(), RuntimeError> {
    let x = vm.get_f64(0)?;
    vm.return_values = vec![Variable::Float(x.log10())];
    Ok(())
}

pub fn vm_math_max(vm: &mut VM) -> Result<(), RuntimeError> {
    let x = vm.get_f64(0)?;
    let mut highest = x;
    for i in 1..vm.call_stack.len() {
        let new = vm.get_f64(i)?;
        if new > highest {
            highest = new;
        }
    }

    vm.return_values = vec![Variable::Float(highest)];
    Ok(())
}

pub fn vm_math_min(vm: &mut VM) -> Result<(), RuntimeError> {
    let x = vm.get_f64(0)?;
    let mut lowest = x;
    for i in 1..vm.call_stack.len() {
        let new = vm.get_f64(i)?;
        if new < lowest {
            lowest = new;
        }
    }

    vm.return_values = vec![Variable::Float(lowest)];
    Ok(())
}

pub fn vm_math_modf(vm: &mut VM) -> Result<(), RuntimeError> {
    let x = vm.get_f64(0)?;
    vm.return_values = vec![Variable::Float(x.trunc()), Variable::Float(x.fract())];
    Ok(())
}

pub fn vm_math_pow(vm: &mut VM) -> Result<(), RuntimeError> {
    let x = vm.get_f64(0)?;
    let y = vm.get_f64(1)?;
    vm.return_values = vec![Variable::Float(x.powf(y))];
    Ok(())
}

pub fn vm_math_rad(vm: &mut VM) -> Result<(), RuntimeError> {
    let x = vm.get_f64(0)?;
    vm.return_values = vec![Variable::Float(x.to_radians())];
    Ok(())
}

// TODO: make good and not slop
pub fn vm_math_random(vm: &mut VM) -> Result<(), RuntimeError> {
    // Note: It is best to check the actual argument count rather than checking for Nil,
    // because in Lua: math.random() != math.random(nil).
    let arg0 = vm.get_any(0);
    let arg1 = vm.get_any(1);

    match (arg0, arg1) {
        // math.random() -> [0.0, 1.0)
        (Variable::Nil, Variable::Nil) => {
            vm.return_values = vec![Variable::Float(fastrand::f64())];
        }

        // math.random(upper) -> [1, upper]
        (val, Variable::Nil) => {
            let u = vm.get_f64(0)? as i64;
            if u < 1 {
                return Err(RuntimeError::TypeError("bad argument #1 to 'random' (interval is empty)".to_string()));
            }

            // Uniform integer generation using floor
            let r = fastrand::f64();
            let res = (r * (u as f64)).floor() as i64 + 1;
            vm.return_values = vec![Variable::Float(res as f64)];
        }

        // math.random(lower, upper) -> [lower, upper]
        _ => {
            let l = vm.get_f64(0)? as i64;
            let u = vm.get_f64(1)? as i64;
            if l > u {
                return Err(RuntimeError::TypeError("bad argument #2 to 'random' (interval is empty)".to_string()));
            }

            let r = fastrand::f64();
            let span = (u - l).wrapping_add(1) as f64;
            let res = (r * span).floor() as i64 + l;
            vm.return_values = vec![Variable::Float(res as f64)];
        }
    }

    Ok(())
}

pub fn vm_math_randomseed(vm: &mut VM) -> Result<(), RuntimeError> {
    let x = vm.get_f64(0)?;
    fastrand::seed(x as u64);
    Ok(())
}

pub fn vm_math_sin(vm: &mut VM) -> Result<(), RuntimeError> {
    let x = vm.get_f64(0)?;
    vm.return_values = vec![Variable::Float(x.sin())];
    Ok(())
}

pub fn vm_math_sinh(vm: &mut VM) -> Result<(), RuntimeError> {
    let x = vm.get_f64(0)?;
    vm.return_values = vec![Variable::Float(x.sinh())];
    Ok(())
}

pub fn vm_math_sqrt(vm: &mut VM) -> Result<(), RuntimeError> {
    let x = vm.get_f64(0)?;
    vm.return_values = vec![Variable::Float(x.sqrt())];
    Ok(())
}

pub fn vm_math_tan(vm: &mut VM) -> Result<(), RuntimeError> {
    let x = vm.get_f64(0)?;
    vm.return_values = vec![Variable::Float(x.tan())];
    Ok(())
}

pub fn vm_math_tanh(vm: &mut VM) -> Result<(), RuntimeError> {
    let x = vm.get_f64(0)?;
    vm.return_values = vec![Variable::Float(x.tanh())];
    Ok(())
}

// endregion:coroutines

pub fn assert(vm: &mut VM) -> Result<(), RuntimeError> {
    let var = vm.get_any(0);
    let err_id = vm.get_string_idx(1);

    let err = match err_id {
        Ok(id) => vm.strings[id].to_string(),
        Err(error) => {
            match vm.get_any(1) {
                Variable::Nil => "assertion failed!".to_string(),
                _ => return Err(error)
            }
        }
    };
    
    if !var.is_truthy() {
        return Err(RuntimeError::AssertionError(err))
    }

    vm.return_values = vec![var];

    Ok(())
}

pub fn error(vm: &mut VM) -> Result<(), RuntimeError> {
    let err_id = vm.get_string_idx(0)?;
    let err = &vm.strings[err_id];

    let depth = vm.get_i64(1).unwrap_or(1);

    if depth > 0 && !vm.frames.is_empty() {
        let max_idx = (vm.frames.len() - 1) as i64;
        let frame_index = ((vm.frames.len() as i64) - depth).clamp(0, max_idx) as usize;

        let frame = vm.frames[frame_index];
        vm.error_location = vm.location_at(frame.closure_idx, frame.ip.saturating_sub(1));
    }

    Err(RuntimeError::Error(err.to_string()))
}