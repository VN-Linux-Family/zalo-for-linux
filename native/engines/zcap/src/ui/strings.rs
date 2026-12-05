//! Localized labels. Zalo passes `_vn` or `_en` in the capture command.

use super::CaptureOptions;

#[must_use]
pub(super) fn is_vi(locale: &str) -> bool {
    locale != "en"
}

#[must_use]
pub(super) fn t<'a>(locale: &str, en: &'a str, vi: &'a str) -> &'a str {
    if is_vi(locale) { vi } else { en }
}

const HINTS: [(&str, &str); 10] = [
    (
        "Trick: Alt+R to draw a rectangle",
        "Mẹo: Alt+R để vẽ hình chữ nhật",
    ),
    (
        "Trick: Alt+C to draw an ellipse",
        "Mẹo: Alt+C để vẽ hình ellipse",
    ),
    ("Trick: Alt+A to draw an arrow", "Mẹo: Alt+A để vẽ mũi tên"),
    (
        "Trick: Alt+B to blur an area",
        "Mẹo: Alt+B để làm mờ một vùng",
    ),
    ("Trick: Alt+T to add text", "Mẹo: Alt+T để thêm văn bản"),
    ("Trick: Alt+D to draw freehand", "Mẹo: Alt+D để vẽ tự do"),
    (
        "Trick: Ctrl+Z undoes your last mark",
        "Mẹo: Ctrl+Z để hoàn tác nét vừa vẽ",
    ),
    (
        "Trick: scroll to zoom, middle-drag to pan",
        "Mẹo: lăn chuột để zoom, giữ nút giữa để di chuyển",
    ),
    (
        "Trick: arrows move the selection; Shift moves 10 px",
        "Mẹo: mũi tên di chuyển vùng chọn; Shift di chuyển 10 px",
    ),
    (
        "Trick: double-click to accept when Done is shown",
        "Mẹo: nhấp đúp để chấp nhận khi có nút Xong",
    ),
];

#[must_use]
pub(super) fn hint(locale: &str, index: usize) -> &'static str {
    let (en, vi) = HINTS[index % HINTS.len()];
    t(locale, en, vi)
}

#[must_use]
pub(super) fn random_hint_index() -> usize {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    let seed = nanos ^ (u128::from(std::process::id()) << 32);
    (seed % HINTS.len() as u128) as usize
}

#[must_use]
pub(super) fn my_cloud(options: &CaptureOptions) -> String {
    if is_vi(&options.locale) {
        if options.vi_my_cloud.is_empty() {
            "Gửi vào My Cloud".into()
        } else {
            options.vi_my_cloud.clone()
        }
    } else if options.en_my_cloud.is_empty() {
        "Send to My Cloud".into()
    } else {
        options.en_my_cloud.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_the_zalo_locale() {
        assert_eq!(t("vi", "Save", "Lưu"), "Lưu");
        assert_eq!(t("en", "Save", "Lưu"), "Save");
        assert!(is_vi("vi"));
        assert!(!is_vi("en"));
    }

    #[test]
    fn hints_are_localized_and_bounded() {
        assert!(
            HINTS
                .iter()
                .all(|(en, vi)| !en.is_empty() && !vi.is_empty())
        );
        assert_eq!(hint("vi", 0), HINTS[0].1);
        assert_eq!(hint("en", HINTS.len()), HINTS[0].0);
        for _ in 0..32 {
            assert!(random_hint_index() < HINTS.len());
        }
    }
}
