use super::super::*;
use std::time::Duration;

/// The largest width and height a picture can take when fitted into a box:
/// `contain`. With `allow_upscale` false a smaller original keeps its natural
/// size instead of stretching to the box.
pub(crate) fn contain_size(
    natural_width: f32,
    natural_height: f32,
    max_width: f32,
    max_height: f32,
    allow_upscale: bool,
) -> (f32, f32) {
    if natural_width <= 0.0 || natural_height <= 0.0 || max_width <= 0.0 || max_height <= 0.0 {
        return (0.0, 0.0);
    }
    let mut scale = (max_width / natural_width).min(max_height / natural_height);
    if !allow_upscale {
        scale = scale.min(1.0);
    }
    (natural_width * scale, natural_height * scale)
}

/// A restrained height limit for an inline image relative to the window.
/// Large pictures are viewed in the lightbox; the body keeps them compact so
/// one image does not push the surrounding prose off screen.
pub(crate) fn inline_image_max_height() -> f32 {
    let height = anti_webui::core::tree::with_doc(|document| {
        document.scale.to_logical(document.viewport.height as f32)
    });
    if height.is_finite() && height > 0.0 {
        (height * 0.5).clamp(180.0, 400.0)
    } else {
        400.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AttachmentFeedback {
    Idle,
    Success,
    Failure,
}

fn set_attachment_feedback(
    feedback: Signal<AttachmentFeedback>,
    generation: Rc<Cell<u64>>,
    next: AttachmentFeedback,
) {
    let token = generation.get().wrapping_add(1);
    generation.set(token);
    if !feedback.is_alive() {
        return;
    }
    feedback.set(next);
    if next == AttachmentFeedback::Idle {
        return;
    }
    set_timeout(Duration::from_millis(1_500), move || {
        if generation.get() == token && feedback.is_alive() {
            feedback.set(AttachmentFeedback::Idle);
        }
    });
}

pub(crate) fn image_action_button(
    symbol: &'static icons::Symbol,
    label: &'static str,
    feedback: Signal<AttachmentFeedback>,
    action: impl Fn() + 'static,
) -> Div {
    div()
        .size(28.0_f32)
        .rounded(RADIUS_ICON)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .bg(SCRIM_POPOVER)
        .cursor(CursorIcon::Pointer)
        .hover(|style| style.bg(SURFACE_HOVER))
        .transition_of([Prop::Scale, Prop::Opacity], Transition::ms(160).ease_out())
        .dyn_style(move |mut style| {
            let (scale, opacity) = match feedback.get() {
                AttachmentFeedback::Idle => (1.0_f32, 1.0_f32),
                AttachmentFeedback::Success => (1.10_f32, 1.0_f32),
                AttachmentFeedback::Failure => (0.94_f32, 0.85_f32),
            };
            style.scale_x = Some(scale);
            style.scale_y = Some(scale);
            style.opacity = Some(opacity);
            style
        })
        .access(move |access| access.role(Role::Button).label(label))
        .on_click(move |event| {
            event.stop_propagation();
            action();
        })
        .child(dyn_view(move || match feedback.get() {
            AttachmentFeedback::Idle => icon(symbol, 14.0_f32).text_color(TEXT_MUTED).into_view(),
            AttachmentFeedback::Success => {
                icon(icons::CHECK, 14.0_f32).text_color(SUCCESS).into_view()
            }
            AttachmentFeedback::Failure => icon(icons::WARNING, 14.0_f32)
                .text_color(DANGER)
                .into_view(),
        }))
}

/// An attachment image is inline: no cap, no frame, no closing line. The
/// filename and actions are hidden until hover; a missing original shows the
/// filename and a quiet retry icon instead.
pub(crate) fn attachment_block_view(
    embed: &EmbedRef,
    content: &EmbedContent,
    resolver: Rc<dyn EmbedResolver>,
    breakout: Option<Signal<f32>>,
    path: &str,
    scroll: Option<NodeRef>,
) -> View {
    let (_sans, mono) = crate::fonts();
    let attachment = content.attachment.clone().unwrap_or_default();
    let name = if attachment.name.is_empty() {
        content.title.clone()
    } else {
        attachment.name.clone()
    };
    let Some(bytes) = attachment.bytes.clone() else {
        resolver.note_pending_attachment(path);
        return pending_attachment_view(embed, &name, mono, resolver, attachment.failure.as_ref());
    };
    let just_replaced_pending = resolver.take_pending_attachment(path);
    let is_image = attachment.media_type.starts_with("image/");
    if !is_image {
        return div()
            .w_full()
            .h(120.0_f32)
            .flex()
            .items_center()
            .justify_center()
            .bg(SURFACE)
            .rounded(RADIUS_CONTROL)
            .child(
                text(name)
                    .font_family(mono.as_str())
                    .text_size(TYPE_CAPTION)
                    .text_color(TEXT_MUTED),
            )
            .into_view();
    }
    let hovered = signal(false);
    let menu = signal(false);
    let menu_handle = MenuHandle::new(menu, resolver.clone());
    // The button feedback lives outside the hover `dyn_view`, so hiding and
    // showing the action row rebuilds the buttons without losing their state.
    let copy_feedback = signal(AttachmentFeedback::Idle);
    let copy_generation = Rc::new(Cell::new(0u64));
    let save_feedback = signal(AttachmentFeedback::Idle);
    let save_generation = Rc::new(Cell::new(0u64));
    let open_feedback = signal(AttachmentFeedback::Idle);
    let open_resolver = resolver.clone();
    let open_menu = menu_handle.clone();
    let open_name = name.clone();
    let open_bytes = bytes.clone();
    let open_width = attachment.width;
    let open_height = attachment.height;
    let media_type = attachment.media_type.clone();
    let natural = attachment
        .width
        .zip(attachment.height)
        .filter(|(width, height)| *width > 0 && *height > 0)
        .map(|(width, height)| (width as f32, height as f32));
    let available_width = signal(0.0_f32);
    let max_height = inline_image_max_height();
    let fitted = move || -> (f32, f32) {
        match natural {
            Some((width, height)) => {
                let available = {
                    let current = available_width.get();
                    if current > 0.0 { current } else { 800.0 }
                };
                contain_size(width, height, available, max_height, false)
            }
            None => (0.0, 0.0),
        }
    };
    let mut picture = img(ImageSource::Bytes(bytes.clone()))
        .rounded(RADIUS_CONTROL)
        .cursor(CursorIcon::Pointer)
        .on_click(move |event| {
            event.stop_propagation();
            open_menu.close();
            open_resolver.open_attachment(&open_name, &open_bytes, open_width, open_height);
        });
    if natural.is_some() {
        picture = picture.dyn_style(move |mut style| {
            let (width, height) = fitted();
            if width > 0.0 && height > 0.0 {
                style.width = Some(Length::Px(width));
                style.height = Some(Length::Px(height));
            } else {
                style.width = Some(Length::Percent(100.0));
            }
            style.max_width = Some(Length::Percent(100.0));
            style.max_height = Some(Length::Px(max_height));
            style.object_fit = Some(ObjectFit::Contain);
            style
        });
    } else {
        picture = picture
            .w_full()
            .max_h(max_height)
            .object_fit(ObjectFit::Contain)
            .aspect_ratio({
                let (width, height) = attachment.width.zip(attachment.height).unwrap_or((4, 3));
                width as f32 / height.max(1) as f32
            });
    }
    let chip_name = name.clone();
    let chip = dyn_view(move || {
        if !hovered.get() {
            return div().into_view();
        }
        div()
            .absolute()
            .left(16.0_f32)
            .bottom(16.0_f32)
            .h(24.0_f32)
            .flex()
            .items_center()
            .justify_center()
            .px(8.0_f32)
            .rounded(RADIUS_ICON)
            .bg(SCRIM_POPOVER)
            .child(
                text(chip_name.clone())
                    .font_family(mono.as_str())
                    .text_size(TYPE_LABEL)
                    .text_color(TEXT_MUTED),
            )
            .into_view()
    });
    let action_resolver = resolver.clone();
    let action_name = name.clone();
    let action_bytes = bytes.clone();
    let action_media_type = media_type.clone();
    let action_menu = menu_handle.clone();
    let actions = dyn_view(move || {
        if !hovered.get() && !action_menu.is_open() {
            return div().into_view();
        }
        let copy_resolver = action_resolver.clone();
        let copy_name = action_name.clone();
        let copy_bytes = action_bytes.clone();
        let copy_media_type = action_media_type.clone();
        let save_resolver = action_resolver.clone();
        let save_name = action_name.clone();
        let save_bytes = action_bytes.clone();
        let open_resolver = action_resolver.clone();
        let open_name = action_name.clone();
        let open_bytes = action_bytes.clone();
        let open_media_type = action_media_type.clone();
        let copy_menu = action_menu.clone();
        let save_menu = action_menu.clone();
        let external_menu = action_menu.clone();
        let copy_feedback_button = copy_feedback;
        let copy_generation_button = copy_generation.clone();
        let save_feedback_button = save_feedback;
        let save_generation_button = save_generation.clone();
        let open_feedback_button = open_feedback;
        div()
            .absolute()
            .right(12.0_f32)
            .top(12.0_f32)
            .flex()
            .flex_row()
            .gap(4.0_f32)
            .child(image_action_button(
                icons::CONTENT_COPY,
                "画像をコピー",
                copy_feedback_button,
                move || {
                    copy_menu.close();
                    match copy_resolver.copy_attachment(&copy_name, &copy_bytes, &copy_media_type) {
                        Ok(()) => set_attachment_feedback(
                            copy_feedback_button,
                            copy_generation_button.clone(),
                            AttachmentFeedback::Success,
                        ),
                        Err(_) => {
                            copy_resolver.notify("コピーできませんでした");
                            set_attachment_feedback(
                                copy_feedback_button,
                                copy_generation_button.clone(),
                                AttachmentFeedback::Failure,
                            );
                        }
                    }
                },
            ))
            .child(image_action_button(
                icons::DOWNLOAD,
                "名前を付けて保存",
                save_feedback_button,
                move || {
                    save_menu.close();
                    let notify_resolver = save_resolver.clone();
                    let done_generation = save_generation_button.clone();
                    let done: AttachmentSaveDone = Rc::new(move |outcome| match outcome {
                        Ok(Some(path)) => {
                            set_attachment_feedback(
                                save_feedback_button,
                                done_generation.clone(),
                                AttachmentFeedback::Success,
                            );
                            notify_resolver.notify(&format!("保存しました: {}", path.display()));
                        }
                        Ok(None) => {}
                        Err(_) => {
                            set_attachment_feedback(
                                save_feedback_button,
                                done_generation.clone(),
                                AttachmentFeedback::Failure,
                            );
                            notify_resolver.notify("保存できませんでした");
                        }
                    });
                    save_resolver.save_attachment(&save_name, &save_bytes, done);
                },
            ))
            .child(image_action_button(
                icons::OPEN_IN_NEW,
                "外部アプリで開く",
                open_feedback_button,
                move || {
                    external_menu.close();
                    open_resolver.open_attachment_external(
                        &open_name,
                        &open_bytes,
                        &open_media_type,
                    )
                },
            ))
            .into_view()
    });
    let context_menu = {
        let menu_resolver = resolver.clone();
        let menu_name = name.clone();
        let menu_bytes = bytes.clone();
        let menu_media_type = media_type.clone();
        let sans = crate::fonts().0.clone();
        let menu_handle = menu_handle.clone();
        dyn_view(move || {
            if !menu_handle.is_open() {
                return div().into_view();
            }
            div()
                .absolute()
                .right(8.0_f32)
                .top(46.0_f32)
                .z_index(30)
                .flex()
                .flex_col()
                .p(4.0_f32)
                .gap(2.0_f32)
                .bg(ELEVATED)
                .border(1.0_f32)
                .border_color(HAIRLINE)
                .rounded(RADIUS_CONTROL)
                .child(embed_menu_item("画像をコピー", sans.as_str(), {
                    let resolver = menu_resolver.clone();
                    let name = menu_name.clone();
                    let bytes = menu_bytes.clone();
                    let media_type = menu_media_type.clone();
                    let menu = menu_handle.clone();
                    move || {
                        menu.close();
                        match resolver.copy_attachment(&name, &bytes, &media_type) {
                            Ok(()) => resolver.notify("コピーしました"),
                            Err(_) => resolver.notify("コピーできませんでした"),
                        }
                    }
                }))
                .child(embed_menu_item("名前を付けて保存", sans.as_str(), {
                    let resolver = menu_resolver.clone();
                    let name = menu_name.clone();
                    let bytes = menu_bytes.clone();
                    let menu = menu_handle.clone();
                    move || {
                        menu.close();
                        let notify_resolver = resolver.clone();
                        let done: AttachmentSaveDone = Rc::new(move |outcome| match outcome {
                            Ok(Some(path)) => {
                                notify_resolver
                                    .notify(&format!("保存しました: {}", path.display()));
                            }
                            Ok(None) => {}
                            Err(_) => notify_resolver.notify("保存できませんでした"),
                        });
                        resolver.save_attachment(&name, &bytes, done);
                    }
                }))
                .child(embed_menu_item("外部アプリで開く", sans.as_str(), {
                    let resolver = menu_resolver.clone();
                    let name = menu_name.clone();
                    let bytes = menu_bytes.clone();
                    let media_type = menu_media_type.clone();
                    let menu = menu_handle.clone();
                    move || {
                        menu.close();
                        resolver.open_attachment_external(&name, &bytes, &media_type);
                    }
                }))
                .into_view()
        })
    };
    let mut inner = div()
        .relative()
        .flex_none()
        .dyn_style(move |mut style| {
            let (width, height) = fitted();
            if width > 0.0 && height > 0.0 {
                style.width = Some(Length::Px(width));
                style.height = Some(Length::Px(height));
            }
            style
        })
        .child(picture)
        .child(actions)
        .child(context_menu)
        .child(chip);
    if natural.is_none() {
        inner = inner.w_full();
    }
    let aux_menu = menu_handle.clone();
    let mut root = div()
        .on_resized(move |width, _| available_width.set_if_changed(width))
        .on_hover(move |value| hovered.set(value))
        .on_aux_click(move |event| {
            if matches!(event.button, Some(PointerButton::Secondary)) {
                event.stop_propagation();
                aux_menu.toggle();
            }
        })
        .child(inner);
    if just_replaced_pending && let Some(scroll) = scroll {
        let node = node_ref();
        let anchor_node = node;
        let corrected = std::rc::Rc::new(Cell::new(false));
        root = root.node_ref(node).on_resized(move |_, new_height| {
            if corrected.replace(true) {
                return;
            }
            let Some(top) = anchor_node.offset_in(scroll).map(|point| point.y) else {
                corrected.set(false);
                return;
            };
            let offset = scroll.scroll_offset();
            let delta = new_height - PENDING_ATTACHMENT_HEIGHT;
            if delta > 0.0 && top < offset.y {
                scroll.scroll_to(offset.x, offset.y + delta);
            }
        });
    }
    // An image wider than the 800px column breaks out into the free margin
    // (attachments.elyx) when the height cap still lets it fill that space.
    // When the height cap makes the fitted image narrower than the breakout
    // area, centering keeps it aligned with the 800px column instead of
    // pinning it to the breakout's left edge.
    let wide = attachment.width.is_some_and(|width| width > 800);
    if wide {
        breakout_root(root.flex().justify_center(), breakout).into_view()
    } else {
        root.w_full().into_view()
    }
}

/// Height of the compact pending attachment row. The resolved-image anchor
/// correction uses this to compute the height delta when the original arrives.
pub(crate) const PENDING_ATTACHMENT_HEIGHT: f32 = 48.0;

pub(crate) fn pending_attachment_view(
    embed: &EmbedRef,
    name: &str,
    mono: &str,
    resolver: Rc<dyn EmbedResolver>,
    failure: Option<&crate::source::AttachmentFailure>,
) -> View {
    let status = match failure {
        None => "同期待ち",
        Some(crate::source::AttachmentFailure::Missing(_)) => "見つかりません",
        Some(crate::source::AttachmentFailure::Unsupported(_)) => "未対応",
        Some(
            crate::source::AttachmentFailure::Unavailable(_)
            | crate::source::AttachmentFailure::Rejected(_),
        ) => "取得できません",
    };
    let retry_embed = embed.clone();
    let retry = div()
        .size(HIT_TARGET)
        .flex()
        .items_center()
        .justify_center()
        .rounded(RADIUS_ICON)
        .cursor(CursorIcon::Pointer)
        .hover(|style| style.bg(SURFACE_HOVER))
        .access(|access| access.role(Role::Button).label("再読み込み"))
        .on_click(move |event| {
            event.stop_propagation();
            resolver.retry_attachment(&retry_embed);
        })
        .child(icon(icons::REFRESH, 15.0_f32).text_color(TEXT_MUTED));
    div()
        .w_full()
        .h(PENDING_ATTACHMENT_HEIGHT)
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .px(12.0_f32)
        .bg(SURFACE_RAISED)
        .rounded(BLOCK_RADIUS)
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(8.0_f32)
                .min_w(0.0_f32)
                .child(icon(icons::PHOTO, 15.0_f32).text_color(TEXT_MUTED))
                .child(
                    text(name.to_owned())
                        .font_family(mono)
                        .text_size(TYPE_SMALL)
                        .text_color(TEXT_MUTED)
                        .max_w(560.0_f32),
                ),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(4.0_f32)
                .flex_none()
                .child(
                    text(status)
                        .font_family(crate::fonts().0.as_str())
                        .text_size(TYPE_CAPTION)
                        .text_color(TEXT_MUTED),
                )
                .child(retry),
        )
        .into_view()
}
