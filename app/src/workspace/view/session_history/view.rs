//! The session history popover: Working and Done lists with open, archive and delete.

use std::path::PathBuf;

use chrono::{DateTime, Utc};
use pathfinder_color::ColorU;
use warp_core::ui::appearance::Appearance;
use warp_core::ui::icons::Icon;
use warp_core::ui::theme::color::internal_colors;
use warpui::elements::new_scrollable::{NewScrollable, SingleAxisConfig};
use warpui::elements::{
    Border, ChildView, ClippedScrollStateHandle, ConstrainedBox, Container, CornerRadius,
    CrossAxisAlignment, Dismiss, DispatchEventResult, Element, Empty, EventHandler, Fill, Flex,
    Hoverable, MainAxisAlignment, MainAxisSize, MouseStateHandle, ParentElement, Radius,
    Shrinkable, Text,
};
use warpui::fonts::{Properties, Weight};
use warpui::keymap::FixedBinding;
use warpui::keymap::macros::id;
use warpui::platform::Cursor;
use warpui::text_layout::ClipConfig;
use warpui::ui_components::components::{Coords, UiComponent, UiComponentStyles};
use warpui::{
    AppContext, Entity, EntityId, ModelHandle, SingletonEntity, TypedActionView, View, ViewContext,
    ViewHandle,
};

use super::actions::{
    CodexVerb, OpenPlan, can_archive_or_delete, codex_session_command, plan_open,
    trash_claude_session,
};
use super::model::SessionHistoryModel;
use super::records::{Grouped, LiveState, SessionAgent, SessionRecord, ViewOptions, group};
use crate::editor::{EditorView, Event as EditorEvent, SingleLineEditorOptions, TextOptions};
use crate::terminal::local_shell::LocalShellState;
use crate::ui_components::buttons::icon_button_with_color;
use crate::view_components::action_button::{ActionButton, DangerPrimaryTheme, NakedTheme};
use crate::workspace::WorkspaceAction;
use crate::workspace::tab_settings::TabSettings;
use settings::Setting as _;

const POPOVER_WIDTH: f32 = 380.;
const POPOVER_MAX_HEIGHT: f32 = 520.;
const MAX_ROWS: usize = 150;
const ROW_FONT_SIZE: f32 = 12.;
const META_FONT_SIZE: f32 = 11.;

#[derive(Clone, Debug)]
pub enum SessionHistoryViewEvent {
    Close,
    FocusPane(EntityId),
    OpenInNewTab { cwd: PathBuf, command: String },
    Toast(String),
}

#[derive(Clone, Debug)]
pub enum SessionHistoryViewAction {
    Dismiss,
    Close,
    Open(String),
    ToggleViewMenu,
    ToggleRowMenu(String),
    SetArchived { id: String, archived: bool },
    RequestDelete(String),
    ConfirmDelete,
    CancelDelete,
}

#[derive(Default)]
struct RowMouseStates {
    open: MouseStateHandle,
    menu: MouseStateHandle,
}

#[derive(Default)]
struct MouseStates {
    close: MouseStateHandle,
    view_menu: MouseStateHandle,
    view_options: [MouseStateHandle; 3],
    row_menu_items: [MouseStateHandle; 2],
    rows: Vec<RowMouseStates>,
}

pub struct SessionHistoryView {
    model: ModelHandle<SessionHistoryModel>,
    filter_editor: ViewHandle<EditorView>,
    filter: String,
    grouped: Grouped,
    scroll_state: ClippedScrollStateHandle,
    mouse_states: MouseStates,
    view_menu_open: bool,
    open_row_menu: Option<String>,
    pending_delete: Option<SessionRecord>,
    cancel_delete_button: ViewHandle<ActionButton>,
    confirm_delete_button: ViewHandle<ActionButton>,
}

impl Entity for SessionHistoryView {
    type Event = SessionHistoryViewEvent;
}

