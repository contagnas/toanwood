//! rustc needs dlltool for Windows raw-dylib imports. Use the pinned Zig LLVM
//! implementation rather than searching PATH for a host MinGW installation.
fn main() {
    // rustc invokes dlltool from its temporary import-library directory,
    // beneath the sandbox execroot, rather than from the execroot itself.
    let cwd = std::env::current_dir().unwrap();
    let relative = std::path::Path::new("external").join(env!("ZIG_PATH").trim_start_matches("../"));
    let zig = cwd
        .ancestors()
        .map(|p| p.join(&relative))
        .find(|p| p.is_file())
        .expect("declared Zig executable in execroot");
    let status = std::process::Command::new(zig)
        .arg("dlltool")
        .args(std::env::args_os().skip(1))
        .status()
        .expect("run Zig dlltool");
    std::process::exit(status.code().unwrap_or(1));
}
