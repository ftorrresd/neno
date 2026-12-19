//! The title bar's layout and hit-testing: pure arithmetic on the window
//! width and scale factor, so pointer events can be routed without fonts
//! or a display.

use neno_render::ui::{GroupId, TabGroup, TabItem, TitleBar, TitleBarHit};

fn bar(tabs: usize) -> TitleBar {
    let mut bar = TitleBar::new("devbox");
    bar.set_tabs(
        (0..tabs as u64)
            .map(|id| TabItem::new(id, format!("tab {id}")))
            .collect(),
    );
    bar.set_active(Some(0));
    bar
}

#[test]
fn the_bar_is_38_logical_pixels_tall_at_every_scale() {
    let bar = bar(2);
    assert_eq!(bar.layout(800, 1.0).height(), 38);
    assert_eq!(bar.layout(1600, 2.0).height(), 76);
    assert_eq!(bar.layout(1200, 1.5).height(), 57);
}

#[test]
fn window_buttons_sit_at_the_right_edge() {
    let layout = bar(2).layout(800, 1.0);
    // Three 40 px buttons and 4 px of padding on the right.
    assert_eq!(layout.hit(790.0, 19.0), Some(TitleBarHit::Close));
    assert_eq!(layout.hit(756.0, 19.0), Some(TitleBarHit::Close));
    assert_eq!(layout.hit(740.0, 19.0), Some(TitleBarHit::Maximize));
    assert_eq!(layout.hit(700.0, 19.0), Some(TitleBarHit::Minimize));
    // Below the bar is not the bar.
    assert_eq!(layout.hit(790.0, 38.0), None);
}

#[test]
fn tabs_start_at_the_left_and_the_space_after_them_drags_the_window() {
    let layout = bar(3).layout(1000, 1.0);
    assert_eq!(layout.hit(10.0, 30.0), Some(TitleBarHit::Tab(0)));
    let tabs = layout.tabs();
    assert_eq!(tabs.len(), 3);
    // Tabs are as wide as they can be, up to 220 px each.
    assert!(tabs.iter().all(|t| t.rect.width == 220), "{tabs:?}");
    assert_eq!(
        layout.hit(6.0 + 220.0 + 10.0, 30.0),
        Some(TitleBarHit::Tab(1))
    );
    // After the last tab: the new-tab button, then its menu, then the drag area.
    let end = 6.0 + 3.0 * 220.0;
    assert_eq!(layout.hit(end + 15.0, 20.0), Some(TitleBarHit::NewTab));
    assert_eq!(
        layout.hit(end + 30.0 + 11.0, 20.0),
        Some(TitleBarHit::NewTabMenu)
    );
    assert_eq!(layout.hit(end + 100.0, 20.0), Some(TitleBarHit::DragArea));
    // The strip above the tabs drags too.
    assert_eq!(layout.hit(10.0, 3.0), Some(TitleBarHit::DragArea));
}

#[test]
fn each_tab_has_a_close_button_at_its_right_end() {
    let layout = bar(2).layout(1000, 1.0);
    let tab = layout.tabs()[1].clone();
    let close = tab.close;
    assert!(close.x > tab.rect.x + tab.rect.width / 2);
    let (cx, cy) = (close.x + close.width / 2, close.y + close.height / 2);
    assert_eq!(
        layout.hit(cx as f64, cy as f64),
        Some(TitleBarHit::TabClose(1))
    );
}

#[test]
fn many_tabs_share_the_width_down_to_a_minimum_then_overflow() {
    let layout = bar(6).layout(1000, 1.0);
    let widths: Vec<u32> = layout.tabs().iter().map(|t| t.rect.width).collect();
    assert_eq!(widths.len(), 6, "all six fit");
    assert!(
        widths.iter().all(|&w| (100..220).contains(&w)),
        "{widths:?}"
    );
    assert!(layout.scroll_left().is_none());

    let mut many = bar(30);
    many.set_active(Some(29));
    let layout = many.layout(1000, 1.0);
    assert!(layout.tabs().len() < 30);
    assert!(layout.tabs().iter().all(|t| t.rect.width >= 100));
    assert!(layout.scroll_left().is_some() && layout.scroll_right().is_some());
    // The active Tab is always among the visible ones.
    assert!(layout.tabs().iter().any(|t| t.id == 29));
    let left = layout.scroll_left().unwrap();
    assert_eq!(
        layout.hit(f64::from(left.x + 2), 30.0),
        Some(TitleBarHit::ScrollLeft)
    );
}

