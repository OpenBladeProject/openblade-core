// The product version the build embeds: the one Directory.Build.props
// defines, with the source revision a bound build names, as managed's
// informational version carries it.
use std::path::Path;

/// `OpenBladeVersion` as `Directory.Build.props` defines it: the one element,
/// or none when it is missing, repeated, or no version.
pub(crate) fn defined(props: &str) -> Option<&str> {
    let (open, close) = ("<OpenBladeVersion>", "</OpenBladeVersion>");
    let (_, rest) = props.split_once(open)?;
    let (version, rest) = rest.split_once(close)?;
    let valid = !version.is_empty()
        && version.len() <= 32
        && version
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'));
    (valid && !rest.contains(open)).then_some(version)
}

/// Managed `OpenBladeProductVersion.Read` over `version` built from
/// `revision`: the revision is build metadata cut to eight digits, and a
/// build that names none carries none.
pub(crate) fn informational(version: &str, revision: &str) -> String {
    match revision.get(..8) {
        Some(short) => format!("{version}+{short}"),
        None => version.to_owned(),
    }
}

/// Embeds the version as `OPENBLADE_PRODUCT_VERSION`. A tree without the
/// definition has no version to state, so the build fails.
#[allow(dead_code)] // Only the build script embeds it; tests include this file.
pub(crate) fn embed(revision: &str) {
    let props = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Directory.Build.props");
    println!("cargo:rerun-if-changed={}", props.display());
    let text = std::fs::read_to_string(&props)
        .unwrap_or_else(|error| panic!("{} cannot be read: {error}", props.display()));
    let version = defined(&text)
        .unwrap_or_else(|| panic!("{} defines no single OpenBladeVersion", props.display()));
    println!(
        "cargo:rustc-env=OPENBLADE_PRODUCT_VERSION={}",
        informational(version, revision)
    );
}
