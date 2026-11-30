//! Files the app draws besides gpui-kit's default icons: the logo and a few more icons.

use std::borrow::Cow;

use gpui_kit::{AssetSource, Result, SharedString};

/// The one-colour logo. GPUI draws an SVG as a mask in the current text colour, so one file
/// serves the light and the dark theme.
pub const LOGO: &str = "brand/logo.svg";

const FILES: &[(&str, &[u8])] = &[(LOGO, include_bytes!("../../../docs/brand/logo-white.svg"))];

// Icons the app uses beyond gpui-kit's default set.
gpui_kit::assets::icon_assets!(ExtraIcons, [Server, Monitor, ChartSpline]);

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some((_, bytes)) = FILES.iter().find(|(name, _)| *name == path) {
            return Ok(Some(Cow::Borrowed(*bytes)));
        }
        if let Some(bytes) = ExtraIcons.load(path)? {
            return Ok(Some(bytes));
        }
        gpui_kit::assets::Assets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut paths = gpui_kit::assets::Assets.list(path)?;
        paths.extend(ExtraIcons.list(path)?);
        paths
            .extend(FILES.iter().filter(|(name, _)| name.starts_with(path)).map(|(name, _)| SharedString::from(*name)));
        Ok(paths)
    }
}
