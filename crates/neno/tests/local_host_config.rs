//! `[hosts.local]` applies to the Local Host's window (ADR 0019): its Theme
//! and whether programs there may write the clipboard. Seam 2: the
//! Local Host's window on a headless surface, reached like `neno` reaches
//! it (`LocalHost::connector`), with its Host taken from the config file
//! the way the Client takes it. (Recipe Tabs on the Local Host are in
//! `recipes.rs`.)

mod common;

use common::local::LocalHost;
use common::window::{TIMEOUT, Window};
use neno::app::AppConfig;
use neno_client_core::config::{Host, LOCAL_HOST, LiveConfig};
use neno_platform::Clipboard;
use std::time::Duration;

#[test]
fn the_local_hosts_window_takes_its_theme_and_clipboard_writes_from_hosts_local() {
    let local = LocalHost::new();
    // An alias called `local` that leads nowhere (TEST-NET-1): the Local
    // Host shadows it.
    let ssh_config = local.ssh_config();
    std::fs::create_dir_all(ssh_config.path.parent().unwrap()).unwrap();
    std::fs::write(&ssh_config.path, "Host local\n    HostName 192.0.2.1\n").unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(
        &path,
        "theme = \"Tokyo Night\"\n\n\
         [hosts.local]\n\
         theme = \"Catppuccin Latte\"\n\
         clipboard-write = false\n",
    )
    .unwrap();
    let config = AppConfig::new(LiveConfig::load_with_ssh_config(&path, Some(ssh_config)));
    assert_eq!(config.problem(), None);
    // The Local Host as the Client finds it by name.
    let host = config.config().host(LOCAL_HOST).cloned().unwrap();
    assert!(host.is_local());
    assert_ne!(host, Host::local(), "its own settings");

    let connector = local.connector(TIMEOUT);
    let mut window = Window::open_through(connector, local, host, 720, 480, |core| core);
    window.configure(&config);
    window.wait_for_prompt();

    // Catppuccin Latte's background in the terminal's padding.
    const LATTE_BACKGROUND: u32 = 0xeff1f5;
    let area = window.host_window_mut().layout().terminal;
    assert_eq!(window.pixel(area.x, area.y), LATTE_BACKGROUND);
    // A banner says the alias is shadowed.
    let banners = window.host_window().ui().banners();
    assert!(
        banners
            .iter()
            .any(|banner| banner.text.contains("`Host local` alias")),
        "{:?}",
        banners.iter().map(|b| &b.text).collect::<Vec<_>>()
    );

    // Programs there can't write the clipboard.
    window.run(
        "printf '\\e]52;c;%s\\a' $(printf 'nope' | base64); echo WRIT''TEN",
        "\nWRITTEN",
    );
    window.pump_for(Duration::from_millis(300));
    assert_eq!(window.clipboard(Clipboard::Standard), None);
}