fn view_options(app: &AppContext) -> ViewOptions {
    let settings = TabSettings::as_ref(app);
    ViewOptions {
        show_archived: *settings.session_history_show_archived.value(),
        idle_in_working: *settings.session_history_idle_in_working.value(),
        group_by_project: *settings.session_history_group_by_project.value(),
    }
}

/// `now`, `1m`, `6h` or `2d`.
pub fn relative_age(updated_at: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let seconds = now.signed_duration_since(updated_at).num_seconds().max(0);
    match seconds {
        0..60 => "now".to_owned(),
        60..3600 => format!("{}m", seconds / 60),
        3600..86_400 => format!("{}h", seconds / 3600),
        _ => format!("{}d", seconds / 86_400),
    }
}

fn folder_name(record: &SessionRecord) -> String {
    record
        .cwd
        .as_deref()
        .and_then(|cwd| std::path::Path::new(cwd).file_name())
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

impl SessionHistoryView {
    pub fn init(app: &mut AppContext) {
        app.register_fixed_bindings([FixedBinding::new(
            "escape",
            SessionHistoryViewAction::Dismiss,
            id!(SessionHistoryView::ui_name()),
        )]);
    }

    pub fn new(ctx: &mut ViewContext<Self>) -> Self {
        let model = SessionHistoryModel::handle(ctx);
        ctx.subscribe_to_model(&model, |me, _, _, ctx| me.rebuild(ctx));
        ctx.subscribe_to_model(&TabSettings::handle(ctx), |me, _, _, ctx| me.rebuild(ctx));

        let filter_editor = ctx.add_view(|ctx| {
            let font_size = Appearance::as_ref(ctx).ui_font_size();
            let mut editor = EditorView::single_line(
                SingleLineEditorOptions {
                    text: TextOptions {
                        font_size_override: Some(font_size),
                        ..Default::default()
                    },
                    ..Default::default()
                },
                ctx,
            );
            editor.set_placeholder_text("Filter sessions", ctx);
            editor
        });
        ctx.subscribe_to_view(&filter_editor, |me, editor, event, ctx| {
            if let EditorEvent::Edited(_) = event {
                me.filter = editor.as_ref(ctx).buffer_text(ctx);
                me.rebuild(ctx);
            }
        });

        let cancel_delete_button = ctx.add_typed_action_view(|_| {
            ActionButton::new("Cancel", NakedTheme).on_click(|ctx| {
                ctx.dispatch_typed_action(SessionHistoryViewAction::CancelDelete);
            })
        });
        let confirm_delete_button = ctx.add_typed_action_view(|_| {
            ActionButton::new("Delete", DangerPrimaryTheme).on_click(|ctx| {
                ctx.dispatch_typed_action(SessionHistoryViewAction::ConfirmDelete);
            })
        });

        let mut view = Self {
            model,
            filter_editor,
            filter: String::new(),
            grouped: Grouped::default(),
            scroll_state: Default::default(),
            mouse_states: MouseStates::default(),
            view_menu_open: false,
            open_row_menu: None,
            pending_delete: None,
            cancel_delete_button,
            confirm_delete_button,
        };
        view.rebuild(ctx);
        view
    }

    /// Clears transient state each time the popover opens.
    pub fn reset_for_open(&mut self, ctx: &mut ViewContext<Self>) {
        self.view_menu_open = false;
        self.open_row_menu = None;
        self.pending_delete = None;
        self.filter.clear();
        self.filter_editor
            .update(ctx, |editor, ctx| editor.clear_buffer(ctx));
        self.rebuild(ctx);
    }

    fn rebuild(&mut self, ctx: &mut ViewContext<Self>) {
        let options = view_options(ctx);
        self.grouped = group(self.model.as_ref(ctx).records(), &self.filter, &options);
        self.grouped.working.truncate(MAX_ROWS);
        self.grouped
            .done
            .truncate(MAX_ROWS.saturating_sub(self.grouped.working.len()));
        let rows = self.grouped.working.len() + self.grouped.done.len();
        self.mouse_states
            .rows
            .resize_with(rows, RowMouseStates::default);
        ctx.notify();
    }

    fn find_record(&self, id: &str, ctx: &AppContext) -> Option<SessionRecord> {
        self.model
            .as_ref(ctx)
            .records()
            .iter()
            .find(|record| record.session_id == id)
            .cloned()
    }

    fn open(&mut self, id: &str, ctx: &mut ViewContext<Self>) {
        let Some(record) = self.find_record(id, ctx) else {
            return;
        };
        match plan_open(&record, |path| path.is_dir()) {
            Ok(OpenPlan::FocusPane(terminal_view_id)) => {
                ctx.emit(SessionHistoryViewEvent::FocusPane(terminal_view_id));
            }
            Ok(OpenPlan::NewTab { cwd, command }) => {
                ctx.emit(SessionHistoryViewEvent::OpenInNewTab { cwd, command });
            }
            Err(error) => ctx.emit(SessionHistoryViewEvent::Toast(error.to_string())),
        }
    }

    fn set_archived(&mut self, id: &str, archived: bool, ctx: &mut ViewContext<Self>) {
        let Some(record) = self.find_record(id, ctx) else {
            return;
        };
        if !can_archive_or_delete(&record) {
            return;
        }
        match record.agent {
            SessionAgent::Claude => {
                self.model.update(ctx, |model, ctx| {
                    model.set_archived_local(id, archived, ctx)
                });
            }
            SessionAgent::Codex => {
                let verb = if archived {
                    CodexVerb::Archive
                } else {
                    CodexVerb::Unarchive
                };
                self.run_codex(verb, record.session_id, ctx);
            }
        }
    }

    fn run_codex(&mut self, verb: CodexVerb, id: String, ctx: &mut ViewContext<Self>) {
        let path = LocalShellState::interactive_path_env_var(ctx);
        ctx.spawn(
            async move {
                let path = path.await;
                codex_session_command(verb, &id, path).await
            },
            |me, result, ctx| {
                if let Err(message) = result {
                    ctx.emit(SessionHistoryViewEvent::Toast(message));
                }
                me.model.update(ctx, |model, ctx| model.refresh(ctx));
            },
        );
    }

    fn delete(&mut self, record: SessionRecord, ctx: &mut ViewContext<Self>) {
        if !can_archive_or_delete(&record) {
            return;
        }
        match record.agent {
            SessionAgent::Claude => {
                let Some(transcript) = record.transcript_path else {
                    ctx.emit(SessionHistoryViewEvent::Toast(
                        "This session has no transcript file to delete".to_owned(),
                    ));
                    return;
                };
                ctx.spawn(
                    async move { trash_claude_session(&transcript) },
                    |me, result, ctx| {
                        if let Err(message) = result {
                            ctx.emit(SessionHistoryViewEvent::Toast(message));
                        }
                        me.model.update(ctx, |model, ctx| model.refresh(ctx));
                    },
                );
            }
            SessionAgent::Codex => self.run_codex(CodexVerb::Delete, record.session_id, ctx),
        }
    }
}

impl TypedActionView for SessionHistoryView {
    type Action = SessionHistoryViewAction;

    fn handle_action(&mut self, action: &Self::Action, ctx: &mut ViewContext<Self>) {
        match action {
            SessionHistoryViewAction::Dismiss => {
                if self.pending_delete.take().is_some() {
                    ctx.notify();
                } else {
                    ctx.emit(SessionHistoryViewEvent::Close);
                }
            }
            SessionHistoryViewAction::Close => ctx.emit(SessionHistoryViewEvent::Close),
            SessionHistoryViewAction::Open(id) => self.open(id, ctx),
            SessionHistoryViewAction::ToggleViewMenu => {
                self.view_menu_open = !self.view_menu_open;
                self.open_row_menu = None;
                ctx.notify();
            }
            SessionHistoryViewAction::ToggleRowMenu(id) => {
                self.open_row_menu = if self.open_row_menu.as_ref() == Some(id) {
                    None
                } else {
                    Some(id.clone())
                };
                self.view_menu_open = false;
                ctx.notify();
            }
            SessionHistoryViewAction::SetArchived { id, archived } => {
                self.open_row_menu = None;
                self.set_archived(id, *archived, ctx);
                ctx.notify();
            }
            SessionHistoryViewAction::RequestDelete(id) => {
                self.open_row_menu = None;
                self.pending_delete = self.find_record(id, ctx).filter(can_archive_or_delete);
                ctx.notify();
            }
            SessionHistoryViewAction::ConfirmDelete => {
                if let Some(record) = self.pending_delete.take() {
                    self.delete(record, ctx);
                }
                ctx.notify();
            }
            SessionHistoryViewAction::CancelDelete => {
                self.pending_delete = None;
                ctx.notify();
            }
        }
    }
}

impl View for SessionHistoryView {
    fn ui_name() -> &'static str {
        "SessionHistoryView"
    }

    fn render(&self, app: &AppContext) -> Box<dyn Element> {
        let appearance = Appearance::as_ref(app);
        let theme = appearance.theme();

        let mut column = Flex::column()
            .with_cross_axis_alignment(CrossAxisAlignment::Stretch)
            .with_main_axis_size(MainAxisSize::Min)
            .with_child(self.render_header(appearance));
        if self.pending_delete.is_some() {
            column.add_child(self.render_delete_confirm(appearance));
        } else {
            column.add_child(self.render_filter(appearance));
            if self.view_menu_open {
                column.add_child(self.render_view_menu(app, appearance));
            }
            column.add_child(Shrinkable::new(1., self.render_body(app, appearance)).finish());
        }

        let popup = Container::new(column.finish())
            .with_background(theme.surface_2())
            .with_border(Border::all(1.).with_border_color(theme.outline().into()))
            .with_corner_radius(CornerRadius::with_all(Radius::Pixels(6.)));
        let popup = EventHandler::new(popup.finish())
            .on_left_mouse_down(|_, _, _| DispatchEventResult::StopPropagation)
            .finish();

        Dismiss::new(
            ConstrainedBox::new(popup)
                .with_width(POPOVER_WIDTH)
                .with_max_height(POPOVER_MAX_HEIGHT)
                .finish(),
        )
        .on_dismiss(|ctx, _app| {
            ctx.dispatch_typed_action(SessionHistoryViewAction::Close);
        })
        .prevent_interaction_with_other_elements()
        .finish()
    }
}

