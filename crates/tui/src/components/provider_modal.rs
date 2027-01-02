//! WHAT: 3-tab macOS Preferences `ProviderFormModal` with masked secrets and fixed alignment.
//! WHY:  Separates Basic, Device Identity, and Auth/Defaults cleanly with zero label drift.
//! FLOW: `ProviderFormState` -> Tab bar + aligned/scrollable rows + hints/errors + footer.

use app_domain::provider::SecretBackend;
use ratatui::layout::{Constraint, Layout, Position, Rect, Size};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;
use tui_scrollview::{ScrollView, ScrollViewState};

use crate::components::{centered_rect, render_sheet_block};
use crate::state::{AppState, ProviderFormField, ProviderFormState, ProviderFormTab};

const LABEL_WIDTH: u16 = 22;

pub fn render(frame: &mut Frame<'_>, area: Rect, state: &AppState, form: &ProviderFormState) {
    let theme = state.theme;
    let title = if form.edit_id.is_some() {
        " Edit Provider "
    } else {
        " Add Provider "
    };
    let rect = centered_rect(area, 86, 23);
    let inner = render_sheet_block(
        frame,
        rect,
        Span::styled(
            title,
            Style::new()
                .fg(theme.text_primary)
                .add_modifier(Modifier::BOLD),
        ),
        theme,
    );

    let [tabs_area, sep_area, fields_area, notes_area, footer_area] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(10),
        Constraint::Length(3),
        Constraint::Length(1),
    ])
    .areas(inner);

    render_tabs(frame, tabs_area, state, form.active_tab);
    frame.render_widget(
        Paragraph::new("─".repeat(usize::from(sep_area.width)))
            .style(Style::new().fg(theme.border_unfocused)),
        sep_area,
    );
    render_tab_fields(frame, fields_area, state, form);
    render_notes(frame, notes_area, state, form);

    frame.render_widget(
        Paragraph::new(
            " Tab Field · Ctrl+←/→ · Ctrl+R Reveal · Ctrl+X Clear · Ctrl+T Test · Ctrl+S Save",
        )
        .style(Style::new().fg(theme.text_muted)),
        footer_area,
    );
}

fn render_tabs(frame: &mut Frame<'_>, area: Rect, state: &AppState, active: ProviderFormTab) {
    let theme = state.theme;
    let mut spans = vec![Span::raw(" ")];
    for tab in ProviderFormTab::ALL {
        let style = theme.pill_style(tab == active);
        spans.push(Span::styled(format!(" {} ", tab.label()), style));
        spans.push(Span::raw("  "));
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), area);
    let hint = "[Ctrl+←/→ Tabs]";
    let w = u16::try_from(hint.chars().count()).unwrap_or(14);
    if area.width > w.saturating_add(4) {
        frame.render_widget(
            Paragraph::new(Span::styled(hint, Style::new().fg(theme.text_muted))),
            Rect::new(
                area.right().saturating_sub(w.saturating_add(1)),
                area.y,
                w,
                1,
            ),
        );
    }
}

fn render_tab_fields(
    frame: &mut Frame<'_>,
    area: Rect,
    state: &AppState,
    form: &ProviderFormState,
) {
    let fields = form.active_tab.fields();
    let total_h = u16::try_from(fields.len()).unwrap_or(12);
    if total_h > area.height {
        let mut sv = ScrollView::new(Size::new(area.width, total_h));
        let buf = sv.buf_mut();
        for (idx, &field) in fields.iter().enumerate() {
            let y = u16::try_from(idx).unwrap_or(0);
            render_row_into_buffer(
                buf,
                Rect::new(0, y, area.width.saturating_sub(1), 1),
                state,
                form,
                field,
            );
        }
        let mut sv_state = ScrollViewState::with_offset(Position::new(0, form.device_scroll));
        frame.render_stateful_widget(sv, area, &mut sv_state);
        return;
    }

    for (idx, &field) in fields.iter().enumerate() {
        let y = area.y.saturating_add(u16::try_from(idx).unwrap_or(0));
        render_field_row(
            frame,
            Rect::new(area.x, y, area.width, 1),
            state,
            form,
            field,
        );
    }
}

