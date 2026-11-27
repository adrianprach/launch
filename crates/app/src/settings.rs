use crate::Launcher;
use crate::theme::{Palette, blueprint_backdrop, palette, swatch_colors};
use launch_core::{ThemePreset, UserPrefs, save_prefs};
use rune::tok::{self, radius, space, type_};
use rune::{
    AppHandle, Cx, DisplayTarget, El, Family, OverlayPlacement, TextStyle, Tx, col, el, row,
    spacer, text,
};

pub struct SettingsState {
    pub app_count: usize,
    pub discovery_ms: f64,
    pub launcher: AppHandle<Launcher>,
    pub launcher_placement: OverlayPlacement,
    pub theme: ThemePreset,
    pub data_dir: std::path::PathBuf,
    pub persist_prefs: bool,
}

fn button(
    key: &'static str,
    label: &'static str,
    p: &Palette,
    f: impl Fn(&mut SettingsState, &mut Tx) + 'static,
) -> El {
    row()
        .key(key)
        .role("button")
        .label(label)
        .focusable(true)
        .h(30.0)
        .px(space::S3)
        .center()
        .radius(radius::MD)
        .fill(p.surface_alt)
        .hover(p.hover)
        .border(1.0, p.border)
        .on_press_tx(f)
        .child(text(label).font(type_::LABEL).color(p.text))
}

fn theme_card(preset: ThemePreset, active: bool, system_dark: bool, p: &Palette) -> El {
    let (sw_bg, sw_acc) = swatch_colors(preset, system_dark);
    let mode_tag = if active {
        "ACTIVE"
    } else if preset == ThemePreset::System {
        "AUTO"
    } else if palette(preset, false).dark {
        "DARK"
    } else {
        "LIGHT"
    };

    col()
        .key(preset.id())
        .role("button")
        .label(preset.label())
        .focusable(true)
        .grow(1.0)
        .min_w(0.0)
        .py(9.0)
        .px(6.0)
        .gap(5.0)
        .items_center()
        .radius(6.0)
        .fill(if active { p.accent_fill } else { p.bg })
        .border(
            if active { 1.5 } else { 1.0 },
            if active { p.accent_border } else { p.border },
        )
        .hover(if active { p.accent_fill } else { p.hover })
        .on_press_tx(move |st: &mut SettingsState, tx| {
            st.theme = preset;
            tx.color_motion(tok::motion::CALM);
            if st.persist_prefs {
                let _ = save_prefs(&st.data_dir, &UserPrefs { theme: preset });
            }
            st.launcher.update(move |launcher, l_tx| {
                launcher.set_theme_from_settings(preset, l_tx);
            });
        })
        .child(
            el().w(34.0)
                .h(18.0)
                .radius(4.0)
                .fill(sw_bg)
                .border(1.0, if active { p.accent } else { p.border_strong })
                .center()
                .child(el().w(14.0).h(6.0).radius(2.0).fill(sw_acc)),
        )
        .child(
            text(preset.label())
                .font(TextStyle::new(11.5, 600.0))
                .color(if active { p.accent_text } else { p.text }),
        )
        .child(
            text(mode_tag)
                .font(
                    TextStyle::new(9.5, 600.0)
                        .family(Family::SystemMono)
                        .tracking(0.3),
                )
                .color(if active { p.accent_text } else { p.text_muted }),
        )
}

pub fn settings_view(s: &SettingsState, cx: &mut Cx<SettingsState>) -> El {
    let system_dark = cx.system_dark();
    let p = palette(s.theme, system_dark);
    let mono_sm = TextStyle::new(10.5, 600.0).family(Family::SystemMono);

    let mut theme_row = row().key("theme-picker").w_full().gap(8.0);
    for preset in ThemePreset::ALL {
        theme_row = theme_row.child(theme_card(preset, s.theme == preset, system_dark, &p));
    }

    let content = col()
        .w_full()
        .h_full()
        .padding(20.0)
        .gap(12.0)
        .child(
            row()
                .w_full()
                .center_y()
                .child(
                    text("Launch Settings")
                        .key("settings-title")
                        .role("heading")
                        .font(TextStyle::new(16.0, 600.0))
                        .color(p.text),
                )
                .child(spacer())
                .child(
                    el().px(7.0)
                        .py(3.0)
                        .radius(4.0)
                        .fill(p.badge_bg)
                        .border(1.0, p.border)
                        .child(
                            text(format!("[{}]", s.theme.tag()))
                                .font(mono_sm)
                                .color(p.badge_fg),
                        ),
                ),
        )
        .child(
            col()
                .key("theme-card")
                .fill(p.surface)
                .border(1.0, p.border)
                .radius(8.0)
                .padding(14.0)
                .gap(10.0)
                .child(
                    row()
                        .w_full()
                        .center_y()
                        .child(
                            text("Theme Preset")
                                .font(TextStyle::new(13.0, 600.0))
                                .color(p.text),
                        )
                        .child(spacer())
                        .child(
                            text(s.theme.summary())
                                .font(mono_sm)
                                .color(p.text_muted),
                        ),
                )
                .child(theme_row)
                .child(
                    text("Live sync · Press Cmd+Shift+T anywhere or search \"theme\"")
                        .font(TextStyle::new(10.5, 500.0).family(Family::SystemMono))
                        .color(p.text_muted),
                ),
        )
        .child(
            col()
                .key("settings-card")
                .fill(p.surface)
                .border(1.0, p.border)
                .radius(8.0)
                .padding(14.0)
                .gap(6.0)
                .child(
                    text("Global Shortcut: Option + Space (Alt+Space)")
                        .font(type_::BODY)
                        .color(p.text),
                )
                .child(
                    text(format!(
                        "Indexed Apps: {} ({:.2} ms discovery)",
                        s.app_count, s.discovery_ms
                    ))
                    .font(type_::BODY)
                    .color(p.text_muted),
                )
                .child(
                    text("Active Local Modules: Apps · Pure-Rust Calculator · Calendar & World Clock")
                        .font(type_::LABEL)
                        .color(p.text_muted)
                        .wrap(),
                )
                .child(
                    text("100% local · Zero child processes · Zero background network calls")
                        .font(type_::LABEL)
                        .color(p.text_faint),
                ),
        )
        .child(spacer())
        .child(
            row()
                .key("settings-actions")
                .gap(space::S2)
                .child(button("open-launcher", "Open Launcher", &p, |s, _| {
                    s.launcher
                        .place(DisplayTarget::UnderPointer, s.launcher_placement);
                    s.launcher.open();
                }))
                .child(spacer())
                .child(button("close-settings", "Close", &p, |_, tx| {
                    tx.close_window();
                }))
                .child(button("quit-app", "Quit Launch", &p, |_, tx| tx.quit())),
        );

    col()
        .key("settings-root")
        .w_full()
        .h_full()
        .fill(p.bg)
        .child(blueprint_backdrop(
            crate::SETTINGS_WIDTH,
            crate::SETTINGS_HEIGHT,
            &p,
        ))
        .child(content)
}
