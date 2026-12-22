//! What the board decides while it starts up, kept away from the hardware so that it can be tested: whether to keep a
//! new image, when to restart to join its network, and what its button does.

use std::time::Duration;

use serde_json::json;

use crate::state::App;
use crate::store::Store;

/// How long a new image runs before it is confirmed.
const CONFIRM_AFTER: Duration = Duration::from_secs(45);

/// How the board is on a network.
#[derive(Clone, Copy, Debug)]
pub enum Link {
    /// Started on the stored network.
    Station {
        /// It is on it now.
        connected: bool,
    },
    /// Started as the setup access point.
    Setup {
        /// A network is stored, but was not there when the board started.
        stored: bool,
        /// It has been joined since.
        connected: bool,
    },
}

/// What to do now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Decision {
    /// Keep this image: until it is confirmed, the next restart brings the old one back.
    pub confirm: bool,
    /// Restart, to join the stored network now that it is there.
    pub rejoin: bool,
}

/// Decides, from how the board is on the network, whether the image is confirmed already, and how long it has served.
#[must_use]
pub fn decide(link: Link, confirmed: bool, serving: Duration) -> Decision {
    let (settled, rejoin) = match link {
        Link::Station { connected } => (connected, false),
        // with nothing stored the setup network is where the board belongs
        Link::Setup { stored, connected } => (!stored, stored && connected),
    };
    Decision {
        // a rejoin restarts, so the image is confirmed first: it has just shown that it gets on the network, and a
        // router that was slow to come back must not undo an update
        confirm: !confirmed && (rejoin || (settled && serving >= CONFIRM_AFTER)),
        rejoin,
    }
}

/// The board's button.
#[derive(Clone, Copy, Debug)]
pub enum Button {
    /// A short press.
    Tap,
    /// Held until the factory reset.
    Hold,
}

/// What a press did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pressed {
    /// The sync is now on or off.
    Sync(bool),
    /// Every setting is erased: the board has to restart.
    Erased,
}

/// Acts on a press, the same while the board is still joining its network as afterwards.
///
/// # Errors
/// When the changed setting is refused.
pub fn press<S: Store>(app: &mut App<S>, button: Button, now_ms: u64) -> Result<Pressed, String> {
    match button {
        Button::Tap => {
            let on = !app.live().enabled;
            app.change(&json!({ "relay": { "enabled": on } }), now_ms)?;
            Ok(Pressed::Sync(on))
        }
        Button::Hold => {
            app.factory_reset();
            Ok(Pressed::Erased)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::MemoryStore;

    const fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    #[test]
    fn an_image_is_kept_once_it_has_shown_it_works() {
        let station = Link::Station { connected: true };
        assert!(!decide(station, false, secs(44)).confirm);
        assert!(decide(station, false, secs(45)).confirm);
        assert!(!decide(station, true, secs(45)).confirm);
        assert!(!decide(Link::Station { connected: false }, false, secs(100)).confirm);
        let new_board = Link::Setup {
            stored: false,
            connected: false,
        };
        assert!(decide(new_board, false, secs(45)).confirm);
    }

    #[test]
    fn a_network_that_comes_back_late_does_not_undo_an_update() {
        let waiting = Link::Setup {
            stored: true,
            connected: false,
        };
        let nothing = Decision {
            confirm: false,
            rejoin: false,
        };
        assert_eq!(decide(waiting, false, secs(100)), nothing);
        let back = Link::Setup {
            stored: true,
            connected: true,
        };
        // confirmed first, though it has served for only a few seconds, and then restarted
        let both = Decision {
            confirm: true,
            rejoin: true,
        };
        assert_eq!(decide(back, false, secs(5)), both);
    }

    #[test]
    fn the_button_pauses_and_erases() {
        let mut app = App::new(MemoryStore::default());
        app.save_from_page(&json!({ "look": { "brightness": 0.3 } }), 0)
            .unwrap();
        assert_eq!(press(&mut app, Button::Tap, 0), Ok(Pressed::Sync(false)));
        assert!(!app.saved().enabled);
        assert_eq!(press(&mut app, Button::Tap, 0), Ok(Pressed::Sync(true)));
        assert!(app.saved().enabled);
        assert_eq!(press(&mut app, Button::Hold, 0), Ok(Pressed::Erased));
        assert!((app.saved().look.brightness - 0.3).abs() > 0.01);
    }
}
