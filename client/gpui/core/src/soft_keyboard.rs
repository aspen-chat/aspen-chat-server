//! The room a touch screen's own keyboard takes at the window's foot (the TypeScript client's
//! `theme/visibleArea.ts`): how tall it is, learned each time it rises and kept between launches,
//! so that the emoji keyboard, which stands where it does, is as tall.

use crate::net::Storage;
use serde::{Deserialize, Serialize};

/// Less than this over the window's foot is not a keyboard: a bar of suggestions alone, or a
/// browser's toolbar sliding away.
const LEAST: f32 = 120.;

const STORAGE_KEY: &str = "aspen.keyboardHeight";

/// Before a touch screen's keyboard has risen, the share of the window the emoji keyboard takes in
/// its place; with a pointer, the share and the most it takes, so it does not tower on a monitor.
const TOUCH_SHARE: f32 = 0.4;
const POINTER_SHARE: f32 = 0.45;
const POINTER_MOST: f32 = 360.;

/// A window's size, whatever a keyboard covers of it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Page {
    pub width: f32,
    pub height: f32,
}

/// The keyboard's height in each orientation, which differ.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct KeyboardHeights {
    #[serde(skip_serializing_if = "Option::is_none")]
    portrait: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    landscape: Option<f32>,
}

impl KeyboardHeights {
    pub fn stored(storage: &dyn Storage) -> KeyboardHeights {
        let held = storage
            .get(STORAGE_KEY)
            .and_then(|held| serde_json::from_str::<KeyboardHeights>(&held).ok())
            .unwrap_or_default();
        let kept = |height: Option<f32>| height.filter(|height| *height >= LEAST);
        KeyboardHeights {
            portrait: kept(held.portrait),
            landscape: kept(held.landscape),
        }
    }

    fn turned(&mut self, page: Page) -> &mut Option<f32> {
        if page.width > page.height {
            &mut self.landscape
        } else {
            &mut self.portrait
        }
    }

    /// Takes in that the keyboard covers `cover` of `page` now, keeping it where that is news.
    pub fn risen(&mut self, page: Page, cover: f32, storage: &dyn Storage) {
        let height = self.turned(page);
        if cover < LEAST || *height == Some(cover) {
            return;
        }
        *height = Some(cover);
        match serde_json::to_string(self) {
            Ok(held) => storage.set(STORAGE_KEY, &held),
            Err(error) => log::error!("the keyboard's height could not be written down: {error}"),
        }
    }

    /// How tall the emoji keyboard is on `page`, from its foot.
    pub fn emoji_keyboard(mut self, page: Page, touch_only: bool) -> f32 {
        if !touch_only {
            return (page.height * POINTER_SHARE).round().min(POINTER_MOST);
        }
        self.turned(page)
            .unwrap_or_else(|| (page.height * TOUCH_SHARE).round())
    }
}

#[cfg(test)]
mod tests {
    use super::{KeyboardHeights, Page, STORAGE_KEY};
    use crate::net::{MemoryStorage, Storage as _};

    const UPRIGHT: Page = Page {
        width: 390.,
        height: 844.,
    };
    const SIDEWAYS: Page = Page {
        width: 844.,
        height: 390.,
    };

    #[test]
    fn a_keyboard_is_as_tall_as_it_last_rose_each_way_up() {
        let storage = MemoryStorage::default();
        let mut heights = KeyboardHeights::stored(&storage);
        assert_eq!(heights.emoji_keyboard(UPRIGHT, true), 338.);
        assert_eq!(heights.emoji_keyboard(SIDEWAYS, true), 156.);

        heights.risen(UPRIGHT, 300., &storage);
        heights.risen(UPRIGHT, 336., &storage);
        heights.risen(SIDEWAYS, 200., &storage);
        // A bar of suggestions, and the keyboard gone.
        heights.risen(UPRIGHT, 55., &storage);
        heights.risen(UPRIGHT, 0., &storage);
        for heights in [heights, KeyboardHeights::stored(&storage)] {
            assert_eq!(heights.emoji_keyboard(UPRIGHT, true), 336.);
            assert_eq!(heights.emoji_keyboard(SIDEWAYS, true), 200.);
        }
    }

    #[test]
    fn with_a_pointer_it_is_a_share_of_the_window_up_to_a_height() {
        let storage = MemoryStorage::default();
        let mut heights = KeyboardHeights::default();
        heights.risen(UPRIGHT, 336., &storage);
        assert_eq!(heights.emoji_keyboard(UPRIGHT, false), 360.);
        assert_eq!(heights.emoji_keyboard(SIDEWAYS, false), 176.);
    }

    #[test]
    fn what_is_kept_and_cannot_be_a_keyboard_is_left() {
        let storage = MemoryStorage::default();
        for held in ["[]", "{\"portrait\":\"tall\"}", "{\"portrait\":12}", "{}"] {
            storage.set(STORAGE_KEY, held);
            assert_eq!(
                KeyboardHeights::stored(&storage),
                KeyboardHeights::default(),
                "{held}"
            );
        }
    }
}