impl SessionHistoryView {
    fn text(
        &self,
        text: impl Into<String>,
        size: f32,
        color: impl Into<ColorU>,
        appearance: &Appearance,
    ) -> Text {
        Text::new_inline(text.into(), appearance.ui_font_family(), size).with_color(color.into())
    }

    fn render_header(&self, appearance: &Appearance) -> Box<dyn Element> {
        let theme = appearance.theme();
        let title = self
            .text(
                "Sessions",
                14.,
                theme.main_text_color(theme.surface_2()),
                appearance,
            )
            .finish();
        let tooltip = appearance
            .ui_builder()
            .tool_tip("Close".to_owned())
            .build()
            .finish();
        let close = icon_button_with_color(
            appearance,
            Icon::X,
            false,
            self.mouse_states.close.clone(),
            theme.sub_text_color(theme.surface_2()),
        )
        .with_tooltip(move || tooltip)
        .build()
        .on_click(|ctx, _, _| ctx.dispatch_typed_action(SessionHistoryViewAction::Dismiss))
        .with_cursor(Cursor::PointingHand)
        .finish();
        Container::new(
            Flex::row()
                .with_cross_axis_alignment(CrossAxisAlignment::Center)
                .with_main_axis_alignment(MainAxisAlignment::SpaceBetween)
                .with_main_axis_size(MainAxisSize::Max)
                .with_child(title)
                .with_child(close)
                .finish(),
        )
        .with_padding_top(8.)
        .with_padding_bottom(4.)
        .with_horizontal_padding(12.)
        .finish()
    }