fn render_row_into_buffer(
    buf: &mut ratatui::buffer::Buffer,
    area: Rect,
    state: &AppState,
    form: &ProviderFormState,
    field: ProviderFormField,
) {
    use ratatui::widgets::Widget;
    let theme = state.theme;
    let active = form.focused_field == field;
    let [label_area, val_area] =
        Layout::horizontal([Constraint::Length(LABEL_WIDTH), Constraint::Min(12)]).areas(area);
    let label_style = if active {
        Style::new().fg(theme.accent).add_modifier(Modifier::BOLD)
    } else {
        Style::new().fg(theme.text_secondary)
    };
    Paragraph::new(field_label(field))
        .style(label_style)
        .render(label_area, buf);
    let bg = if active {
        theme.surface_subtle
    } else {
        theme.sheet_bg
    };
    let val_style = Style::new().fg(theme.text_primary).bg(bg);
    let text = format_scroll_row_value(form, field);
    Paragraph::new(text.0)
        .style(if text.1 {
            Style::new().fg(theme.text_muted).bg(bg)
        } else {
            val_style
        })
        .render(val_area, buf);
}

fn render_field_row(
    frame: &mut Frame<'_>,
    area: Rect,
    state: &AppState,
    form: &ProviderFormState,
    field: ProviderFormField,
) {
    let theme = state.theme;
    let active = form.focused_field == field;
    let [label_area, val_area] =
        Layout::horizontal([Constraint::Length(LABEL_WIDTH), Constraint::Min(16)]).areas(area);
    let label_style = if active {
        Style::new().fg(theme.accent).add_modifier(Modifier::BOLD)
    } else {
        Style::new().fg(theme.text_secondary)
    };
    frame.render_widget(
        Paragraph::new(field_label(field)).style(label_style),
        label_area,
    );

    let bg = if active {
        theme.surface_subtle
    } else {
        theme.sheet_bg
    };
    let val_style = Style::new().fg(theme.text_primary).bg(bg);
    if let Some((input, placeholder)) = textarea_and_placeholder(form, field) {
        draw_input(
            frame,
            val_area,
            input,
            &placeholder,
            active,
            val_style,
            theme.text_muted,
        );
    } else {
        let text = non_text_value(form, field);
        frame.render_widget(Paragraph::new(text).style(val_style), val_area);
    }
}

fn render_notes(frame: &mut Frame<'_>, area: Rect, state: &AppState, form: &ProviderFormState) {
    let theme = state.theme;
    let mut notes = Vec::new();
    if form.allow_insecure_http {
        notes.push(Line::from(Span::styled(
            " ▲ Warning: Plaintext HTTP sends portal traffic unencrypted.",
            Style::new().fg(theme.warning),
        )));
    }
    for err in form.validation_errors.iter().take(2) {
        notes.push(Line::from(Span::styled(
            format!(" ✗ {err}"),
            Style::new().fg(theme.danger),
        )));
    }
    if notes.len() < 3 {
        for hint in form.soft_hints.iter().take(3 - notes.len()) {
            notes.push(Line::from(Span::styled(
                format!(" ℹ {hint}"),
                Style::new().fg(theme.warning),
            )));
        }
    }
    frame.render_widget(Paragraph::new(notes), area);
}

