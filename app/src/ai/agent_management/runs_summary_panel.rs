//! Summary panel shown beside the Runs list on wide windows.

use pathfinder_color::ColorU;
use pathfinder_geometry::vector::vec2f;
use warp_core::ui::appearance::Appearance;
use warp_core::ui::theme::color::internal_colors;
use warpui::Element;
use warpui::elements::{
    Border, ChildAnchor, ConstrainedBox, Container, CornerRadius, CrossAxisAlignment, Empty,
    Expanded, Flex, Hoverable, MainAxisAlignment, MainAxisSize, MouseStateHandle,
    OffsetPositioning, ParentAnchor, ParentElement, ParentOffsetBounds, Percentage, Radius, Stack,
    Text,
};
use warpui::fonts::{Properties, Weight};
use warpui::ui_components::components::UiComponent;

use super::runs_summary::{
    DAILY_WINDOW_DAYS, DirectoryCount, RunsSummary, StatusBucket, directory_label,
};

/// Hover handles needed by the panel: one per day bar plus one per directory row.
pub const SUMMARY_MOUSE_STATE_COUNT: usize = DAILY_WINDOW_DAYS + 5;

const PANEL_PADDING: f32 = 16.;
const SECTION_SPACING: f32 = 16.;
const ROW_SPACING: f32 = 8.;
const CHART_HEIGHT: f32 = 64.;
const BAR_GAP: f32 = 2.;
const THIN_BAR_HEIGHT: f32 = 6.;
const STACKED_BAR_HEIGHT: f32 = 8.;
const LABEL_FONT_SIZE: f32 = 10.;
const BAR_RADIUS: f32 = 2.;

fn block(color: ColorU, height: f32, radius: f32) -> Box<dyn Element> {
    Container::new(
        ConstrainedBox::new(Empty::new().finish())
            .with_height(height)
            .finish(),
    )
    .with_background_color(color)
    .with_corner_radius(CornerRadius::with_all(Radius::Pixels(radius)))
    .finish()
}

fn section_title(text: &str, appearance: &Appearance) -> Box<dyn Element> {
    Text::new_inline(
        text.to_string(),
        appearance.ui_font_family(),
        appearance.ui_font_size(),
    )
    .with_style(Properties::default().weight(Weight::Semibold))
    .with_color(appearance.theme().nonactive_ui_text_color().into())
    .finish()
}

fn body_text(text: String, appearance: &Appearance) -> Box<dyn Element> {
    let theme = appearance.theme();
    Text::new_inline(text, appearance.ui_font_family(), appearance.ui_font_size())
        .with_color(theme.main_text_color(theme.background()).into())
        .finish()
}

fn small_label(text: String, appearance: &Appearance) -> Box<dyn Element> {
    let theme = appearance.theme();
    Text::new_inline(text, appearance.ui_font_family(), LABEL_FONT_SIZE)
        .with_color(theme.nonactive_ui_text_color().into())
        .finish()
}

fn with_tooltip(
    mouse_state: &MouseStateHandle,
    tooltip: String,
    appearance: &Appearance,
    child: impl FnOnce() -> Box<dyn Element>,
) -> Box<dyn Element> {
    Hoverable::new(mouse_state.clone(), |state| {
        let child = child();
        if !state.is_hovered() {
            return child;
        }
        let mut stack = Stack::new().with_child(child);
        stack.add_positioned_overlay_child(
            appearance.ui_builder().tool_tip(tooltip).build().finish(),
            OffsetPositioning::offset_from_parent(
                vec2f(0., -6.),
                ParentOffsetBounds::WindowByPosition,
                ParentAnchor::TopMiddle,
                ChildAnchor::BottomMiddle,
            ),
        );
        stack.finish()
    })
    .finish()
}

fn stat(value: usize, label: &str, appearance: &Appearance) -> Box<dyn Element> {
    let theme = appearance.theme();
    let number = Text::new_inline(
        value.to_string(),
        appearance.ui_font_family(),
        appearance.ui_font_size() * 1.8,
    )
    .with_style(Properties::default().weight(Weight::Semibold))
    .with_color(theme.main_text_color(theme.background()).into())
    .finish();
    Flex::column()
        .with_cross_axis_alignment(CrossAxisAlignment::Start)
        .with_child(number)
        .with_child(small_label(label.to_string(), appearance))
        .finish()
}

