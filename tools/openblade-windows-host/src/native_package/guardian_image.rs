//! What the custody gives the Service's Fan Stop client: the guardian among
//! the role images it holds, as the client's own typed value.

use super::{GUARDIAN, deny, recipe::Recipe};
use openblade_windows_host::fan_stop_client::windows::GuardianImage;
use std::{fs::File, io, path::Path};

/// The guardian of a package of `recipe`'s version, or `None` when that
/// version has none. `digests` and `images` are its checked roles.bin digests
/// and the held role images, both in the recipe's order, and `app` is the
/// epoch's app folder. The guardian is never looked for anywhere else.
pub(super) fn held(
    recipe: &Recipe,
    app: &Path,
    digests: &[[u8; 32]],
    images: &[File],
) -> io::Result<Option<GuardianImage>> {
    let roles = recipe.images.iter();
    let Some(index) = roles.clone().position(|image| image.role == GUARDIAN) else {
        return Ok(None);
    };
    let (digest, image) = digests.get(index).zip(images.get(index)).ok_or_else(deny)?;
    Ok(Some(GuardianImage::new(
        app.join(recipe.images[index].file),
        *digest,
        image.try_clone()?,
    )))
}