#[test]
fn scrolling_the_tabs_moves_the_visible_window_and_marks_hidden_alerts() {
    let mut bar = bar(30);
    bar.set_tabs(
        (0..30u64)
            .map(|id| TabItem::new(id, format!("tab {id}")).with_alert(id == 25))
            .collect(),
    );
    bar.set_active(Some(0));
    let layout = bar.layout(1000, 1.0);
    assert_eq!(layout.tabs()[0].id, 0);
    assert!(!layout.alert_hidden_left());
    assert!(layout.alert_hidden_right(), "Tab 25 is hidden on the right");

    bar.scroll_tabs(3, 1000, 1.0);
    let layout = bar.layout(1000, 1.0);
    assert_eq!(layout.tabs()[0].id, 3);
    // Scrolling never goes past either end.
    bar.scroll_tabs(-100, 1000, 1.0);
    assert_eq!(bar.layout(1000, 1.0).tabs()[0].id, 0);
    bar.scroll_tabs(100, 1000, 1.0);
    let layout = bar.layout(1000, 1.0);
    assert_eq!(layout.tabs().last().unwrap().id, 29);
    assert!(!layout.alert_hidden_right());

    // Activating a hidden Tab brings it back into view.
    bar.set_active(Some(1));
    assert!(bar.layout(1000, 1.0).tabs().iter().any(|t| t.id == 1));
}

#[test]
fn a_narrow_window_keeps_the_window_buttons_and_one_tab() {
    let layout = bar(4).layout(300, 1.0);
    assert_eq!(layout.hit(290.0, 19.0), Some(TitleBarHit::Close));
    assert!(!layout.tabs().is_empty());
    for tab in layout.tabs() {
        assert!(tab.rect.x + tab.rect.width <= 300 - 124, "{tab:?}");
    }
}

#[test]
fn hit_testing_scales_with_the_display() {
    let layout = bar(2).layout(1600, 2.0);
    assert_eq!(layout.hit(1580.0, 38.0), Some(TitleBarHit::Close));
    assert_eq!(layout.hit(20.0, 60.0), Some(TitleBarHit::Tab(0)));
    assert_eq!(layout.hit(20.0, 76.0), None);
}

#[test]
fn each_part_can_be_found_by_what_hits_it() {
    let layout = bar(40).layout(800, 1.0);
    for hit in [
        TitleBarHit::Close,
        TitleBarHit::NewTabMenu,
        TitleBarHit::ScrollRight,
        TitleBarHit::Tab(0),
        TitleBarHit::TabClose(0),
    ] {
        let r = layout.part(hit).unwrap();
        let (x, y) = (f64::from(r.x + r.width / 2), f64::from(r.y + r.height / 2));
        assert_eq!(layout.hit(x, y), Some(hit), "{hit:?}");
    }
    assert_eq!(
        layout.part(TitleBarHit::Tab(39)),
        None,
        "scrolled out of sight"
    );
}

/// Two Hosts' Tabs: devbox's 1 and 2, then lab's 3.
fn grouped() -> TitleBar {
    let mut bar = TitleBar::new("devbox");
    bar.set_groups(vec![
        TabGroup::new(1, "devbox"),
        TabGroup::new(2, "lab").with_status(Some("connecting".to_owned())),
    ]);
    bar.set_tabs(vec![
        TabItem::new(1, "build").in_group(1),
        TabItem::new(2, "logs").in_group(1),
        TabItem::new(3, "vim").in_group(2).with_alert(true),
    ]);
    bar.set_active(Some(1));
    bar
}

