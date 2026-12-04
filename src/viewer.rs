//! The viewer: the selected file over the whole tab, opened and closed with Space. It shows what
//! the preview pane shows, larger, and follows the selection while it is open.

use gpui_kit::AnyElement;
use gpui_kit::AppContext as _;
use gpui_kit::Context;
use gpui_kit::InteractiveElement as _;
use gpui_kit::IntoElement;
use gpui_kit::ParentElement as _;
use gpui_kit::SharedString;
use gpui_kit::Styled as _;
use gpui_kit::Task;
use gpui_kit::UniformListScrollHandle;
use gpui_kit::Window;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Icon;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::StyledExt as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::h_flex;
use gpui_kit::component::v_flex;
use gpui_kit::div;
use gpui_kit::prelude::FluentBuilder as _;

use crate::actions::QuickLook;
use crate::archive::Entry;
use crate::archive_view::ArchiveView;
use crate::preview::Content;
use crate::preview::content_body;
use crate::preview::decode;
use crate::preview::picture;

/// Pictures in the viewer are scaled down to no wider or taller than this.
const VIEWER_SIDE: u32 = 4096;

pub struct Viewer {
    entry: Entry,
    content: Content,
    scroll: UniformListScrollHandle,
    /// Whether a picture is scaled to fit, rather than shown at its size and scrolled.
    fit: bool,
    /// Whether the viewer made the window fullscreen, and so undoes it when it closes.
    fullscreen: bool,
    _task: Option<Task<()>>,
}

impl ArchiveView {
    pub(crate) fn quick_look(
        &mut self,
        _: &QuickLook,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.viewer.is_some() {
            self.close_viewer(window, cx);
        } else if let Some(entry) = self.single_selected().filter(|entry| !entry.is_dir) {
            self.view(entry, window, cx);
        }
    }

    /// Shows the selected file instead, if the viewer is open and one file is selected.
    pub(crate) fn follow_viewer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(viewer) = &self.viewer else { return };
        let Some(entry) = self.single_selected().filter(|entry| !entry.is_dir) else { return };
        if entry.path != viewer.entry.path {
            self.view(entry, window, cx);
        }
    }

    fn view(&mut self, entry: Entry, window: &mut Window, cx: &mut Context<Self>) {
        let Some(node) = self.archive.vfs().resolve(&entry.path).cloned() else { return };
        let (fit, fullscreen) =
            self.viewer.as_ref().map_or((true, false), |v| (v.fit, v.fullscreen));
        let kind = entry.kind;
        let decoding = cx.background_spawn(async move { decode(&node, kind, VIEWER_SIDE) });
        let path = entry.path.clone();
        let task = cx.spawn_in(window, async move |this, cx| {
            let content = decoding.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.viewer.as_ref().is_some_and(|viewer| viewer.entry.path == path) {
                    this.set_viewer_content(content.into_content(), window, cx);
                }
            });
        });
        self.set_viewer_content(Content::Loading, window, cx);
        self.viewer = Some(Viewer {
            entry,
            content: Content::Loading,
            scroll: UniformListScrollHandle::new(),
            fit,
            fullscreen,
            _task: Some(task),
        });
        cx.notify();
    }

    /// Replaces what the viewer shows, giving the atlas back the space of a picture shown before.
    fn set_viewer_content(
        &mut self,
        content: Content,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(viewer) = &mut self.viewer else { return };
        if let Content::Image { image, .. } = std::mem::replace(&mut viewer.content, content) {
            cx.drop_image(image, Some(window));
        }
        cx.notify();
    }

    /// Closes the viewer; true if it was open.
    pub(crate) fn close_viewer(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.set_viewer_content(Content::Empty, window, cx);
        let Some(viewer) = self.viewer.take() else { return false };
        if viewer.fullscreen && window.is_fullscreen() {
            window.toggle_fullscreen();
        }
        cx.notify();
        true
    }

    fn toggle_fullscreen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(viewer) = &mut self.viewer {
            window.toggle_fullscreen();
            viewer.fullscreen = !viewer.fullscreen;
            cx.notify();
        }
    }

    pub(crate) fn render_viewer(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(viewer) = &self.viewer else { return div().into_any_element() };
        let theme = cx.theme();
        let entry = &viewer.entry;
        let details: Option<SharedString> = match &viewer.content {
            Content::Image { details, .. } => Some(details.clone()),
            _ => None,
        };
        let is_picture = matches!(viewer.content, Content::Image { .. });
        let fit = viewer.fit;

        let header = h_flex()
            .gap_2()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(theme.border)
            .child(Icon::new(entry.kind.icon()).text_color(entry.kind.color(cx)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_sm()
                    .font_semibold()
                    .text_ellipsis()
                    .overflow_hidden()
                    .child(entry.name.to_string()),
            )
            .children(
                details.map(|details| {
                    div().text_xs().text_color(theme.muted_foreground).child(details)
                }),
            )
            .when(is_picture, |this| {
                this.child(
                    Button::new("viewer-fit")
                        .ghost()
                        .small()
                        .label(if fit { "Actual size" } else { "Fit" })
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(viewer) = &mut this.viewer {
                                viewer.fit = !viewer.fit;
                                cx.notify();
                            }
                        })),
                )
            })
            .child(
                Button::new("viewer-fullscreen")
                    .ghost()
                    .small()
                    .icon(if viewer.fullscreen {
                        gpui_kit::assets::IconName::Minimize
                    } else {
                        gpui_kit::assets::IconName::Maximize
                    })
                    .tooltip(if viewer.fullscreen { "Leave full screen" } else { "Full screen" })
                    .on_click(
                        cx.listener(|this, _, window, cx| this.toggle_fullscreen(window, cx)),
                    ),
            )
            .child(
                Button::new("viewer-close")
                    .ghost()
                    .small()
                    .icon(gpui_kit::assets::IconName::X)
                    .tooltip("Close (Space or Esc)")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.close_viewer(window, cx);
                    })),
            );

        let body = match &viewer.content {
            Content::Image { image, size, .. } => div()
                .size_full()
                .p_3()
                .child(picture("viewer-picture", image, *size, fit, window, cx))
                .into_any_element(),
            content => content_body(content, "viewer-lines", &viewer.scroll, true, cx),
        };

        // Occluding keeps clicks from the list beneath, and on Windows from the title bar's
        // caption, which would take them for a drag of the window.
        v_flex()
            .id("viewer")
            .absolute()
            .inset_0()
            .occlude()
            .bg(crate::appearance::dialog_fill(cx))
            .child(header)
            .child(div().flex_1().min_h_0().child(body))
            .into_any_element()
    }
}
