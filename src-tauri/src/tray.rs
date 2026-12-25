//! What the icon beside the clock says: where the mouse is.

use crate::pcs::Shown;
use crate::settings::Language;
use noah_kit::badge::{self, Mood};
use tauri::image::Image;

/// Windows cuts a longer text off, in the middle of a word.
const LONGEST: usize = 127;

fn mood(shown: &Shown) -> Option<Mood> {
    if shown.problem.is_some() {
        Some(Mood::Bad)
    } else if shown.pcs.iter().any(|pc| pc.there || pc.guest) {
        Some(Mood::Good)
    } else {
        None
    }
}

pub fn picture(shown: &Shown) -> Image<'static> {
    let icon = tauri::include_image!("icons/32x32.png");
    match mood(shown) {
        Some(mood) => badge::dot(&icon, mood),
        None => icon,
    }
}

pub fn text(shown: &Shown, language: Language) -> String {
    let find = |is: fn(&&crate::pcs::Pc) -> bool| shown.pcs.iter().find(is).map(|pc| &*pc.name);
    let th = language == Language::Th;
    let text = if shown.problem.is_some() {
        if th {
            "มีปัญหา คลิกเพื่อดู".into()
        } else {
            "Something is wrong, click to see".into()
        }
    } else if let Some(name) = find(|pc| pc.there) {
        if th {
            format!("เมาส์และคีย์บอร์ดอยู่ที่ {name}")
        } else {
            format!("Mouse and keyboard are on {name}")
        }
    } else if let Some(name) = find(|pc| pc.guest) {
        if th {
            format!("{name} กำลังควบคุมเครื่องนี้")
        } else {
            format!("{name} controls this PC")
        }
    } else {
        String::new()
    };
    let text = if text.is_empty() {
        "Multi-Desk".into()
    } else {
        format!("Multi-Desk: {text}")
    };
    let mut length = 0;
    let fits = text.chars().take_while(|c| {
        length += c.len_utf16();
        length <= LONGEST
    });
    fits.collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pcs::tests::pc;
    use crate::pcs::{Pc, Problem};

    #[test]
    fn says_where_the_mouse_is() {
        let mut shown = Shown::default();
        assert_eq!(
            (text(&shown, Language::Th), mood(&shown)),
            ("Multi-Desk".into(), None)
        );
        shown.pcs = vec![pc("a"), pc("b")];
        assert_eq!(mood(&shown), None);
        shown.pcs[1].there = true;
        assert_eq!(mood(&shown), Some(Mood::Good));
        assert_eq!(
            text(&shown, Language::En),
            "Multi-Desk: Mouse and keyboard are on b"
        );
        shown.pcs = vec![Pc {
            guest: true,
            ..pc("ก")
        }];
        assert_eq!(text(&shown, Language::Th), "Multi-Desk: ก กำลังควบคุมเครื่องนี้");
        shown.pcs[0].name = "ก".repeat(300);
        assert_eq!(text(&shown, Language::Th).encode_utf16().count(), LONGEST);
        shown.problem = Some(Problem::Port);
        assert_eq!(mood(&shown), Some(Mood::Bad));
    }
}