    fn render_filter(&self, appearance: &Appearance) -> Box<dyn Element> {
        let theme = appearance.theme();
        let search = appearance
            .ui_builder()
            .text_input(self.filter_editor.clone())
            .with_style(UiComponentStyles {
                padding: Some(Coords {
                    top: 5.,
                    bottom: 5.,
                    left: 10.,
                    right: 10.,
                }),
                background: Some(theme.surface_3().into()),
                ..Default::default()
            })
            .build()
            .finish();
        let tooltip = appearance
            .ui_builder()
            .tool_tip("View options".to_owned())
            .build()
            .finish();
        let view_button = icon_button_with_color(
            appearance,
            Icon::Sliders,
            self.view_menu_open,
            self.mouse_states.view_menu.clone(),
            theme.sub_text_color(theme.surface_2()),
        )
        .with_tooltip(move || tooltip)
        .build()
        .on_click(|ctx, _, _| ctx.dispatch_typed_action(SessionHistoryViewAction::ToggleViewMenu))
        .with_cursor(Cursor::PointingHand)
        .finish();
        Container::new(
            Flex::row()
                .with_cross_axis_alignment(CrossAxisAlignment::Center)
                .with_child(Shrinkable::new(1., search).finish())
                .with_child(Container::new(view_button).with_margin_left(6.).finish())
                .finish(),
        )
        .with_horizontal_padding(12.)
        .with_padding_bottom(8.)
        .finish()
    }

