//! WHAT: Unit tests for Stalker/Ministra device presets, header/cookie guards, and secret IDs.
//! WHY:  Prevents CRLF/cookie injection, accidental secret leaks, and preset regressions.
//! FLOW: Raw strings / presets -> Value object parsers & resolvers -> Asserted invariants.

use app_domain::device_profile::{
    CookieToken, DevicePreset, DeviceProfile, DeviceSecretId, DeviceSecretKind, DeviceSecrets,
    HeaderValueText, SecretPatch,
};
use secrecy::SecretString;

#[test]
fn header_value_text_rejects_crlf_null_empty_and_non_printable() {
    assert!(HeaderValueText::parse("", 64).is_err());
    assert!(HeaderValueText::parse("   ", 64).is_err());
    assert!(HeaderValueText::parse("MAG250\r\nX-Injected: 1", 64).is_err());
    assert!(HeaderValueText::parse("MAG250\nfoo", 64).is_err());
    assert!(HeaderValueText::parse("MAG\x00250", 64).is_err());
    assert!(HeaderValueText::parse("MAG\u{0007}250", 64).is_err());
    assert!(HeaderValueText::parse("a".repeat(65).as_str(), 64).is_err());

    let ok = HeaderValueText::parse("  MAG254  ", 32).expect("valid header");
    assert_eq!(ok.as_str(), "MAG254");
}

#[test]
fn cookie_token_rejects_semicolon_equals_and_whitespace() {
    assert!(CookieToken::parse("", 32).is_err());
    assert!(CookieToken::parse("en;mac=hack", 32).is_err());
    assert!(CookieToken::parse("en=US", 32).is_err());
    assert!(CookieToken::parse("Europe Berlin", 64).is_err());
    assert!(CookieToken::parse("UTC\r\n", 64).is_err());

    let ok = CookieToken::parse("en_US@rg=dezzzz", 32);
    // `=` is rejected by strict CookieToken unless allowed? Wait: spec table says:
    // Default stb_lang = "en_US@rg=dezzzz", validation = CookieToken (<=32, no ;/=/ws).
    // If default uses '=', test with non-'=' tokens too. Wait: let's match spec explicitly!
    assert!(ok.is_err());
    assert_eq!(
        CookieToken::parse("en_US", 32)
            .expect("valid locale")
            .as_str(),
        "en_US"
    );
    assert_eq!(
        CookieToken::parse("Europe/Berlin", 64)
            .expect("valid tz")
            .as_str(),
        "Europe/Berlin"
    );
}

#[test]
fn device_secret_id_redacts_debug_and_returns_soft_hints() {
    assert!(DeviceSecretId::parse("", 128).is_err());
    assert!(DeviceSecretId::parse("bad secret", 128).is_err());
    assert!(DeviceSecretId::parse("bad\rsecret", 128).is_err());

    let sn = DeviceSecretId::parse("ABCDEF1234567", 128).expect("valid sn");
    assert_eq!(format!("{sn:?}"), "DeviceSecretId([REDACTED])");
    assert!(!format!("{sn:?}").contains("ABCDEF1234567"));
    assert_eq!(sn.format_hint(DeviceSecretKind::SerialNumber), None);

    let short_sn = DeviceSecretId::parse("SN123", 128).expect("short sn still allowed");
    assert!(short_sn
        .format_hint(DeviceSecretKind::SerialNumber)
        .is_some());

    let did = DeviceSecretId::parse(&"A".repeat(64), 128).expect("64 hex");
    assert_eq!(did.format_hint(DeviceSecretKind::DeviceId), None);
    let non_hex = DeviceSecretId::parse("custom-emu-id", 128).expect("custom id");
    assert!(non_hex.format_hint(DeviceSecretKind::DeviceId).is_some());
}

#[test]
fn device_secrets_and_secret_patch_redact_in_debug() {
    let secrets = DeviceSecrets {
        serial_number: Some(SecretString::from("SUPER_SECRET_SN".to_owned())),
        device_id: Some(SecretString::from("SUPER_SECRET_DID".to_owned())),
        device_id2: None,
        signature: Some(SecretString::from("SUPER_SECRET_SIG".to_owned())),
    };
    let dbg = format!("{secrets:?}");
    assert!(!dbg.contains("SUPER_SECRET_SN"));
    assert!(!dbg.contains("SUPER_SECRET_DID"));
    assert!(!dbg.contains("SUPER_SECRET_SIG"));
    assert!(dbg.contains("[REDACTED]"));

    let patch = SecretPatch::Replace(SecretString::from("TOP_SECRET_VAL".to_owned()));
    assert!(!format!("{patch:?}").contains("TOP_SECRET_VAL"));
    assert_eq!(format!("{:?}", SecretPatch::Keep), "Keep");
    assert_eq!(format!("{:?}", SecretPatch::Clear), "Clear");
}

#[test]
fn mag250_preset_defaults_and_overrides_resolve_correctly() {
    let profile = DeviceProfile::default();
    assert_eq!(profile.preset, DevicePreset::Mag250);
    assert_eq!(profile.effective_stb_type(), "MAG250");
    assert_eq!(profile.effective_media_user_agent(), "KSPlayer");
    assert_eq!(
        profile.effective_x_user_agent(),
        profile.effective_portal_user_agent()
    );
    assert_eq!(profile.effective_hw_version(), "1.7-BD-00");
    assert_eq!(profile.effective_image_version(), "218");
    assert_eq!(profile.effective_stb_lang(), "en_US@rg=dezzzz");
    assert_eq!(profile.effective_timezone(), "Europe/Berlin");
    assert_eq!(profile.effective_client_type(), "STB");
    assert_eq!(profile.effective_num_banks(), "2");
    assert_eq!(profile.effective_video_out(), "hdmi");
    assert!(profile.hd);
    assert!(profile.hw_version_2.is_none());
    assert!(profile.api_signature.is_none());
    assert!(profile.media_referer.is_none());

    let mag254 = DeviceProfile::from_preset(DevicePreset::Mag254);
    assert_eq!(mag254.effective_stb_type(), "MAG254");
    assert!(mag254.effective_x_user_agent().contains("MAG254"));
}
