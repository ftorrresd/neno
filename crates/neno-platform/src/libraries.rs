//! The display libraries the platform layer loads at run time (ADR 0010).
//!
//! winit and softbuffer open the Wayland, xkbcommon and X11 libraries with
//! `dlopen` when a window is first made, so the Client starts without them:
//! `neno --version`, `neno --doctor` and `neno config` work on a machine
//! with no display stack at all. [`display_libraries`] asks the same
//! loaders winit and softbuffer use whether each library can be loaded
//! here, so `neno --doctor` can list what is missing.

use std::fmt;

/// A way to reach the desktop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backend {
    /// A Wayland compositor (`WAYLAND_DISPLAY`).
    Wayland,
    /// An X11 server (`DISPLAY`), including XWayland.
    X11,
}

impl fmt::Display for Backend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Backend::Wayland => "Wayland",
            Backend::X11 => "X11",
        })
    }
}

/// One display library, and whether it can be loaded here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DisplayLibrary {
    /// Its file name, as the loader looks for it: `libX11.so.6`.
    pub name: &'static str,
    /// The backends that can't work without it.
    pub needed_by: &'static [Backend],
    /// Whether it loaded.
    pub found: bool,
}

/// A library's name, the backends that need it, and how to load it.
type Probe = (&'static str, &'static [Backend], fn() -> bool);

const WAYLAND: &[Backend] = &[Backend::Wayland];
const X11: &[Backend] = &[Backend::X11];
const BOTH: &[Backend] = &[Backend::Wayland, Backend::X11];

/// Every display library neno loads, and whether it loads here. Loading
/// them doesn't connect to a display.
pub fn display_libraries() -> Vec<DisplayLibrary> {
    let probes: [Probe; 8] = [
        // winit-wayland and softbuffer, through wayland-client.
        ("libwayland-client.so.0", WAYLAND, || {
            wayland_sys::client::wayland_client_option().is_some()
        }),
        // Keyboards on both backends (winit-common's xkb).
        ("libxkbcommon.so.0", BOTH, || {
            xkbcommon_dl::xkbcommon_option().is_some()
        }),
        // winit-x11's XConnection::new.
        ("libX11.so.6", X11, || x11_dl::xlib::Xlib::open().is_ok()),
        ("libX11-xcb.so.1", X11, || {
            x11_dl::xlib_xcb::Xlib_xcb::open().is_ok()
        }),
        ("libXi.so.6", X11, || {
            x11_dl::xinput2::XInput2::open().is_ok()
        }),
        ("libXfixes.so.3", X11, || {
            x11_dl::xfixes::Xlib::open().is_ok()
        }),
        // x11rb's `dl-libxcb`: winit-x11 and softbuffer's X11 surface.
        ("libxcb.so.1", X11, || x11rb::xcb_ffi::load_libxcb().is_ok()),
        // X11 keyboards (winit-common's xkb with `x11`).
        ("libxkbcommon-x11.so.0", X11, || {
            xkbcommon_dl::x11::xkbcommon_x11_option().is_some()
        }),
    ];
    probes
        .into_iter()
        .map(|(name, needed_by, probe)| DisplayLibrary {
            name,
            needed_by,
            found: probe(),
        })
        .collect()
}

/// The backends whose libraries all load, from [`display_libraries`]'s
/// result.
pub fn usable_backends(libraries: &[DisplayLibrary]) -> Vec<Backend> {
    [Backend::Wayland, Backend::X11]
        .into_iter()
        .filter(|backend| {
            libraries
                .iter()
                .filter(|library| library.needed_by.contains(backend))
                .all(|library| library.found)
        })
        .collect()
}