    /// A list of option rows; each entry is its label, whether it is checked, and its action.
    fn render_menu(
        &self,
        entries: Vec<(
            &'static str,
            bool,
            Option<WorkspaceAction>,
            Option<SessionHistoryViewAction>,
        )>,
        mouse_states: &[MouseStateHandle],
        appearance: &Appearance,
    ) -> Box<dyn Element> {
        let theme = appearance.theme();
        let mut menu = Flex::column();
        for ((label, checked, workspace_action, view_action), mouse_state) in
            entries.into_iter().zip(mouse_states)
        {
            let enabled = workspace_action.is_some() || view_action.is_some();
            let hoverable = Hoverable::new(mouse_state.clone(), move |state| {
                let background = if enabled && state.is_hovered() {
                    internal_colors::fg_overlay_2(theme).into()
                } else {
                    Fill::None
                };
                let color = if enabled {
                    theme.main_text_color(theme.surface_2())
                } else {
                    theme.hint_text_color(theme.surface_2())
                };
                let check: Box<dyn Element> = if checked {
                    ConstrainedBox::new(Icon::Check.to_warpui_icon(theme.accent()).finish())
                        .with_width(12.)
                        .with_height(12.)
                        .finish()
                } else {
                    ConstrainedBox::new(Empty::new().finish())
                        .with_width(12.)
                        .finish()
                };
                Container::new(
                    Flex::row()
                        .with_cross_axis_alignment(CrossAxisAlignment::Center)
                        .with_child(Container::new(check).with_margin_right(8.).finish())
                        .with_child(
                            Text::new_inline(
                                label.to_owned(),
                                appearance.ui_font_family(),
                                ROW_FONT_SIZE,
                            )
                            .with_color(color.into())
                            .finish(),
                        )
                        .finish(),
                )
                .with_horizontal_padding(8.)
                .with_vertical_padding(5.)
                .with_background(background)
                .with_corner_radius(CornerRadius::with_all(Radius::Pixels(4.)))
                .finish()
            });
            let hoverable = if enabled {
                hoverable
                    .with_cursor(Cursor::PointingHand)
                    .on_click(move |ctx, _, _| {
                        if let Some(action) = &workspace_action {
                            ctx.dispatch_typed_action(action.clone());
                        }
                        if let Some(action) = &view_action {
                            ctx.dispatch_typed_action(action.clone());
                        }
                    })
            } else {
                hoverable
            };
            menu.add_child(hoverable.finish());
        }
        Container::new(menu.finish())
            .with_uniform_padding(4.)
            .with_background(internal_colors::fg_overlay_1(theme))
            .with_corner_radius(CornerRadius::with_all(Radius::Pixels(6.)))
            .finish()
    }