fn totals(summary: &RunsSummary, appearance: &Appearance) -> Box<dyn Element> {
    Flex::row()
        .with_main_axis_size(MainAxisSize::Max)
        .with_child(Expanded::new(1., stat(summary.total, "Total runs", appearance)).finish())
        .with_child(
            Expanded::new(1., stat(summary.last_7_days, "Last 7 days", appearance)).finish(),
        )
        .finish()
}

fn daily_chart(
    summary: &RunsSummary,
    mouse_states: &[MouseStateHandle],
    appearance: &Appearance,
) -> Box<dyn Element> {
    let theme = appearance.theme();
    let max = summary.daily.iter().map(|day| day.count).max().unwrap_or(0);
    let track = internal_colors::fg_overlay_2(theme).into_solid();
    let accent = theme.accent().into_solid();

    let mut bars = Flex::row()
        .with_main_axis_size(MainAxisSize::Max)
        .with_cross_axis_alignment(CrossAxisAlignment::End);
    for (day, mouse_state) in summary.daily.iter().zip(mouse_states) {
        let noun = if day.count == 1 { "run" } else { "runs" };
        let tooltip = format!("{}: {} {noun}", day.date.format("%a %b %-d"), day.count);
        let bar = with_tooltip(mouse_state, tooltip, appearance, || {
            let (height, color) = if day.count == 0 || max == 0 {
                (2., track)
            } else {
                (
                    (day.count as f32 / max as f32 * CHART_HEIGHT)
                        .max(3.)
                        .round(),
                    accent,
                )
            };
            Flex::column()
                .with_main_axis_size(MainAxisSize::Max)
                .with_main_axis_alignment(MainAxisAlignment::End)
                .with_child(block(color, height, BAR_RADIUS))
                .finish()
        });
        bars.add_child(
            Expanded::new(
                1.,
                Container::new(bar)
                    .with_horizontal_margin(BAR_GAP / 2.)
                    .finish(),
            )
            .finish(),
        );
    }

    let label_at = |index: usize| {
        summary
            .daily
            .get(index)
            .map(|day| small_label(day.date.format("%b %-d").to_string(), appearance))
    };
    let mut axis = Flex::row()
        .with_main_axis_size(MainAxisSize::Max)
        .with_main_axis_alignment(MainAxisAlignment::SpaceBetween);
    for label in [
        label_at(0),
        label_at(summary.daily.len() / 2),
        label_at(summary.daily.len().saturating_sub(1)),
    ]
    .into_iter()
    .flatten()
    {
        axis.add_child(label);
    }

    Flex::column()
        .with_spacing(ROW_SPACING / 2.)
        .with_child(
            ConstrainedBox::new(bars.finish())
                .with_height(CHART_HEIGHT)
                .finish(),
        )
        .with_child(axis.finish())
        .finish()
}

fn status_section(summary: &RunsSummary, appearance: &Appearance) -> Box<dyn Element> {
    let theme = appearance.theme();
    let color_for = |bucket: StatusBucket| {
        bucket
            .representative_status()
            .status_icon_and_color(theme)
            .1
    };

    let mut stacked = Flex::row().with_main_axis_size(MainAxisSize::Max);
    for (bucket, count) in &summary.statuses {
        stacked.add_child(
            Expanded::new(
                *count as f32,
                block(color_for(*bucket), STACKED_BAR_HEIGHT, 0.),
            )
            .finish(),
        );
    }
    let stacked = Container::new(stacked.finish())
        .with_corner_radius(CornerRadius::with_all(Radius::Pixels(BAR_RADIUS)))
        .finish();

    let mut legend = Flex::column().with_spacing(ROW_SPACING / 2.);
    for (bucket, count) in &summary.statuses {
        let swatch = ConstrainedBox::new(block(color_for(*bucket), 8., 4.))
            .with_width(8.)
            .finish();
        legend.add_child(
            Flex::row()
                .with_main_axis_size(MainAxisSize::Max)
                .with_cross_axis_alignment(CrossAxisAlignment::Center)
                .with_spacing(8.)
                .with_child(swatch)
                .with_child(
                    Expanded::new(1., body_text(bucket.label().to_string(), appearance)).finish(),
                )
                .with_child(body_text(count.to_string(), appearance))
                .finish(),
        );
    }

    Flex::column()
        .with_spacing(ROW_SPACING)
        .with_child(stacked)
        .with_child(legend.finish())
        .finish()
}

