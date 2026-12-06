use std::time::{Duration, Instant};
use std::{fs, path::Path};
use luno_compiler::Lua;

fn test() {
    let folder_path = Path::new(".\\test\\tests");

    let mut lua_files = Vec::new();

    let entries = fs::read_dir(folder_path).expect("Failed to read directory");
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file() && path.extension().and_then(|ext| ext.to_str()) == Some("lua") {
            lua_files.push(path);
        }
    }

    let mut success = 0;

    lua_files.sort();

    let len = lua_files.len();
    println!("testing {len} files");

    for path in lua_files {
        println!("{}", path.display());

        let source = match fs::read_to_string(&path) {
            Ok(content) => content,
            Err(err) => {
                eprintln!("Failed to read {}: {err}", path.display());
                continue;
            }
        };
        let mut lua = Lua::new();

        let context = match Lua::compile(&source, path.to_str().unwrap()) {
            Ok(ctx) => ctx,
            Err(err) => {
                eprintln!("Failed to compile {}: {err}", path.display());
                continue;
            }
        };
        
        if let Err(err) = lua.execute(context) {
            eprintln!("{}", lua.vm.format_error(&err));
        } else {
            success += 1;
        }
    }

    println!("{success}/{len} passed")
}

fn main() {
    // test();

    let mut lua = Lua::new();
    let source = include_str!("./test.lua");

    let context = Lua::compile(source, "main").expect("failed to compile script");
    // context.chunk.disassemble("MainChunk");

    println!("\nRUNTIME OUTPUT");
    let runs = 1;
    let mut total_duration = Duration::ZERO;

    for _ in 0..runs {
        let cln = context.clone();

        let start_time = Instant::now();
        if let Err(err) = lua.execute(cln) {
            eprintln!("{}", lua.vm.format_error(&err));
            // eprintln!("{err}");
        }
        total_duration += start_time.elapsed();
    }

    let average_duration = total_duration / runs;
    println!("Average execution was {:?} over {} runs", average_duration, runs);
}