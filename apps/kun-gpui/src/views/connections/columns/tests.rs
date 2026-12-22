use super::*;
use crate::app::ai_settings::AiProviders;
use crate::persistence::DesktopRuntime;
use gpui_kit::{ScrollDelta, TestAppContext, base::Root, point, size, test::TestWindowExt};
use kun_core::ConfigStore;

fn sample(id: &str, host: &str, port: i32, stamp: &str) -> Connection {
    Connection {
        id: id.to_owned(),
        name: id.to_owned(),
        username: "ops".into(),
        host: host.to_owned(),
        port,
        last_connected: stamp.to_owned(),
        protocol: "ssh".into(),
        ..Default::default()
    }
}

#[test]
fn table_sort_uses_numeric_addresses_real_ports_stable_ties_and_pinned_sections() {
    let mut rows = [
        sample("charlie", "192.0.2.101", 8320, "-"),
        sample("bravo", "192.0.2.9", 22, "2025-07-12 20:15"),
        sample("alpha", "192.0.2.20", 0, "2026-03-02 14:07"),
        sample("pinned", "192.0.2.240", 22, ""),
    ];
    rows[3].marks.pinned = true;
    let sorted = |cols: &Columns, rows: &[Connection]| {
        let mut result = marks::ordered(rows);
        cols.sort(&mut result, &["alpha".into()], rows, &Default::default());
        result.into_iter().map(|c| c.id.clone()).collect::<Vec<_>>()
    };
    let mut cols = Columns::default();
    let default_order = sorted(&cols, &rows);
    assert_eq!(default_order, ["pinned", "alpha", "bravo", "charlie"]);
    cols.cycle(Field::Name);
    assert_eq!(
        sorted(&cols, &rows),
        ["pinned", "alpha", "bravo", "charlie"]
    );
    cols.cycle(Field::Host);
    assert_eq!(
        sorted(&cols, &rows),
        ["pinned", "bravo", "alpha", "charlie"]
    );
    cols.cycle(Field::Host);
    assert_eq!(
        sorted(&cols, &rows),
        ["pinned", "charlie", "alpha", "bravo"]
    );
    cols.cycle(Field::Host);
    assert!(cols.is_manual());
    assert_eq!(sorted(&cols, &rows), default_order);
    cols.cycle(Field::Port);
    assert_eq!(
        sorted(&cols, &rows),
        ["pinned", "alpha", "bravo", "charlie"]
    );
    cols.cycle(Field::Status);
    assert_eq!(
        sorted(&cols, &rows),
        ["pinned", "alpha", "bravo", "charlie"]
    );
    cols.cycle(Field::Recent);
    assert_eq!(
        sorted(&cols, &rows),
        ["pinned", "alpha", "bravo", "charlie"]
    );
    cols.cycle(Field::Recent);
    assert_eq!(
        sorted(&cols, &rows),
        ["pinned", "bravo", "alpha", "charlie"]
    );
    cols.toggle(Field::Recent);
    assert!(cols.is_manual());
    assert_eq!(sorted(&cols, &rows), default_order);

    let mut fav_rows = rows.to_vec();
    let mut favorite = sample("favorite-old", "192.0.2.50", 22, "2024-01-01 00:00");
    favorite.marks.favorite = true;
    fav_rows.push(favorite);
    fav_rows.push(sample("em-dash", "192.0.2.60", 22, "—"));
    assert_eq!(
        sorted(&Columns::default(), &fav_rows),
        [
            "pinned",
            "favorite-old",
            "alpha",
            "bravo",
            "charlie",
            "em-dash"
        ]
    );
    let mut recent_cols = Columns::default();
    recent_cols.cycle(Field::Recent);
    assert_eq!(
        sorted(&recent_cols, &fav_rows),
        [
            "pinned",
            "alpha",
            "bravo",
            "favorite-old",
            "charlie",
            "em-dash"
        ]
    );
}