fn directory_row(
    directory: &DirectoryCount,
    max_count: usize,
    mouse_state: &MouseStateHandle,
    appearance: &Appearance,
) -> Box<dyn Element> {
    let theme = appearance.theme();
    let fraction = directory.count as f32 / max_count.max(1) as f32;
    let tooltip = directory.path.clone();
    with_tooltip(mouse_state, tooltip, appearance, || {
        let header = Flex::row()
            .with_main_axis_size(MainAxisSize::Max)
            .with_spacing(8.)
            .with_child(
                Expanded::new(
                    1.,
                    Text::new_inline(
                        directory_label(&directory.path).to_string(),
                        appearance.ui_font_family(),
                        appearance.ui_font_size(),
                    )
                    .with_color(theme.main_text_color(theme.background()).into())
                    .finish(),
                )
                .finish(),
            )
            .with_child(body_text(directory.count.to_string(), appearance))
            .finish();

        let track = internal_colors::fg_overlay_2(theme).into_solid();
        let bar = Stack::new()
            .with_child(block(track, THIN_BAR_HEIGHT, 3.))
            .with_child(
                Percentage::width(
                    fraction.clamp(0.02, 1.),
                    block(theme.accent().into_solid(), THIN_BAR_HEIGHT, 3.),
                )
                .finish(),
            )
            .finish();

        Flex::column()
            .with_spacing(4.)
            .with_child(header)
            .with_child(bar)
            .finish()
    })
}

fn directories_section(
    summary: &RunsSummary,
    mouse_states: &[MouseStateHandle],
    appearance: &Appearance,
) -> Box<dyn Element> {
    let max_count = summary
        .top_directories
        .first()
        .map_or(1, |directory| directory.count);
    let mut rows = Flex::column().with_spacing(ROW_SPACING + 2.);
    for (directory, mouse_state) in summary.top_directories.iter().zip(mouse_states) {
        rows.add_child(directory_row(directory, max_count, mouse_state, appearance));
    }
    rows.finish()
}

fn section(title: &str, body: Box<dyn Element>, appearance: &Appearance) -> Box<dyn Element> {
    Flex::column()
        .with_spacing(ROW_SPACING)
        .with_child(section_title(title, appearance))
        .with_child(body)
        .finish()
}

/// Renders `summary` as a card matching the run cards' surface and border.
/// `mouse_states` must hold [`SUMMARY_MOUSE_STATE_COUNT`] handles.
pub fn render_runs_summary(
    summary: &RunsSummary,
    mouse_states: &[MouseStateHandle],
    appearance: &Appearance,
) -> Box<dyn Element> {
    let theme = appearance.theme();
    let (day_states, directory_states) =
        mouse_states.split_at(DAILY_WINDOW_DAYS.min(mouse_states.len()));

    let mut content = Flex::column()
        .with_cross_axis_alignment(CrossAxisAlignment::Stretch)
        .with_spacing(SECTION_SPACING)
        .with_child(totals(summary, appearance))
        .with_child(section(
            "Runs per day",
            daily_chart(summary, day_states, appearance),
            appearance,
        ));
    if !summary.statuses.is_empty() {
        content.add_child(section(
            "Status",
            status_section(summary, appearance),
            appearance,
        ));
    }
    if !summary.top_directories.is_empty() {
        content.add_child(section(
            "Top directories",
            directories_section(summary, directory_states, appearance),
            appearance,
        ));
    }

    Container::new(content.finish())
        .with_background(internal_colors::fg_overlay_1(theme))
        .with_border(Border::all(1.).with_border_fill(internal_colors::fg_overlay_2(theme)))
        .with_uniform_padding(PANEL_PADDING)
        .with_corner_radius(CornerRadius::with_all(Radius::Pixels(4.)))
        .finish()
}
