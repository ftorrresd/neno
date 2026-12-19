//! The Theme picker (`theme.choose`, "Theme…"): a value step of the
//! command palette listing every Theme, bundled and from the themes
//! folder, fuzzy-searched by name.
//!
//! Each move through the list previews the highlighted Theme in this
//! window only: every Tab, scrollback included, and the chrome. The
//! Sessions' workers are told nothing until a Theme is kept, so programs
//! never hear of a Theme that is only browsed. Esc, or the box closing any
//! other way, puts the kept Theme back.
//!
//! Enter asks a second question in the same box: for this Host or for all
//! Hosts. The answer writes `theme` into the Host's entry or at the top
//! level of the config file with [`ConfigEdit`], keeping its comments and
//! formatting; a Host that is only an ssh_config alias gets an entry
//! holding just its Theme (`~/.ssh/config` is never written). The window
//! keeps the Theme at once and tells its workers; the Client then reads
//! the file again ([`WindowRequest::ConfigSaved`]), which is how other
//! windows take a new default Theme. Esc on the second question goes back
//! to the list.

use std::path::Path;

use neno_client_core::config::{ConfigEdit, EditError};
use neno_render::ui::ListPicker;
use neno_theme::{Appearance, ThemeOrigin};

use super::super::surface::Surface;
use super::value_step::{Step, StepForm, StepItem};
use super::{Window, WindowRequest};

/// The prompt of the Theme list.
const PROMPT: &str = "Theme";
/// The values of the second question's answers.
const THIS_HOST: &str = "host";
const ALL_HOSTS: &str = "all";

/// The open Theme picker.
pub(super) struct ThemePick {
    /// The Theme chosen in the list, while the second question asks where
    /// it is kept.
    chosen: Option<String>,
}

impl Window {
    /// The Theme list: every Theme, the kept one highlighted.
    pub(super) fn theme_step_form(&mut self) -> (String, StepForm) {
        self.theme_pick = Some(ThemePick { chosen: None });
        let current = self
            .previewing
            .as_ref()
            .unwrap_or(&self.look.theme)
            .name()
            .to_owned();
        (PROMPT.to_owned(), self.theme_list(Some(current)))
    }

    fn theme_list(&self, current: Option<String>) -> StepForm {
        let items = self
            .themes
            .themes()
            .map(|theme| {
                let appearance = match theme.appearance() {
                    Appearance::Light => "light",
                    Appearance::Dark => "dark",
                };
                let detail = match self.themes.origin(theme.name()) {
                    Some(ThemeOrigin::User) => format!("{appearance}, yours"),
                    _ => appearance.to_owned(),
                };
                let mut item = StepItem::new(theme.name(), theme.name());
                item.detail = Some(detail);
                item
            })
            .collect();
        StepForm::List {
            items,
            current,
            preview: true,
        }
    }

    /// The list's highlight moved to the Theme called `name`: the window
    /// shows it, and no worker hears of it.
    pub(super) fn theme_moved(&mut self, name: &str, surface: &mut dyn Surface) {
        if self
            .theme_pick
            .as_ref()
            .is_none_or(|pick| pick.chosen.is_some())
        {
            return;
        }
        let Some(theme) = self.themes.get(name).cloned() else {
            return;
        };
        if self.previewing.as_ref() != Some(&theme) {
            self.show_theme(&theme, surface);
            self.previewing = Some(theme);
        }
    }

    /// The picker closed without keeping a Theme: the kept one comes back.
    pub(super) fn theme_left(&mut self, surface: &mut dyn Surface) {
        self.theme_pick = None;
        self.end_preview(surface);
    }

    fn end_preview(&mut self, surface: &mut dyn Surface) {
        if self.previewing.take().is_some() {
            let kept = self.look.theme.clone();
            self.show_theme(&kept, surface);
        }
    }

