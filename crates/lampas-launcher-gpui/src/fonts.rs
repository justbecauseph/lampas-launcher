use std::borrow::Cow;

use anyhow::Result;
use gpui::{App, font};
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct FontCheckResult {
    pub family: String,
    pub resolved: bool,
    pub font_id: Option<usize>,
}

pub fn load_and_verify_maraha_fonts(cx: &App) -> Result<Vec<FontCheckResult>> {
    let fonts: Vec<Cow<'static, [u8]>> = vec![
        Cow::Borrowed(include_bytes!(
            "../../../assets/fonts/AlegreyaSans-Regular.ttf"
        )),
        Cow::Borrowed(include_bytes!(
            "../../../assets/fonts/AlegreyaSans-Medium.ttf"
        )),
        Cow::Borrowed(include_bytes!(
            "../../../assets/fonts/AlegreyaSans-Bold.ttf"
        )),
        Cow::Borrowed(include_bytes!(
            "../../../assets/fonts/GeistMono-Regular.ttf"
        )),
        Cow::Borrowed(include_bytes!("../../../assets/fonts/GeistMono-Medium.ttf")),
        Cow::Borrowed(include_bytes!("../../../assets/fonts/GeistMono-Bold.ttf")),
        Cow::Borrowed(include_bytes!(
            "../../../assets/fonts/IMFellEnglish-Regular.ttf"
        )),
        Cow::Borrowed(include_bytes!(
            "../../../assets/fonts/IMFellEnglish-Italic.ttf"
        )),
        Cow::Borrowed(include_bytes!(
            "../../../assets/fonts/IosevkaTerm-Regular.ttf"
        )),
        Cow::Borrowed(include_bytes!("../../../assets/fonts/IosevkaTerm-Bold.ttf")),
    ];

    cx.text_system().add_fonts(fonts)?;

    let families = [
        "IM FELL English",
        "Alegreya Sans",
        "Geist Mono",
        "IosevkaTerm NF",
    ];

    let available = cx.text_system().all_font_names();
    let mut results = Vec::with_capacity(families.len());
    for family in families {
        let mut f = font(family);
        f.family = family.into();
        let resolved = available.iter().any(|n| n == family);
        let id = cx.text_system().resolve_font(&f);
        results.push(FontCheckResult {
            family: family.to_string(),
            resolved,
            font_id: Some(id.0),
        });
    }

    Ok(results)
}