const fn field_label(field: ProviderFormField) -> &'static str {
    match field {
        ProviderFormField::Name => " Name",
        ProviderFormField::PortalUrl => " Portal URL",
        ProviderFormField::Mac => " MAC Address",
        ProviderFormField::AllowInsecureHttp => " Allow Insecure HTTP",
        ProviderFormField::SecretBackend => " Secret Vault",
        ProviderFormField::DevicePreset => " Device Preset",
        ProviderFormField::StbType => " STB Type",
        ProviderFormField::SerialNumber => " Serial Number (SN)",
        ProviderFormField::DeviceId => " Device ID",
        ProviderFormField::DeviceId2 => " Device ID 2",
        ProviderFormField::Signature => " Signature",
        ProviderFormField::PortalUserAgent => " Portal User-Agent",
        ProviderFormField::XUserAgent => " X-User-Agent",
        ProviderFormField::MediaUserAgent => " Media User-Agent",
        ProviderFormField::FirmwareVer => " Firmware Ver",
        ProviderFormField::HwVersion => " HW Version",
        ProviderFormField::HwVersion2 => " HW Version 2",
        ProviderFormField::ImageVersion => " Image Version",
        ProviderFormField::ApiSignature => " API Signature",
        ProviderFormField::MediaReferer => " Media Referer",
        ProviderFormField::Username => " Username (opt)",
        ProviderFormField::Password => " Password (opt)",
        ProviderFormField::StbLang => " STB Locale",
        ProviderFormField::Timezone => " Timezone",
        ProviderFormField::ClientType => " Client Type",
        ProviderFormField::NumBanks => " Num Banks",
        ProviderFormField::VideoOut => " Video Out",
        ProviderFormField::Hd => " HD Enabled",
        ProviderFormField::Language => " Default Language",
        ProviderFormField::Quality => " Default Quality",
        ProviderFormField::MaxConnections => " Max Connections",
        ProviderFormField::MaxConcurrentJobs => " Max Concurrent Jobs",
        ProviderFormField::ChunkSizeMb => " Chunk Size (MiB)",
        ProviderFormField::OutputDir => " Output Directory",
    }
}

fn secret_placeholder(saved: bool, clear: bool, default_ph: &str) -> String {
    if clear {
        "[Will Clear on Save]".to_owned()
    } else if saved {
        "[Saved — leave blank to keep]".to_owned()
    } else {
        default_ph.to_owned()
    }
}

fn textarea_and_placeholder(
    form: &ProviderFormState,
    field: ProviderFormField,
) -> Option<(&ratatui_textarea::TextArea<'static>, String)> {
    let is_edit = form.edit_id.is_some();
    let res = match field {
        ProviderFormField::Name => (&form.name_input, "Living Room IPTV".to_owned()),
        ProviderFormField::PortalUrl => (
            &form.url_input,
            "https://portal.example.test/server/load.php".to_owned(),
        ),
        ProviderFormField::Mac => (
            &form.mac_input,
            secret_placeholder(is_edit, false, "00:1A:79:XX:XX:XX"),
        ),
        ProviderFormField::StbType => (
            &form.stb_type_input,
            form.device_preset.defaults().stb_type.to_owned(),
        ),
        ProviderFormField::SerialNumber => (
            &form.sn_input,
            secret_placeholder(
                form.saved_identity.has_serial_number,
                form.clear_sn,
                "Optional SN (omit if unused)",
            ),
        ),
        ProviderFormField::DeviceId => (
            &form.device_id_input,
            secret_placeholder(
                form.saved_identity.has_device_id,
                form.clear_device_id,
                "Optional 64-hex Device ID",
            ),
        ),
        ProviderFormField::DeviceId2 => (
            &form.device_id2_input,
            secret_placeholder(
                form.saved_identity.has_device_id2,
                form.clear_device_id2,
                "Optional 64-hex Device ID 2",
            ),
        ),
        ProviderFormField::Signature => (
            &form.signature_input,
            secret_placeholder(
                form.saved_identity.has_signature,
                form.clear_signature,
                "Optional 64-hex Signature",
            ),
        ),
        ProviderFormField::PortalUserAgent => (
            &form.portal_ua_input,
            "Preset default QtEmbedded UA".to_owned(),
        ),
        ProviderFormField::XUserAgent => {
            (&form.x_ua_input, "Inherits Portal User-Agent".to_owned())
        }
        ProviderFormField::MediaUserAgent => (&form.media_ua_input, "KSPlayer".to_owned()),
        ProviderFormField::FirmwareVer => (
            &form.firmware_ver_input,
            "Preset default firmware".to_owned(),
        ),
        ProviderFormField::HwVersion => (&form.hw_version_input, "1.7-BD-00".to_owned()),
        ProviderFormField::HwVersion2 => (
            &form.hw_version2_input,
            "Optional (omit if unused)".to_owned(),
        ),
        ProviderFormField::ImageVersion => (&form.image_version_input, "218".to_owned()),
        ProviderFormField::ApiSignature => (
            &form.api_signature_input,
            "Optional (omit if unused)".to_owned(),
        ),
        ProviderFormField::MediaReferer => (
            &form.media_referer_input,
            "Optional HTTP/HTTPS Referer".to_owned(),
        ),
        ProviderFormField::Username => (&form.username_input, "Optional username".to_owned()),
        ProviderFormField::Password => (
            &form.password_input,
            secret_placeholder(
                form.saved_has_password,
                form.clear_password,
                "Optional portal password",
            ),
        ),
        ProviderFormField::StbLang => (&form.stb_lang_input, "en_US@rg=dezzzz".to_owned()),
        ProviderFormField::Timezone => (&form.timezone_input, "Europe/Berlin".to_owned()),
        ProviderFormField::ClientType => (&form.client_type_input, "STB".to_owned()),
        ProviderFormField::NumBanks => (&form.num_banks_input, "2".to_owned()),
        ProviderFormField::VideoOut => (&form.video_out_input, "hdmi".to_owned()),
        ProviderFormField::Language => (&form.language_input, "English".to_owned()),
        ProviderFormField::OutputDir => (
            &form.output_dir_input,
            "Default Downloads directory".to_owned(),
        ),
        _ => return None,
    };
    Some(res)
}

