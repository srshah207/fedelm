//! WHAT: Providers tab, 3-tab Provider CRUD form modal, and 5-stage diagnostic reducer logic.
//! WHY:  Keeps masked secret editing, `SecretPatch` preservation, and cancellation cohesive.
//! FLOW: Key/Modal event -> Tab/Field/Validation update -> `PendingDraftEffect` + `Effect`.

use app_domain::provider::SecretBackend;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use uuid::Uuid;

use crate::action::{Effect, PendingDraftEffect};
use crate::input_adapter::crossterm_to_textarea_input;
use crate::state::{
    text_val, AppState, ModalState, ProviderFormField, ProviderFormState, ProviderFormTab,
    TestConnectionModalState, ToastLevel,
};

pub fn handle_providers_tab_key(state: &mut AppState, key: KeyEvent) -> Vec<Effect> {
    match key.code {
        KeyCode::Down | KeyCode::Char('j') => {
            if !state.providers.is_empty() {
                state.selected_provider_idx =
                    (state.selected_provider_idx + 1).min(state.providers.len() - 1);
            }
            Vec::new()
        }
        KeyCode::Up | KeyCode::Char('k') => {
            state.selected_provider_idx = state.selected_provider_idx.saturating_sub(1);
            Vec::new()
        }
        KeyCode::Char('n') => {
            state.modal = Some(ModalState::ProviderForm(Box::new(
                ProviderFormState::new_empty(),
            )));
            Vec::new()
        }
        KeyCode::Char('e') | KeyCode::Enter => {
            if let Some(provider) = state.providers.get(state.selected_provider_idx) {
                state.modal = Some(ModalState::ProviderForm(Box::new(
                    ProviderFormState::for_edit(provider),
                )));
            }
            Vec::new()
        }
        KeyCode::Char('t') => open_test_for_selected_provider(state),
        KeyCode::Char('u') => {
            if let Some(provider) = state.providers.get(state.selected_provider_idx) {
                return vec![Effect::ActivateProvider(provider.id)];
            }
            Vec::new()
        }
        KeyCode::Char('x') | KeyCode::Delete => {
            if let Some(provider) = state.providers.get(state.selected_provider_idx) {
                state.modal = Some(ModalState::ConfirmDeleteProvider {
                    id: provider.id,
                    name: provider.name.clone(),
                });
            }
            Vec::new()
        }
        _ => Vec::new(),
    }
}

pub fn open_test_for_selected_provider(state: &mut AppState) -> Vec<Effect> {
    let target = state
        .providers
        .get(state.selected_provider_idx)
        .or_else(|| state.active_provider());
    if let Some(provider) = target {
        let id = provider.id;
        let name = provider.name.clone();
        state.modal = Some(ModalState::TestConnection(Box::new(
            TestConnectionModalState::new(name),
        )));
        state
            .pending_drafts
            .push_back(PendingDraftEffect::TestSaved {
                provider_id: id,
                patch_override: None,
            });
        return vec![Effect::StartTestConnection {
            provider_id: Some(id),
        }];
    }
    state.push_toast(ToastLevel::Warning, "No provider configured yet");
    Vec::new()
}

