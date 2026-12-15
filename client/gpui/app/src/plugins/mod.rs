//! What plugins add to the app: their settings' form, the glyph of each kind of channel they
//! add, the dashboard's and a community's lists of them, and what they put in conversations.

pub mod drawn;
pub mod settings_form;

use crate::icons::Icon;
use aspen_client_core::plugins::PluginMark;

/// The icon of a plugin's kind of channel (`PluginGlyph`).
pub fn glyph(mark: PluginMark) -> Icon {
    match mark {
        PluginMark::Board => Icon::Notebook,
        PluginMark::Calendar => Icon::CalendarBlank,
        PluginMark::List => Icon::ListBullets,
        PluginMark::Chat => Icon::ChatsCircle,
        PluginMark::Game => Icon::GameController,
        PluginMark::Unknown => Icon::PuzzlePiece,
    }
}