    fn render_view_menu(&self, app: &AppContext, appearance: &Appearance) -> Box<dyn Element> {
        let options = view_options(app);
        let menu = self.render_menu(
            vec![
                (
                    "Show archived",
                    options.show_archived,
                    Some(WorkspaceAction::ToggleSessionHistoryShowArchived),
                    None,
                ),
                (
                    "Show idle running sessions in Working",
                    options.idle_in_working,
                    Some(WorkspaceAction::ToggleSessionHistoryIdleInWorking),
                    None,
                ),
                (
                    "Group by project",
                    options.group_by_project,
                    Some(WorkspaceAction::ToggleSessionHistoryGroupByProject),
                    None,
                ),
            ],
            &self.mouse_states.view_options,
            appearance,
        );
        Container::new(menu)
            .with_horizontal_padding(12.)
            .with_padding_bottom(8.)
            .finish()
    }

    fn render_message(&self, message: &str, appearance: &Appearance) -> Box<dyn Element> {
        let theme = appearance.theme();
        Container::new(
            self.text(
                message,
                ROW_FONT_SIZE + 1.,
                theme.sub_text_color(theme.surface_2()),
                appearance,
            )
            .finish(),
        )
        .with_uniform_padding(12.)
        .finish()
    }

    fn render_body(&self, app: &AppContext, appearance: &Appearance) -> Box<dyn Element> {
        let theme = appearance.theme();
        let mut list = Flex::column().with_cross_axis_alignment(CrossAxisAlignment::Stretch);
        if self.model.as_ref(app).is_indexing() {
            list.add_child(self.render_message("Indexing sessions…", appearance));
        }
        let now = Utc::now();
        let working = self.grouped.working.len();
        let total = working + self.grouped.done.len();
        if !self.grouped.working.is_empty() {
            list.add_child(self.render_section_title("Working", working, appearance));
            for (index, record) in self.grouped.working.iter().enumerate() {
                list.add_child(self.render_row(index, record, now, appearance));
            }
        }
        if !self.grouped.done.is_empty() {
            list.add_child(self.render_section_title("Done", self.grouped.done.len(), appearance));
            for (index, record) in self.grouped.done.iter().enumerate() {
                list.add_child(self.render_row(working + index, record, now, appearance));
            }
        }
        if total == 0 && !self.model.as_ref(app).is_indexing() {
            list.add_child(self.render_message("No sessions yet", appearance));
        }
        if total >= MAX_ROWS {
            list.add_child(
                Container::new(
                    self.text(
                        format!("Showing the first {MAX_ROWS} sessions. Filter to narrow down."),
                        META_FONT_SIZE,
                        theme.hint_text_color(theme.surface_2()),
                        appearance,
                    )
                    .finish(),
                )
                .with_uniform_padding(12.)
                .finish(),
            );
        }
        NewScrollable::vertical(
            SingleAxisConfig::Clipped {
                handle: self.scroll_state.clone(),
                child: Container::new(list.finish())
                    .with_padding_bottom(8.)
                    .finish(),
            },
            theme.nonactive_ui_detail().into(),
            theme.active_ui_detail().into(),
            Fill::None,
        )
        .finish()
    }