    /// Esc on the second question: back to the list, the chosen Theme
    /// highlighted and still previewed. Whether it went back.
    pub(super) fn theme_back(&mut self, step: &Step, surface: &mut dyn Surface) -> bool {
        let Some(chosen) = self.theme_pick.as_mut().and_then(|pick| pick.chosen.take()) else {
            return false;
        };
        let form = self.theme_list(Some(chosen));
        let (list, picker) = Step::new(
            step.command.clone(),
            PROMPT,
            form,
            step.back_to.clone(),
            step.tab,
        );
        self.show_step(list, picker, surface);
        true
    }

    /// Enter: on the list, asks where to keep the Theme; on that question,
    /// keeps it there. An error keeps the question open.
    pub(super) fn theme_confirmed(
        &mut self,
        step: &Step,
        value: &str,
        surface: &mut dyn Surface,
    ) -> Result<(), String> {
        let Some(pick) = &self.theme_pick else {
            return Ok(());
        };
        let Some(chosen) = pick.chosen.clone() else {
            let Some(theme) = self.themes.get(value).cloned() else {
                return Err(format!("There is no Theme named {value} any more"));
            };
            self.theme_pick = Some(ThemePick {
                chosen: Some(theme.name().to_owned()),
            });
            // What the window shows while the question is asked.
            if theme != self.look.theme || self.previewing.is_some() {
                self.show_theme(&theme, surface);
                self.previewing = Some(theme.clone());
            }
            let (question, picker) = self.where_to_keep(step, theme.name());
            self.show_step(question, picker, surface);
            return Ok(());
        };
        let for_host = value == THIS_HOST;
        let Some(theme) = self.themes.get(&chosen).cloned() else {
            return Err(format!("There is no Theme named {chosen} any more"));
        };
        let Some(path) = self.config_path.clone() else {
            return Err("There is no config file to keep it in".to_owned());
        };
        let name = self.host().name.clone();
        let host = for_host.then_some(name.as_str());
        write_theme(&path, host, theme.name())?;
        self.theme_pick = None;
        if for_host {
            self.host_theme = Some(theme.name().to_owned());
        }
        // What the window keeps: the Theme, unless it was kept for all
        // Hosts and this Host has its own.
        let kept = if for_host || self.host_theme.is_none() {
            theme
        } else {
            self.look.theme.clone()
        };
        self.previewing = None;
        if kept == self.look.theme {
            self.show_theme(&kept, surface);
        } else {
            let mut look = self.look.clone();
            look.theme = kept;
            self.set_look(&look, surface);
        }
        self.requests.push(WindowRequest::ConfigSaved);
        Ok(())
    }

    /// The second question: for this Host or for all Hosts.
    fn where_to_keep(&self, step: &Step, theme: &str) -> (Step, ListPicker) {
        let host = &self.host().display_name();
        let mut this_host = StepItem::new("This Host", THIS_HOST);
        this_host.detail = Some(host.to_owned());
        let mut all_hosts = StepItem::new("All Hosts", ALL_HOSTS);
        if let Some(own) = &self.host_theme {
            all_hosts.detail = Some(format!("{host} keeps its own Theme, {own}"));
        }
        let current = match self.host_theme {
            Some(_) => THIS_HOST,
            None => ALL_HOSTS,
        };
        Step::new(
            step.command.clone(),
            format!("Keep {theme} for"),
            StepForm::List {
                items: vec![this_host, all_hosts],
                current: Some(current.to_owned()),
                preview: false,
            },
            step.back_to.clone(),
            step.tab,
        )
    }
}

/// Writes `theme` into the config file at `path`: in `host`'s entry
/// (made if missing), else at the top level.
fn write_theme(path: &Path, host: Option<&str>, theme: &str) -> Result<(), String> {
    let mut edit = ConfigEdit::open(path).map_err(|error| describe(&error))?;
    match host {
        Some(host) => edit.set(&["hosts", host, "theme"], theme),
        None => edit.set(&["theme"], theme),
    }
    edit.save().map_err(|error| describe(&error))
}

fn describe(error: &EditError) -> String {
    match error {
        EditError::Changed { .. } => {
            "The config file was changed meanwhile: press Enter again".to_owned()
        }
        error => error.to_string(),
    }
}