#[test]
fn each_hosts_tabs_follow_a_header_with_its_own_new_tab_button() {
    let layout = grouped().layout(1600, 1.0);
    let groups = layout.groups();
    assert_eq!(
        groups.iter().map(|g| g.id).collect::<Vec<_>>(),
        [GroupId(1), GroupId(2)]
    );
    let tabs = layout.tabs();
    // devbox's header, its two Tabs, lab's header, its Tab.
    assert_eq!(groups[0].rect.x, 6);
    assert_eq!(tabs[0].rect.x, groups[0].rect.x + groups[0].rect.width);
    assert_eq!(groups[1].rect.x, tabs[1].rect.x + tabs[1].rect.width);
    assert_eq!(tabs[2].rect.x, groups[1].rect.x + groups[1].rect.width);
    assert!(tabs.iter().all(|t| t.rect.width == 220), "{tabs:?}");
    for group in groups {
        let header = group.rect;
        assert_eq!(
            layout.hit(f64::from(header.x + 10), 30.0),
            Some(TitleBarHit::GroupHeader(group.id))
        );
        let plus = group.new_tab;
        assert!(header.x + header.width >= plus.x + plus.width);
        assert_eq!(
            layout.hit(f64::from(plus.x + plus.width / 2), 30.0),
            Some(TitleBarHit::GroupNewTab(group.id))
        );
        assert_eq!(layout.part(TitleBarHit::GroupNewTab(group.id)), Some(plus));
    }
    // The window's own new-tab buttons still follow the last Tab.
    let end = tabs[2].rect.x + tabs[2].rect.width;
    assert_eq!(
        layout.hit(f64::from(end + 15), 20.0),
        Some(TitleBarHit::NewTab)
    );
}

#[test]
fn a_header_shows_whether_any_of_its_tabs_has_an_alert() {
    let bar = grouped();
    assert!(!bar.group_alert(GroupId(1)));
    assert!(bar.group_alert(GroupId(2)));
}

#[test]
fn a_bar_without_groups_has_no_headers() {
    let layout = bar(3).layout(1000, 1.0);
    assert!(layout.groups().is_empty());
    assert_eq!(layout.tabs()[0].rect.x, 6);
}

#[test]
fn grouped_tabs_overflow_with_the_active_tab_and_its_header_in_view() {
    let mut bar = TitleBar::new("devbox");
    bar.set_groups(vec![TabGroup::new(1, "devbox"), TabGroup::new(2, "lab")]);
    bar.set_tabs(
        (0..20u64)
            .map(|id| TabItem::new(id, format!("tab {id}")).in_group(if id < 10 { 1 } else { 2 }))
            .collect(),
    );
    bar.set_active(Some(15));
    let layout = bar.layout(1000, 1.0);
    assert!(layout.scroll_left().is_some() && layout.scroll_right().is_some());
    let tabs = layout.tabs();
    assert!(tabs.iter().any(|t| t.id == 15));
    assert!(tabs.iter().all(|t| t.rect.width >= 100), "{tabs:?}");
    // The first visible Tab has its Host's header before it, whichever
    // Tab of its group it is.
    let first_group = if tabs[0].id < 10 {
        GroupId(1)
    } else {
        GroupId(2)
    };
    assert_eq!(layout.groups()[0].id, first_group);
    assert_eq!(
        layout.groups()[0].rect.x + layout.groups()[0].rect.width,
        tabs[0].rect.x
    );
    // Everything fits before the new-tab buttons.
    let last = tabs.last().unwrap().rect;
    let right = layout.scroll_right().unwrap();
    assert!(last.x + last.width <= right.x);
}

#[test]
fn headers_narrow_before_the_tabs_overflow() {
    let mut bar = TitleBar::new("devbox");
    bar.set_groups(vec![TabGroup::new(1, "devbox")]);
    bar.set_tabs(vec![TabItem::new(1, "build").in_group(1)]);
    bar.set_active(Some(1));
    // As narrow as a window gets with room for one Tab and its header.
    let layout = bar.layout(480, 1.0);
    assert!(layout.scroll_left().is_none(), "no overflow");
    let header = layout.groups()[0].rect;
    assert!((72..184).contains(&header.width), "{header:?}");
    assert!(layout.tabs()[0].rect.width >= 100);
    // With room, the header is as wide as it gets.
    let layout = bar.layout(1000, 1.0);
    assert_eq!(layout.groups()[0].rect.width, 184);
}

#[test]
fn a_header_reads_as_the_name_then_the_state() {
    assert_eq!(TabGroup::new(1, "lab").header(), "lab");
    let connecting = TabGroup::new(2, "db").with_status(Some("connecting".to_owned()));
    assert_eq!(connecting.header(), "db · connecting");
}