    fn render_section_title(
        &self,
        title: &str,
        count: usize,
        appearance: &Appearance,
    ) -> Box<dyn Element> {
        let theme = appearance.theme();
        Container::new(
            Text::new_inline(
                format!("{title} ({count})"),
                appearance.ui_font_family(),
                META_FONT_SIZE,
            )
            .with_style(Properties::default().weight(Weight::Bold))
            .with_color(theme.sub_text_color(theme.surface_2()).into())
            .finish(),
        )
        .with_padding_top(8.)
        .with_padding_bottom(4.)
        .with_horizontal_padding(12.)
        .finish()
    }

    fn render_row(
        &self,
        index: usize,
        record: &SessionRecord,
        now: DateTime<Utc>,
        appearance: &Appearance,
    ) -> Box<dyn Element> {
        let theme = appearance.theme();
        let Some(mouse_states) = self.mouse_states.rows.get(index) else {
            return Empty::new().finish();
        };
        let main_text = theme.main_text_color(theme.surface_2());
        let sub_text = theme.sub_text_color(theme.surface_2());
        let hint_text = theme.hint_text_color(theme.surface_2());

        let agent_icon = match record.agent {
            SessionAgent::Claude => Icon::ClaudeLogo,
            SessionAgent::Codex => Icon::OpenAILogo,
        };
        let is_live_idle = matches!(
            record.live,
            Some(LiveState::InWarpPane { busy: false, .. } | LiveState::Elsewhere { busy: false })
        );
        let mut meta = Flex::row().with_cross_axis_alignment(CrossAxisAlignment::Center);
        if is_live_idle {
            meta.add_child(
                Container::new(
                    ConstrainedBox::new(Empty::new().finish())
                        .with_width(6.)
                        .with_height(6.)
                        .finish(),
                )
                .with_background_color(theme.ui_green_color())
                .with_corner_radius(CornerRadius::with_all(Radius::Percentage(50.)))
                .with_margin_right(6.)
                .finish(),
            );
        }
        let folder = folder_name(record);
        let age = relative_age(record.updated_at, now);
        let meta_text = if folder.is_empty() {
            age
        } else {
            format!("{folder} · {age}")
        };
        meta.add_child(
            Text::new_inline(meta_text, appearance.ui_font_family(), META_FONT_SIZE)
                .with_color(hint_text.into())
                .finish(),
        );

        let id = record.session_id.clone();
        let title = record.title.clone();
        let content = Hoverable::new(mouse_states.open.clone(), move |state| {
            let background = if state.is_hovered() {
                internal_colors::fg_overlay_2(theme).into()
            } else {
                Fill::None
            };
            Container::new(
                Flex::row()
                    .with_cross_axis_alignment(CrossAxisAlignment::Center)
                    .with_child(
                        Container::new(
                            ConstrainedBox::new(agent_icon.to_warpui_icon(sub_text).finish())
                                .with_width(14.)
                                .with_height(14.)
                                .finish(),
                        )
                        .with_margin_right(8.)
                        .finish(),
                    )
                    .with_child(
                        Shrinkable::new(
                            1.,
                            Text::new_inline(title, appearance.ui_font_family(), ROW_FONT_SIZE)
                                .with_color(main_text.into())
                                .with_clip(ClipConfig::ellipsis())
                                .finish(),
                        )
                        .finish(),
                    )
                    .with_child(Container::new(meta.finish()).with_margin_left(8.).finish())
                    .finish(),
            )
            .with_vertical_padding(6.)
            .with_horizontal_padding(8.)
            .with_background(background)
            .with_corner_radius(CornerRadius::with_all(Radius::Pixels(4.)))
            .finish()
        })
        .with_cursor(Cursor::PointingHand)
        .on_click({
            let id = id.clone();
            move |ctx, _, _| ctx.dispatch_typed_action(SessionHistoryViewAction::Open(id.clone()))
        })
        .finish();

        let menu_open = self.open_row_menu.as_ref() == Some(&id);
        let menu_button = Hoverable::new(mouse_states.menu.clone(), move |state| {
            let color = if state.is_hovered() || menu_open {
                main_text
            } else {
                hint_text
            };
            Container::new(
                ConstrainedBox::new(Icon::DotsHorizontal.to_warpui_icon(color).finish())
                    .with_width(14.)
                    .with_height(14.)
                    .finish(),
            )
            .with_uniform_padding(6.)
            .finish()
        })
        .with_cursor(Cursor::PointingHand)
        .on_click({
            let id = id.clone();
            move |ctx, _, _| {
                ctx.dispatch_typed_action(SessionHistoryViewAction::ToggleRowMenu(id.clone()));
            }
        })
        .finish();

        let mut column = Flex::column().with_child(
            Container::new(
                Flex::row()
                    .with_cross_axis_alignment(CrossAxisAlignment::Center)
                    .with_child(Shrinkable::new(1., content).finish())
                    .with_child(menu_button)
                    .finish(),
            )
            .with_horizontal_padding(4.)
            .finish(),
        );
        if menu_open {
            let enabled = can_archive_or_delete(record);
            let archive = if record.archived {
                (
                    "Unarchive",
                    false,
                    None,
                    enabled.then(|| SessionHistoryViewAction::SetArchived {
                        id: id.clone(),
                        archived: false,
                    }),
                )
            } else {
                (
                    "Archive",
                    false,
                    None,
                    enabled.then(|| SessionHistoryViewAction::SetArchived {
                        id: id.clone(),
                        archived: true,
                    }),
                )
            };
            let delete = (
                "Delete",
                false,
                None,
                enabled.then(|| SessionHistoryViewAction::RequestDelete(id.clone())),
            );
            column.add_child(
                Container::new(self.render_menu(
                    vec![archive, delete],
                    &self.mouse_states.row_menu_items,
                    appearance,
                ))
                .with_horizontal_padding(12.)
                .with_padding_bottom(4.)
                .finish(),
            );
        }
        column.finish()
    }

