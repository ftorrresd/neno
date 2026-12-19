//! Pasting a screenshot as a Drop: Ctrl+Shift+V
//! (`clipboard.paste`) with an image and no text on the clipboard copies
//! the image into the active Tab's Session's Drops folder on the Host as a
//! PNG file and types its path there, by the rules of Drops
//! (`drops.rs`): a space after it, never Enter, only into that Session
//! while this window holds Control, and nothing is ever replaced (a second
//! image the same second lands beside the first). Text on the clipboard is
//! pasted as before; Ctrl+V is never taken.
//!
//! The platform takes only PNG images of at most
//! [`neno_platform::MAX_CLIPBOARD_IMAGE`]; anything else is explained in a
//! banner. The image is sent as it came, never decoded.

use std::time::{SystemTime, UNIX_EPOCH};

use neno_platform::{Clipboard, ClipboardImageError};
use neno_render::ui::BannerKind;

use super::Window;
use super::drops::{DropTarget, Item};
use crate::app::surface::Surface;

impl Window {
    /// The clipboard's image, as asked for by a paste when it held no
    /// text.
    pub(super) fn clipboard_image(
        &mut self,
        image: Result<Vec<u8>, ClipboardImageError>,
        surface: &mut dyn Surface,
    ) {
        let Some(paste) = self
            .clipboard
            .paste
            .take_if(|paste| paste.clipboard == Clipboard::Standard)
        else {
            return;
        };
        let bytes = match image {
            Ok(bytes) => bytes,
            Err(why) => {
                self.drop_banner(
                    BannerKind::Warning,
                    format!("The image on the clipboard wasn't pasted: {why}"),
                    None,
                    surface,
                );
                return;
            }
        };
        if let Err(why) = self.transfers_reach(Some(paste.tab)) {
            self.drop_banner(
                BannerKind::Warning,
                format!("The image on the clipboard wasn't pasted: {why}"),
                None,
                surface,
            );
            return;
        }
        let target = self
            .tabs
            .iter_mut()
            .find(|tab| tab.id == paste.tab)
            .and_then(|tab| tab.attached())
            .filter(|session| session.in_control())
            .map(|session| DropTarget {
                tab: paste.tab,
                session_id: session.session_id().to_owned(),
                generation: session.generation(),
            });
        let Some(target) = target.filter(|_| self.connection.reached()) else {
            self.drop_banner(
                BannerKind::Warning,
                "The image on the clipboard wasn't pasted: the Tab has no Session attached"
                    .to_owned(),
                None,
                surface,
            );
            return;
        };
        let item = Item::Bytes {
            name: image_name(SystemTime::now()),
            data: bytes.into(),
        };
        self.start_drops(target, vec![item]);
    }
}

/// A pasted image's file name: `screenshot-2026-12-17-153012.png`, when it
/// was pasted (UTC).
fn image_name(now: SystemTime) -> String {
    let seconds = now.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let (days, time) = (seconds / 86_400, seconds % 86_400);
    let (year, month, day) = civil_from_days(days as i64);
    format!(
        "screenshot-{year:04}-{month:02}-{day:02}-{:02}{:02}{:02}.png",
        time / 3600,
        time / 60 % 60,
        time % 60
    )
}

/// The date `days` after 1970-01-01 (Howard Hinnant's `civil_from_days`).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn an_image_is_named_for_when_it_was_pasted() {
        let at = |s| UNIX_EPOCH + Duration::from_secs(s);
        assert_eq!(image_name(at(0)), "screenshot-1970-01-01-000000.png");
        // 2026-12-17 15:30:12 UTC.
        assert_eq!(
            image_name(at(1_797_521_412)),
            "screenshot-2026-12-17-153012.png"
        );
        // 2024-02-29 23:59:59 UTC.
        assert_eq!(
            image_name(at(1_709_251_199)),
            "screenshot-2024-02-29-235959.png"
        );
    }
}