pub fn handle_provider_form_key(
    state: &mut AppState,
    mut form: ProviderFormState,
    key: KeyEvent,
) -> Vec<Effect> {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    if key.code == KeyCode::Esc {
        return Vec::new();
    }
    if ctrl && key.code == KeyCode::Right {
        form.cycle_tab(true);
    } else if ctrl && key.code == KeyCode::Left {
        form.cycle_tab(false);
    } else if alt && key.code == KeyCode::Char('1') {
        form.set_tab(ProviderFormTab::Basic);
    } else if alt && key.code == KeyCode::Char('2') {
        form.set_tab(ProviderFormTab::DeviceIdentity);
    } else if alt && key.code == KeyCode::Char('3') {
        form.set_tab(ProviderFormTab::AuthAndDefaults);
    } else if ctrl && matches!(key.code, KeyCode::Char('r' | 'R')) {
        match form.focused_field {
            ProviderFormField::Password => form.toggle_password_reveal(),
            ProviderFormField::SerialNumber
            | ProviderFormField::DeviceId
            | ProviderFormField::DeviceId2
            | ProviderFormField::Signature => form.toggle_device_secrets_reveal(),
            _ => form.toggle_mac_reveal(),
        }
    } else if ctrl && matches!(key.code, KeyCode::Char('x' | 'X')) {
        form.clear_focused_optional_secret();
    } else if ctrl && matches!(key.code, KeyCode::Char('s' | 'S')) {
        return submit_provider_form(state, form);
    } else if ctrl && matches!(key.code, KeyCode::Char('t' | 'T')) {
        return test_provider_form(state, form);
    } else if key.code == KeyCode::Enter && form.focused_field == ProviderFormField::DevicePreset {
        form.apply_selected_preset_defaults();
    } else if key.code == KeyCode::Tab || key.code == KeyCode::Down {
        advance_field(&mut form, true);
    } else if key.code == KeyCode::BackTab || key.code == KeyCode::Up {
        advance_field(&mut form, false);
    } else if !handle_toggle_field(&mut form, key.code) {
        if let Some(area) = form.active_textarea_mut() {
            area.input(crossterm_to_textarea_input(key));
        }
        form.refresh_validation();
    }
    state.modal = Some(ModalState::ProviderForm(Box::new(form)));
    Vec::new()
}

fn submit_provider_form(state: &mut AppState, mut form: ProviderFormState) -> Vec<Effect> {
    form.refresh_validation();
    if !form.validation_errors.is_empty() {
        state.modal = Some(ModalState::ProviderForm(Box::new(form)));
        return Vec::new();
    }
    let draft_name = text_val(&form.name_input).trim().to_owned();
    let edit_id = form.edit_id;
    let pending = if let Some(id) = edit_id {
        let Some(patch) = form.to_patch() else {
            form.validation_errors
                .push("Invalid provider settings".to_owned());
            state.modal = Some(ModalState::ProviderForm(Box::new(form)));
            return Vec::new();
        };
        PendingDraftEffect::Update(id, patch)
    } else {
        let Some(draft) = form.to_draft() else {
            form.validation_errors
                .push("Invalid provider draft".to_owned());
            state.modal = Some(ModalState::ProviderForm(Box::new(form)));
            return Vec::new();
        };
        PendingDraftEffect::Create(draft)
    };
    state.pending_drafts.push_back(pending);
    vec![Effect::SaveProvider {
        draft_name,
        edit_id,
    }]
}

fn test_provider_form(state: &mut AppState, mut form: ProviderFormState) -> Vec<Effect> {
    form.refresh_validation();
    if !form.validation_errors.is_empty() {
        state.modal = Some(ModalState::ProviderForm(Box::new(form)));
        return Vec::new();
    }
    let name = text_val(&form.name_input).trim().to_owned();
    let edit_id = form.edit_id;
    let pending = if let Some(id) = edit_id {
        PendingDraftEffect::TestSaved {
            provider_id: id,
            patch_override: form.to_patch(),
        }
    } else if let Some(draft) = form.to_draft() {
        PendingDraftEffect::TestNew { draft }
    } else {
        form.validation_errors
            .push("Valid MAC address required to test new provider".to_owned());
        state.modal = Some(ModalState::ProviderForm(Box::new(form)));
        return Vec::new();
    };
    state.pending_drafts.push_back(pending);
    state.modal = Some(ModalState::TestConnection(Box::new(
        TestConnectionModalState::new(name),
    )));
    vec![Effect::StartTestConnection {
        provider_id: edit_id,
    }]
}

