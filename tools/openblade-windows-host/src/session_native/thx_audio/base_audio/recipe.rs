//! Managed `ThxBaseAudioPackage.LoadRecipes` and `ForModel`, over the one
//! source of truth: the managed embedded resource
//! `src/OpenBlade.SessionAgent/ThxBaseAudioPackage.json`, compiled in from its
//! repository path. The admission reads each family's root hardware IDs and
//! its driver packages; acquisition and installation stay managed.
use super::Failure;
#[cfg(test)]
use super::json;
use serde::Deserialize;
use std::sync::OnceLock;

const SOURCE: &str =
    include_str!("../../../../../../src/OpenBlade.SessionAgent/ThxBaseAudioPackage.json");
/// The reviewed acquisition host (managed `ValidateSource`).
const SOURCE_HOST: &str = "catalog.s.download.windowsupdate.com";

/// Managed `ThxBaseAudioFile`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::session_native::thx_audio) struct File {
    pub(in crate::session_native::thx_audio) name: String,
    pub(in crate::session_native::thx_audio) length: u64,
    pub(in crate::session_native::thx_audio) sha256: String,
}

/// Managed `ThxBaseAudioCatalog`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::session_native::thx_audio) struct Catalog {
    pub(in crate::session_native::thx_audio) file_name: String,
    pub(in crate::session_native::thx_audio) members: Vec<String>,
}

/// Managed `ThxBaseAudioDriverPackage`: an INF, its catalog and the
/// recipe files it binds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::session_native::thx_audio) struct Package {
    pub(in crate::session_native::thx_audio) inf_name: String,
    pub(in crate::session_native::thx_audio) catalog_file: String,
    pub(in crate::session_native::thx_audio) files: Vec<File>,
}

