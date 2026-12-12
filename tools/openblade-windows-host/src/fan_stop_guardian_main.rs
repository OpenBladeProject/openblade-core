//! `OpenBlade.FanStop.Guardian.exe`: the Fan Stop guardian's proxy and owner
//! roles (`openblade_windows_host::fan_stop_process`). It is never built
//! into the Service or the Session Agent, and no packaged composition
//! carries it.

fn main() {
    std::process::exit(openblade_windows_host::fan_stop_process::main());
}
