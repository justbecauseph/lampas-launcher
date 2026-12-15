use std::borrow::Cow;

use anyhow::Result;
use gpui::{App, FontWeight, font};
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct FontCheckResult {
    pub family: String,
    pub resolved: bool,
    pub font_id: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub medium_font_id: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bold_font_id: Option<usize>,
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
        let (medium_font_id, bold_font_id) = if family == "Alegreya Sans" {
            let mut f_med = f.clone();
            f_med.weight = FontWeight::MEDIUM;
            let mut f_bold = f.clone();
            f_bold.weight = FontWeight::BOLD;
            (
                Some(cx.text_system().resolve_font(&f_med).0),
                Some(cx.text_system().resolve_font(&f_bold).0),
            )
        } else {
            (None, None)
        };
        results.push(FontCheckResult {
            family: family.to_string(),
            resolved,
            font_id: Some(id.0),
            medium_font_id,
            bold_font_id,
        });
    }

    Ok(results)
}