pub fn handle_test_conn_key(
    state: &mut AppState,
    modal: TestConnectionModalState,
    key: KeyEvent,
) -> Vec<Effect> {
    match key.code {
        KeyCode::Esc => vec![Effect::CancelTestConnection],
        KeyCode::Char('r') if modal.finished => open_test_for_selected_provider(state),
        _ => {
            state.modal = Some(ModalState::TestConnection(Box::new(modal)));
            Vec::new()
        }
    }
}

pub fn handle_confirm_delete_key(
    state: &mut AppState,
    id: Uuid,
    name: String,
    key: KeyEvent,
) -> Vec<Effect> {
    match key.code {
        KeyCode::Char('y' | 'Y') | KeyCode::Enter => vec![Effect::DeleteProvider(id)],
        KeyCode::Esc | KeyCode::Char('n' | 'N') => Vec::new(),
        _ => {
            state.modal = Some(ModalState::ConfirmDeleteProvider { id, name });
            Vec::new()
        }
    }
}

fn advance_field(form: &mut ProviderFormState, forward: bool) {
    let fields = form.active_tab.fields();
    let idx = fields
        .iter()
        .position(|&f| f == form.focused_field)
        .unwrap_or(0);
    let len = fields.len();
    let next = if forward {
        (idx + 1) % len
    } else {
        idx.checked_sub(1).unwrap_or(len - 1)
    };
    form.focused_field = fields[next];
    if fields.len() > 10 && next >= 8 {
        form.device_scroll = u16::try_from(next.saturating_sub(6)).unwrap_or(0);
    } else if fields.len() > 10 && next < 3 {
        form.device_scroll = 0;
    }
}

fn handle_toggle_field(form: &mut ProviderFormState, code: KeyCode) -> bool {
    match (form.focused_field, code) {
        (
            ProviderFormField::AllowInsecureHttp,
            KeyCode::Char(' ') | KeyCode::Left | KeyCode::Right,
        ) => {
            form.allow_insecure_http = !form.allow_insecure_http;
            form.refresh_validation();
            true
        }
        (ProviderFormField::Hd, KeyCode::Char(' ') | KeyCode::Left | KeyCode::Right) => {
            form.hd = !form.hd;
            true
        }
        (ProviderFormField::SecretBackend, KeyCode::Char(' ') | KeyCode::Left | KeyCode::Right) => {
            form.secret_backend = match form.secret_backend {
                SecretBackend::Keyring => SecretBackend::Memory,
                SecretBackend::Memory => SecretBackend::Keyring,
            };
            true
        }
        (ProviderFormField::DevicePreset, KeyCode::Left) => {
            form.cycle_preset(false);
            true
        }
        (ProviderFormField::DevicePreset, KeyCode::Right | KeyCode::Char(' ')) => {
            form.cycle_preset(true);
            true
        }
        (ProviderFormField::Quality, KeyCode::Left) => {
            form.cycle_quality(false);
            true
        }
        (ProviderFormField::Quality, KeyCode::Right | KeyCode::Char(' ')) => {
            form.cycle_quality(true);
            true
        }
        (ProviderFormField::MaxConnections, KeyCode::Left) => {
            form.max_connections = form.max_connections.saturating_sub(1).max(1);
            true
        }
        (ProviderFormField::MaxConnections, KeyCode::Right) => {
            form.max_connections = (form.max_connections + 1).min(16);
            true
        }
        (ProviderFormField::MaxConcurrentJobs, KeyCode::Left) => {
            form.max_concurrent_jobs = form.max_concurrent_jobs.saturating_sub(1).max(1);
            true
        }
        (ProviderFormField::MaxConcurrentJobs, KeyCode::Right) => {
            form.max_concurrent_jobs = (form.max_concurrent_jobs + 1).min(4);
            true
        }
        (ProviderFormField::ChunkSizeMb, KeyCode::Left) => {
            form.chunk_size_mb = form.chunk_size_mb.saturating_sub(1).max(1);
            true
        }
        (ProviderFormField::ChunkSizeMb, KeyCode::Right) => {
            form.chunk_size_mb = (form.chunk_size_mb + 1).min(16);
            true
        }
        _ => false,
    }
}
