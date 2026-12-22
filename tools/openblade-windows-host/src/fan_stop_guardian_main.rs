//! `OpenBlade.FanStop.Guardian.exe`: the Fan Stop guardian's proxy and owner
//! roles (`openblade_windows_host::fan_stop_process`). It is never built
//! into the Service or the Session Agent. It carries the `.obid` build
//! identity the Service and Agent images carry, but no packaged composition
//! admits it.

include!(concat!(env!("OUT_DIR"), "/guardian_identity.rs"));

fn main() {
    std::hint::black_box(&NATIVE_ARTIFACT_IDENTITY);
    std::process::exit(openblade_windows_host::fan_stop_process::main());
}