#[test]
fn preferences_roundtrip_and_clamp_unsafe_widths() {
    let mut cols = Columns {
        compact: true,
        ..Default::default()
    };
    let original = cols.min_width();
    cols.toggle(Field::Jump);
    cols.cycle(Field::Recent);
    assert_eq!(cols.min_width(), original - Field::Jump.default_width());
    cols.resize(Field::Name, 1000., 0.);
    assert_eq!(cols.width(Field::Name), 164.);
    assert_eq!(cols.width(Field::Tags), 128.);
    cols.resize(Field::Port, 1000., 10000.);
    assert_eq!(cols.width(Field::Port), 420.);
    let json = serde_json::to_string(&cols).unwrap();
    assert_eq!(serde_json::from_str::<Columns>(&json).unwrap(), cols);
    assert_eq!(
        serde_json::from_str::<Columns>("{}").unwrap(),
        Columns::default()
    );
    let bad = serde_json::from_str::<Columns>(r#"{"widths":{"name":1,"jump":65535}}"#).unwrap();
    assert_eq!(bad.width(Field::Name), 164.);
    assert_eq!(bad.width(Field::Jump), 600.);
}

#[gpui_kit::test]
fn resized_headers_stay_aligned_and_sorting_preserves_selected_ids(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let store = ConfigStore::at(dir.path().join("config.json"));
    for conn in [
        sample("alpha", "192.0.2.101", 8320, ""),
        Connection {
            name: "A long server alias ".repeat(7),
            ..sample("bravo", "192.0.2.9", 22, "")
        },
    ] {
        store.save_connection(conn).unwrap();
    }
    cx.update(|cx| {
        cx.set_global(DesktopRuntime::with_config(store));
        cx.set_global(AiProviders::default());
        gpui_kit::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut holder = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let app = cx.new(|cx| {
            let mut app = KunTerminalApp::new(None, None, window, cx);
            // Do not mount a real PTY before navigating to the connection table.
            app.open_ai_settings(window, cx);
            app
        });
        holder = Some(app.clone());
        Root::new(app, window, cx)
    });
    let app = holder.unwrap();
    cx.simulate_resize(size(px(1470.), px(810.)));
    let aligned = |window: &Window| {
        if let Some(tags_header) = window.try_find("connection-header-tags") {
            let tags_cell = window.find("connection-tags-alpha").bounds();
            assert!(
                (tags_header.bounds().left() - tags_cell.left()).abs() <= px(1.),
                "tags_header={:?}, tags_cell={tags_cell:?}",
                tags_header.bounds()
            );
            assert!(tags_header.bounds().bottom() <= tags_cell.top());
        }
        let header = window.find("connection-sort-port").bounds();
        let cell = window.find("connection-port-alpha").bounds();
        assert!(
            (header.left() - cell.left()).abs() <= px(1.),
            "header={header:?}, cell={cell:?}"
        );
        assert!(header.bottom() <= cell.top());
    };
    cx.update(|window, cx| {
        window.render_frame(cx);
        window.click("sidebar-nav-0", cx);
        window.render_frame(cx);
        aligned(window);
        let left = window.find("connection-open-alpha").bounds();
        assert!((left.size.height - px(65.)).abs() <= px(1.));
        assert!(
            left.right() < px(1310.),
            "row should fit the viewport, {left:?}"
        );
        assert!(left.top() < window.find("connection-open-bravo").bounds().top());
        window.click("connection-open-alpha", cx);
        window.click("connection-sort-host", cx);
        window.render_frame(cx);
        assert!(app.read(cx).connection_ui.selected.contains("alpha"));
        assert!(
            window.find("connection-open-bravo").bounds().top()
                < window.find("connection-open-alpha").bounds().top()
        );
        let grip = window.find("connection-resize-port").bounds().center();
        let before = window.find("connection-port-alpha").bounds();
        window.drag(grip, point(grip.x + px(43.), grip.y), cx);
        window.render_frame(cx);
        let after = window.find("connection-port-alpha").bounds();
        assert!(
            (after.size.width - before.size.width - px(43.)).abs() <= px(2.),
            "before={before:?},after={after:?}"
        );
        assert!((after.left() - before.left()).abs() <= px(1.));
        aligned(window);
        window.double_click("connection-resize-port", cx);
        window.render_frame(cx);
        assert_eq!(
            window.find("connection-port-alpha").bounds().size.width,
            before.size.width
        );
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.render_frame(cx);
        window.click("connections-columns", cx);
        window.render_frame(cx);
        assert_eq!(window.find_all("popup-menu").len(), 1);
        window.press("down", cx);
        window.press("enter", cx);
        window.render_frame(cx);
        assert!(app.read(cx).connection_ui.columns.compact);
        assert!(
            (window.find("connection-open-alpha").bounds().size.height - px(43.)).abs() <= px(1.)
        );
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.render_frame(cx);
        window.click("connections-columns", cx);
        window.render_frame(cx);
        assert_eq!(window.find_all("popup-menu").len(), 1);
        for _ in 0..4 {
            window.press("down", cx);
        }
        window.press("enter", cx);
        window.render_frame(cx);
        assert!(
            !app.read(cx).connection_ui.columns.visible(Field::Port),
            "{:?}",
            app.read(cx).connection_ui.columns
        );
        assert!(window.try_find("connection-sort-port").is_none());
        assert!(window.try_find("connection-port-alpha").is_none());
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.render_frame(cx);
        window.click("connections-columns", cx);
        window.render_frame(cx);
        assert_eq!(window.find_all("popup-menu").len(), 1);
        window.press("up", cx);
        window.press("enter", cx);
        window.render_frame(cx);
        assert_eq!(app.read(cx).connection_ui.columns, Columns::default());
        aligned(window);
        assert_eq!(
            cx.global::<DesktopRuntime>().columns(),
            app.read(cx).connection_ui.columns
        );
    });
    cx.simulate_resize(size(px(1010.), px(610.)));
    cx.update(|window, cx| {
        window.render_frame(cx);
        let x = window.find("connection-port-alpha").bounds().left();
        window.scroll(
            "connection-sort-port",
            ScrollDelta::Lines(point(-6., 0.)),
            cx,
        );
        window.render_frame(cx);
        assert!(window.find("connection-port-alpha").bounds().left() < x);
        aligned(window);
    });
}