    fn render_delete_confirm(&self, appearance: &Appearance) -> Box<dyn Element> {
        let theme = appearance.theme();
        let title = self
            .pending_delete
            .as_ref()
            .map(|record| record.title.clone())
            .unwrap_or_default();
        Container::new(
            Flex::column()
                .with_child(
                    self.text(
                        "Delete this session?",
                        14.,
                        theme.main_text_color(theme.surface_2()),
                        appearance,
                    )
                    .with_style(Properties::default().weight(Weight::Bold))
                    .finish(),
                )
                .with_child(
                    Container::new(
                        self.text(
                            title,
                            ROW_FONT_SIZE,
                            theme.sub_text_color(theme.surface_2()),
                            appearance,
                        )
                        .with_clip(ClipConfig::ellipsis())
                        .finish(),
                    )
                    .with_margin_top(4.)
                    .finish(),
                )
                .with_child(
                    Container::new(
                        Text::new(
                            "Claude sessions go to the Trash; Codex sessions are deleted with \
                             codex delete."
                                .to_owned(),
                            appearance.ui_font_family(),
                            ROW_FONT_SIZE,
                        )
                        .with_color(theme.sub_text_color(theme.surface_2()).into())
                        .finish(),
                    )
                    .with_margin_top(8.)
                    .finish(),
                )
                .with_child(
                    Container::new(
                        Flex::row()
                            .with_main_axis_alignment(MainAxisAlignment::End)
                            .with_main_axis_size(MainAxisSize::Max)
                            .with_child(
                                Container::new(ChildView::new(&self.cancel_delete_button).finish())
                                    .with_margin_right(8.)
                                    .finish(),
                            )
                            .with_child(ChildView::new(&self.confirm_delete_button).finish())
                            .finish(),
                    )
                    .with_margin_top(12.)
                    .finish(),
                )
                .finish(),
        )
        .with_uniform_padding(12.)
        .finish()
    }
}

#[cfg(test)]
#[path = "view_tests.rs"]
mod tests;
