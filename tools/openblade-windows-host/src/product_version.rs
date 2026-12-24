// The product version the build embeds, as managed's informational version
// carries it: the one Directory.Build.props defines, with the package channel
// and source revision that a bound build names.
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

/// Whether `named` is a version that a build of `version` at `revision` may
/// state. `BuildIdentity.ps1` gives a Stable package `X.Y.Z` and a Nightly
/// `X.Y.Z-nightly.N+<rev>`. A local development package and a role build
/// outside a package state `X.Y.Z+<rev>`. `<rev>` is the first eight digits.
fn names_build(named: &str, version: &str, revision: &str) -> bool {
    let Some(rest) = named.strip_prefix(version) else {
        return false;
    };
    if rest.is_empty() {
        return true;
    }
    let Some((channel, metadata)) = rest.split_once('+') else {
        return false;
    };
    // The number holds no `+`, so the parse admits digits alone.
    let nightly = |number: &str| !number.starts_with('0') && number.parse::<u16>().is_ok();
    revision.get(..8) == Some(metadata)
        && (channel.is_empty() || channel.strip_prefix("-nightly.").is_some_and(nightly))
}

/// The version the build states. One bound to a source revision must name it,
/// so that a package's channel is never lost; another build states the bare
/// product version and may name none.
pub(crate) fn stated(version: &str, named: &str, revision: &str) -> Result<String, String> {
    match (revision.is_empty(), named.is_empty()) {
        (true, true) => Ok(version.to_owned()),
        (true, false) => Err("OPENBLADE_NATIVE_VERSION needs a bound build".into()),
        (false, true) => Err("a bound build requires OPENBLADE_NATIVE_VERSION".into()),
        (false, false) if names_build(named, version, revision) => Ok(named.to_owned()),
        (false, false) => Err(format!(
            "OPENBLADE_NATIVE_VERSION '{named}' is no version of {version} at {revision}"
        )),
    }
}

/// Embeds the version as `OPENBLADE_PRODUCT_VERSION`. A tree without the
/// definition has no version to state, so the build fails.
#[allow(dead_code)] // Only the build script embeds it; tests include this file.
pub(crate) fn embed(revision: &str) {
    let props = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Directory.Build.props");
    println!("cargo:rerun-if-changed={}", props.display());
    println!("cargo:rerun-if-env-changed=OPENBLADE_NATIVE_VERSION");
    let text = std::fs::read_to_string(&props)
        .unwrap_or_else(|error| panic!("{} cannot be read: {error}", props.display()));
    let version = defined(&text)
        .unwrap_or_else(|| panic!("{} defines no single OpenBladeVersion", props.display()));
    let named = std::env::var("OPENBLADE_NATIVE_VERSION").unwrap_or_default();
    let stated = stated(version, &named, revision).unwrap_or_else(|error| panic!("{error}"));
    println!("cargo:rustc-env=OPENBLADE_PRODUCT_VERSION={stated}");
}
