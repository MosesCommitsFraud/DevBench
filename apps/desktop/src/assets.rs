//! Files the app draws besides gpui-kit's icons: the logo.

use std::borrow::Cow;

use gpui_kit::{AssetSource, Result, SharedString};

/// The one-colour logo. GPUI draws an SVG as a mask in the current text colour, so one file
/// serves the light and the dark theme.
pub const LOGO: &str = "brand/logo.svg";

const FILES: &[(&str, &[u8])] = &[(LOGO, include_bytes!("../../../docs/brand/logo-white.svg"))];

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some((_, bytes)) = FILES.iter().find(|(name, _)| *name == path) {
            return Ok(Some(Cow::Borrowed(*bytes)));
        }
        gpui_kit::assets::Assets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut paths = gpui_kit::assets::Assets.list(path)?;
        paths
            .extend(FILES.iter().filter(|(name, _)| name.starts_with(path)).map(|(name, _)| SharedString::from(*name)));
        Ok(paths)
    }
}
