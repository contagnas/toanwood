//! Generates a link-only ELF interface from the pinned ALSA Rust bindings.
//! No ABI signatures are needed by the linker: only exported symbol names.
//! The resulting DSO MUST NOT be distributed or used at runtime.
use std::{collections::BTreeSet, env, fs};

fn main() {
    let args: Vec<_> = env::args().collect();
    let bindings = fs::read_to_string(&args[1]).expect("read ALSA bindings");
    let symbols: BTreeSet<_> = bindings
        .split("pub fn ")
        .skip(1)
        .map(|s| s.split('(').next().unwrap().trim())
        .filter(|s| s.starts_with("snd_"))
        .collect();
    assert!(symbols.len() > 100, "ALSA binding format changed");
    assert!(
        symbols
            .iter()
            .all(|s| s.starts_with("snd_")
                && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
    );
    let mut source = String::from("/* Link-only interface. Never load at runtime. */\n");
    for symbol in symbols {
        source.push_str(&format!("void {symbol}(void) {{ __builtin_trap(); }}\n"));
    }
    fs::write(&args[2], source).expect("write interface source");
}