/// Managed `ThxBaseAudioRecipe`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::session_native::thx_audio) struct Recipe {
    pub(in crate::session_native::thx_audio) family: String,
    pub(in crate::session_native::thx_audio) source: String,
    pub(in crate::session_native::thx_audio) length: i64,
    pub(in crate::session_native::thx_audio) sha256: String,
    pub(in crate::session_native::thx_audio) root_inf_name: String,
    pub(in crate::session_native::thx_audio) cabinet_file_count: i32,
    pub(in crate::session_native::thx_audio) cabinet_expanded_length: i64,
    pub(in crate::session_native::thx_audio) files: Vec<File>,
    pub(in crate::session_native::thx_audio) catalogs: Vec<Catalog>,
    pub(in crate::session_native::thx_audio) packages: Vec<Package>,
    pub(in crate::session_native::thx_audio) root_hardware_ids: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawFile {
    path: String,
    length: u64,
    sha256: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawCatalog {
    file_name: String,
    members: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawPackage {
    inf_name: String,
    catalog_file: String,
    members: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawRecipe {
    family: String,
    source: String,
    length: i64,
    sha256: String,
    root_inf: String,
    cabinet_file_count: i32,
    cabinet_expanded_length: i64,
    files: Vec<RawFile>,
    catalogs: Vec<RawCatalog>,
    packages: Vec<RawPackage>,
    root_hardware_ids: Vec<String>,
}

#[derive(Deserialize)]
struct RawRecipes {
    intel: RawRecipe,
    realtek: RawRecipe,
}

struct Recipes {
    intel: Recipe,
    realtek: Recipe,
}

/// Managed `ForModel`. A recipe that does not load is managed's failed
/// static initializer.
pub(in crate::session_native::thx_audio) fn for_model(
    model_number: &str,
) -> Result<&'static Recipe, Failure> {
    static RECIPES: OnceLock<Option<Recipes>> = OnceLock::new();
    let recipes = RECIPES
        .get_or_init(|| parse(SOURCE).ok())
        .as_ref()
        .ok_or_else(|| {
            Failure::new(
                "TypeInitializationException",
                "The base-audio recipes did not load.",
            )
        })?;
    match model_number {
        "RZ09-0528" | "RZ09-0530" => Ok(&recipes.realtek),
        "RZ09-0581" => Ok(&recipes.intel),
        _ => Err(Failure::new(
            "ArgumentOutOfRangeException",
            "No base-audio recipe is reviewed for this model.",
        )),
    }
}

fn parse(source: &str) -> Result<Recipes, String> {
    let raw: RawRecipes = serde_json::from_str(source).map_err(|error| error.to_string())?;
    Ok(Recipes {
        intel: recipe(raw.intel)?,
        realtek: recipe(raw.realtek)?,
    })
}

fn recipe(raw: RawRecipe) -> Result<Recipe, String> {
    let files = raw
        .files
        .into_iter()
        .map(|file| {
            Ok(File {
                name: validate_relative_path(&file.path)?,
                length: file.length,
                sha256: file.sha256,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    let catalogs = raw
        .catalogs
        .into_iter()
        .map(|catalog| {
            Ok(Catalog {
                file_name: validate_relative_path(&catalog.file_name)?,
                members: catalog
                    .members
                    .iter()
                    .map(|member| validate_relative_path(member))
                    .collect::<Result<_, _>>()?,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    let packages = raw
        .packages
        .into_iter()
        .map(|package| {
            let members = package
                .members
                .iter()
                .map(|member| {
                    // Managed `files.Single(...)`.
                    let mut matches = files.iter().filter(|file| {
                        openblade_domain::ordinal_case::same_ordinal_ignoring_case(
                            &file.name, member,
                        )
                    });
                    match (matches.next(), matches.next()) {
                        (Some(file), None) => Ok(file.clone()),
                        _ => Err(format!("package member {member} is not one recipe file")),
                    }
                })
                .collect::<Result<_, String>>()?;
            Ok(Package {
                inf_name: package.inf_name,
                catalog_file: package.catalog_file,
                files: members,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    validate_source(&raw.source)?;
    Ok(Recipe {
        family: raw.family,
        source: raw.source,
        length: raw.length,
        sha256: raw.sha256,
        root_inf_name: validate_relative_path(&raw.root_inf)?,
        cabinet_file_count: raw.cabinet_file_count,
        cabinet_expanded_length: raw.cabinet_expanded_length,
        files,
        catalogs,
        packages,
        root_hardware_ids: raw.root_hardware_ids,
    })
}

/// Managed `ValidateSource` over `Uri`: HTTPS (any case) to the reviewed host
/// (any case) on the default port, without user information or a fragment.
/// Forms `Uri` would normalize further, such as an empty port, are refused.
pub(super) fn validate_source(source: &str) -> Result<(), String> {
    let refused = || Err(format!("unreviewed base-audio source {source}"));
    let Some((scheme, rest)) = source.split_once("://") else {
        return refused();
    };
    let (authority, tail) = rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
    let (host, port) = authority.split_once(':').unwrap_or((authority, "443"));
    if !scheme.eq_ignore_ascii_case("https")
        || authority.contains('@')
        || !host.eq_ignore_ascii_case(SOURCE_HOST)
        || port != "443"
        || tail.contains('#')
    {
        return refused();
    }
    Ok(())
}

/// Managed `ValidateRelativePath`: separators become `\`, and each part is
/// printable ASCII without reserved characters or device names.
pub(super) fn validate_relative_path(value: &str) -> Result<String, String> {
    let path = value.replace('/', "\\");
    if path.is_empty() || path.encode_utf16().count() > 240 {
        return Err(format!("invalid package member path {value}"));
    }
    for part in path.split('\\') {
        let stem = part.split('.').next().unwrap_or("").to_ascii_uppercase();
        let device = matches!(
            stem.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        ) || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.as_bytes()[3].is_ascii_digit());
        if part.is_empty()
            || part == "."
            || part == ".."
            || part.ends_with([' ', '.'])
            || part
                .chars()
                .any(|c| !(' '..='~').contains(&c) || "<>:\"|?*".contains(c))
            || device
        {
            return Err(format!("unsafe package member path {value}"));
        }
    }
    Ok(path)
}

impl Recipe {
    /// `JsonSerializer.Serialize(recipe)`: the recorded recipe identity. The
    /// source is the URI's original string.
    #[cfg(test)]
    pub(in crate::session_native::thx_audio) fn identity_json(&self) -> String {
        let mut output = String::from("{");
        let text = |output: &mut String, name: &str, value: &str| {
            json::property(output, name);
            json::string(output, value);
        };
        let number = |output: &mut String, name: &str, value: i64| {
            json::property(output, name);
            output.push_str(&value.to_string());
        };
        let file = |output: &mut String, file: &File| {
            output.push('{');
            json::property(output, "Name");
            json::string(output, &file.name);
            json::property(output, "Length");
            output.push_str(&file.length.to_string());
            json::property(output, "Sha256");
            json::string(output, &file.sha256);
            output.push('}');
        };
        text(&mut output, "Family", &self.family);
        text(&mut output, "Source", &self.source);
        number(&mut output, "Length", self.length);
        text(&mut output, "Sha256", &self.sha256);
        text(&mut output, "RootInfName", &self.root_inf_name);
        number(
            &mut output,
            "CabinetFileCount",
            self.cabinet_file_count.into(),
        );
        number(
            &mut output,
            "CabinetExpandedLength",
            self.cabinet_expanded_length,
        );
        json::property(&mut output, "Files");
        json::array(&mut output, &self.files, file);
        json::property(&mut output, "Catalogs");
        json::array(&mut output, &self.catalogs, |output, catalog| {
            output.push('{');
            json::property(output, "FileName");
            json::string(output, &catalog.file_name);
            json::property(output, "Members");
            json::strings(output, catalog.members.iter().map(String::as_str));
            output.push('}');
        });
        json::property(&mut output, "Packages");
        json::array(&mut output, &self.packages, |output, package| {
            output.push('{');
            json::property(output, "InfName");
            json::string(output, &package.inf_name);
            json::property(output, "CatalogFile");
            json::string(output, &package.catalog_file);
            json::property(output, "Files");
            json::array(output, &package.files, file);
            output.push('}');
        });
        json::property(&mut output, "RootHardwareIds");
        json::strings(
            &mut output,
            self.root_hardware_ids.iter().map(String::as_str),
        );
        output.push('}');
        output
    }
}

#[cfg(test)]
pub(super) fn parse_for_test(source: &str) -> Result<(), String> {
    parse(source).map(drop)
}
