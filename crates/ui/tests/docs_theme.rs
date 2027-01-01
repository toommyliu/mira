use std::{fmt::Write as _, fs, path::Path};

use gpui::Hsla;
use mira_ui::Theme;

fn css_color(color: Hsla) -> String {
    let rgb = color.to_rgb();
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    let (r, g, b) = (byte(rgb.r), byte(rgb.g), byte(rgb.b));
    if rgb.a >= 1.0 {
        format!("#{r:02x}{g:02x}{b:02x}")
    } else {
        format!("rgb({r} {g} {b} / {})", (rgb.a * 1000.0).round() / 1000.0)
    }
}

fn roles(theme: &Theme) -> [(&'static str, Hsla); 33] {
    let &Theme {
        dark_mode: _,
        font_family: _,
        mono_family: _,
        typography: _,
        layout: _,
        radius: _,
        pointer_cursor: _,
        background,
        foreground,
        card,
        card_foreground,
        popover,
        popover_foreground,
        primary,
        primary_foreground,
        secondary,
        secondary_foreground,
        muted,
        muted_foreground,
        accent,
        accent_foreground,
        destructive,
        destructive_wash: _,
        warning,
        warning_wash: _,
        border,
        input,
        ring,
        frame,
        sidebar_foreground,
        sidebar_accent,
        sidebar_accent_foreground,
        sidebar_border,
        sidebar_ring,
    } = theme;
    [
        ("background", background),
        ("foreground", foreground),
        ("card", card),
        ("card-foreground", card_foreground),
        ("popover", popover),
        ("popover-foreground", popover_foreground),
        ("primary", primary),
        ("primary-foreground", primary_foreground),
        ("secondary", secondary),
        ("secondary-foreground", secondary_foreground),
        ("muted", muted),
        ("muted-foreground", muted_foreground),
        ("accent", accent),
        ("accent-foreground", accent_foreground),
        ("destructive", destructive),
        ("warning", warning),
        ("border", border),
        ("input", input),
        ("ring", ring),
        ("frame", frame),
        ("sidebar-foreground", sidebar_foreground),
        ("sidebar-accent", sidebar_accent),
        ("sidebar-accent-foreground", sidebar_accent_foreground),
        ("sidebar-border", sidebar_border),
        ("sidebar-ring", sidebar_ring),
        ("input-fill", theme.input_fill()),
        ("ghost-hover", theme.ghost_hover()),
        ("destructive-fill", theme.destructive_fill()),
        ("destructive-fill-hover", theme.destructive_fill_hover()),
        ("warning-fill", theme.warning_fill()),
        ("warning-dot", theme.warning_dot()),
        ("faint-foreground", theme.faint_foreground()),
        ("surface-edge", theme.surface_edge()),
    ]
}

fn theme_css() -> String {
    let (light, dark) = (Theme::light(), Theme::dark());
    let mut css = String::from(
        "/* Generated from crates/ui/src/theme.rs by `cargo test -p mira-ui --test docs_theme`. */\n:root {\n",
    );
    for ((name, light), (_, dark)) in roles(&light).into_iter().zip(roles(&dark)) {
        let (light, dark) = (css_color(light), css_color(dark));
        if light == dark {
            writeln!(css, "  --{name}: {light};").unwrap();
        } else {
            writeln!(css, "  --{name}: light-dark({light}, {dark});").unwrap();
        }
    }
    let layout = light.layout;
    let typography = light.typography;
    for size in [2, 4, 6, 8, 10, 12, 16, 24] {
        let space = layout.space(size as f32 / 4.0);
        writeln!(css, "  --space-{size}: {}px;", f32::from(space)).unwrap();
    }
    for (name, value) in [
        ("layout-unit", layout.unit),
        ("layout-control-xs", layout.control_xs),
        ("layout-control-sm", layout.control_sm),
        ("layout-control", layout.control),
        ("layout-control-lg", layout.control_lg),
        ("layout-cell-header", layout.cell_header),
        ("layout-check", layout.check),
        ("layout-check-mark", layout.check_mark),
        ("layout-chip", layout.chip),
        ("layout-track", layout.track),
        ("layout-thumb", layout.thumb),
        ("layout-chrome", layout.chrome),
        ("layout-toolbar", layout.toolbar),
        ("layout-sidebar", layout.sidebar),
        ("layout-inspector", layout.inspector),
        ("layout-compact-overlay", layout.compact_overlay),
        ("layout-overlay-max-width", layout.overlay_max_width),
        ("layout-split-forms", layout.split_forms),
        ("layout-split-packets", layout.split_packets),
        ("text-body", typography.body),
        ("text-secondary", typography.secondary),
        ("text-heading", typography.heading),
        ("text-mono", typography.mono),
        ("line-body", typography.body_line),
        ("line-secondary", typography.secondary_line),
        ("line-heading", typography.heading_line),
    ] {
        writeln!(css, "  --{name}: {}px;", f32::from(value)).unwrap();
    }
    let radius = light.radius;
    for (name, value) in [
        ("xs", radius.xs),
        ("tag", radius.tag),
        ("small", radius.small),
        ("control", radius.control),
        ("panel", radius.panel),
        ("dialog", radius.dialog),
    ] {
        writeln!(css, "  --radius-{name}: {}px;", f32::from(value)).unwrap();
    }
    css.push_str("}\n");
    css
}

#[test]
fn the_docs_site_paints_with_the_app_theme() {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/docs/src/styles/theme.css");
    let css = theme_css();
    if fs::read_to_string(&path).ok().as_deref() != Some(css.as_str()) {
        fs::write(&path, css).unwrap();
        panic!(
            "{} was out of date with the theme and has been rewritten. Commit it.",
            path.display()
        );
    }
}