fn format_scroll_row_value(form: &ProviderFormState, field: ProviderFormField) -> (String, bool) {
    if let Some((input, placeholder)) = textarea_and_placeholder(form, field) {
        let raw = crate::state::text_val(input);
        if raw.is_empty() {
            return (placeholder, true);
        }
        let is_masked = form.device_secrets_masked
            && matches!(
                field,
                ProviderFormField::SerialNumber
                    | ProviderFormField::DeviceId
                    | ProviderFormField::DeviceId2
                    | ProviderFormField::Signature
            );
        let display = if is_masked {
            "●".repeat(raw.chars().count())
        } else {
            raw.to_owned()
        };
        return (display, false);
    }
    (non_text_value(form, field), false)
}

fn non_text_value(form: &ProviderFormState, field: ProviderFormField) -> String {
    match field {
        ProviderFormField::AllowInsecureHttp => {
            if form.allow_insecure_http {
                "[x] Enabled".to_owned()
            } else {
                "[ ] Disabled".to_owned()
            }
        }
        ProviderFormField::Hd => {
            if form.hd {
                "[x] Enabled".to_owned()
            } else {
                "[ ] Disabled".to_owned()
            }
        }
        ProviderFormField::SecretBackend => match form.secret_backend {
            SecretBackend::Keyring => "OS Keychain (recommended)".to_owned(),
            SecretBackend::Memory => "Session RAM Only".to_owned(),
        },
        ProviderFormField::DevicePreset => {
            format!("{} (←/→ select, Enter apply)", form.device_preset.label())
        }
        ProviderFormField::Quality => format!("{}p (←/→)", form.quality),
        ProviderFormField::MaxConnections => format!("{} (1..=16, ←/→)", form.max_connections),
        ProviderFormField::MaxConcurrentJobs => {
            format!("{} (1..=4, ←/→; 1 safest)", form.max_concurrent_jobs)
        }
        ProviderFormField::ChunkSizeMb => format!("{} MiB (1..=16, ←/→)", form.chunk_size_mb),
        _ => String::new(),
    }
}

fn draw_input(
    frame: &mut Frame<'_>,
    area: Rect,
    input: &ratatui_textarea::TextArea<'static>,
    placeholder: &str,
    active: bool,
    style: Style,
    placeholder_fg: Color,
) {
    if !active && input.is_empty() {
        frame.render_widget(
            Paragraph::new(placeholder).style(
                Style::new()
                    .fg(placeholder_fg)
                    .bg(style.bg.unwrap_or(Color::Reset)),
            ),
            area,
        );
        return;
    }
    let mut widget = input.clone();
    widget.set_style(style);
    widget.set_cursor_line_style(style);
    widget.set_placeholder_style(Style::new().fg(placeholder_fg));
    frame.render_widget(&widget, area);
}
