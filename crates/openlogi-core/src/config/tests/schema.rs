//! Schema versions and the strictness of the current one.

use std::collections::BTreeSet;

use super::*;

#[test]
fn legacy_v8_macro_library_survives_upstream_migration() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let mut legacy = Config {
        schema_version: 8,
        ..Config::default()
    };
    let mut definition = crate::macros::MacroDefinition::example();
    definition.mode = crate::macros::MacroMode::Repeat(3);
    legacy
        .macros
        .library
        .insert("original-id".into(), definition);
    legacy
        .devices
        .entry("unit:test".into())
        .or_default()
        .bindings
        .insert(
            ButtonId::G4,
            Binding::Single(Action::RunMacro("original-id".into())),
        );
    fs::write(&path, toml::to_string(&legacy).unwrap()).unwrap();
    let (loaded, mut file) = ConfigFile::load_from_path(&path).unwrap();
    assert_eq!(loaded.schema_version, SCHEMA_VERSION);
    assert_eq!(loaded.macros, legacy.macros);
    assert_eq!(
        loaded.stored_bindings("unit:test"),
        legacy.stored_bindings("unit:test")
    );
    file.save(&loaded).unwrap();
    let reloaded = Config::load_from_path(&path).unwrap();
    assert_eq!(reloaded.macros, legacy.macros);
    assert_eq!(
        reloaded.stored_bindings("unit:test"),
        legacy.stored_bindings("unit:test")
    );
}

#[test]
fn deleting_macro_clears_wheel_hold_and_gshift_without_changing_other_actions() {
    use crate::binding::WheelHoldBinding;
    let mut config = Config::default();
    config
        .macros
        .library
        .insert("test".into(), crate::macros::MacroDefinition::example());
    let device = config.devices.entry("unit:test".into()).or_default();
    device.bindings.insert(
        ButtonId::Back,
        Binding::WheelHold(WheelHoldBinding::horizontal_scroll(Action::RunMacro(
            "test".into(),
        ))),
    );
    device
        .gshift_bindings
        .insert(ButtonId::G4, Action::RunMacro("test".into()));
    device.gshift_bindings.insert(ButtonId::G5, Action::Copy);
    config.delete_macro("test");
    assert_eq!(
        config.devices["unit:test"].gshift_bindings[&ButtonId::G4],
        Action::None
    );
    assert_eq!(
        config.devices["unit:test"].gshift_bindings[&ButtonId::G5],
        Action::Copy
    );
    assert_eq!(
        config.stored_bindings("unit:test")[&ButtonId::Back],
        Binding::WheelHold(WheelHoldBinding::horizontal_scroll(Action::None),)
    );
}

#[test]
fn deleting_macro_preserves_unrelated_long_press_action() {
    let mut config = Config::default();
    config
        .macros
        .library
        .insert("test".into(), crate::macros::MacroDefinition::example());
    let device = config.devices.entry("unit:test".into()).or_default();
    device.bindings.insert(
        ButtonId::G4,
        Binding::LongPress(crate::binding::LongPressBinding::new(
            Action::Copy,
            Action::RunMacro("test".into()),
        )),
    );
    config.delete_macro("test");
    assert!(config.macros.library.is_empty());
    assert_eq!(
        config.stored_bindings("unit:test")[&ButtonId::G4],
        Binding::LongPress(crate::binding::LongPressBinding::new(
            Action::Copy,
            Action::None
        ))
    );
}

#[test]
fn v7_migrates_to_empty_macro_library_without_changing_bindings() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    fs::write(
        &path,
        r#"schema_version = 7
[devices."unit:test".bindings]
Back = "Copy"
DpiToggle = { short = "ShowDesktop", long = "MissionControl" }
[keyboard.bindings]
"f1" = "Paste"
"#,
    )
    .unwrap();
    let migrated = Config::load_from_path(&path).unwrap();
    assert_eq!(migrated.schema_version, SCHEMA_VERSION);
    assert!(migrated.macros.library.is_empty());
    assert_eq!(
        migrated.stored_bindings("unit:test").get(&ButtonId::Back),
        Some(&Binding::Single(Action::Copy))
    );
    assert_eq!(
        migrated.keyboard.bindings.get(&"f1".parse().unwrap()),
        Some(&Action::Paste)
    );
    assert_eq!(
        migrated.macros.emergency_stop.to_string(),
        "control+option+f12"
    );
}

#[test]
fn macro_library_and_side_binding_survive_save_reload() {
    let mut config = Config::default();
    let mut definition = crate::macros::MacroDefinition::example();
    definition.mode = crate::macros::MacroMode::Repeat(3);
    config
        .macros
        .library
        .insert("example".into(), definition.clone());
    config
        .devices
        .entry("unit:test".into())
        .or_default()
        .bindings
        .insert(
            ButtonId::G4,
            Binding::Single(Action::RunMacro("example".into())),
        );
    let loaded = write_and_read(&config);
    assert_eq!(loaded.macros.library["example"], definition);
    assert_eq!(
        loaded.stored_bindings("unit:test")[&ButtonId::G4],
        Binding::Single(Action::RunMacro("example".into()))
    );
}

#[test]
fn rejects_newer_schema_version_but_accepts_v1() {
    // A future version is rejected loudly; the current and older versions
    // load (older ones migrate through the shim).
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("config.toml");
    let future = SCHEMA_VERSION + 1;
    fs::write(&path, format!("schema_version = {future}\n")).expect("write");
    let error = Config::load_from_path(&path).expect_err("next schema should fail");
    assert_matches!(
        error,
        ConfigError::UnsupportedSchemaVersion { found, .. } if found == future
    );

    fs::write(&path, "schema_version = 1\n").expect("write");
    assert!(
        Config::load_from_path(&path).is_ok(),
        "v1 should still load"
    );
}

#[test]
fn future_version_is_rejected_before_incompatible_fields_are_parsed() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("config.toml");
    fs::write(
        &path,
        "schema_version = 99\n[app_settings]\nthumbwheel_sensitivity = \"future\"\n",
    )
    .expect("write");
    assert_matches!(
        Config::load_from_path(&path).expect_err("future schema must fail by version"),
        ConfigError::UnsupportedSchemaVersion { found: 99, .. }
    );
}

#[test]
fn v9_without_disabled_keys_loads_and_a_save_stamps_the_current_schema() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("config.toml");
    fs::write(
        &path,
        "schema_version = 9\n[devices.keyboard]\nfn_lock = true\n",
    )
    .expect("write v9 config");

    let (mut config, mut file) = ConfigFile::load_from_path(&path).expect("load v9 config");
    assert_eq!(config.schema_version, SCHEMA_VERSION);
    assert_eq!(config.disabled_keys("keyboard"), None);

    let disabled_keys = BTreeSet::from([DisableKey::CapsLock, DisableKey::WindowsCommand]);
    config.set_disabled_keys("keyboard", disabled_keys.clone());
    file.save(&config).expect("save v10 config");

    let saved = fs::read_to_string(&path).expect("read saved config");
    assert!(
        saved.starts_with(&format!("schema_version = {SCHEMA_VERSION}\n")),
        "saved header: {saved}"
    );
    let reloaded = Config::load_from_path(&path).expect("reload v10 config");
    assert_eq!(reloaded.disabled_keys("keyboard"), Some(&disabled_keys));
}

#[test]
fn schema_version_zero_is_rejected() {
    let temp = tempfile::tempdir().expect("tempdir");
    let path = temp.path().join("config.toml");
    fs::write(&path, "schema_version = 0\n").expect("write config");

    assert!(matches!(
        Config::load_from_path(&path),
        Err(ConfigError::UnsupportedSchemaVersion { found: 0, .. })
    ));
}

#[test]
fn current_schema_rejects_unknown_and_obsolete_fields() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("config.toml");
    fs::write(
        &path,
        "schema_version = 6\n[app_settings]\nthumbwheel_sensitivty = 14\n",
    )
    .expect("write typo");
    assert_matches!(
        Config::load_from_path(&path).expect_err("typo must fail"),
        ConfigError::Parse { .. }
    );

    fs::write(
        &path,
        r#"schema_version = 6
[devices.mouse.identity]
display_name = "Mouse"
kind = "mouse"
capabilities = { buttons = true, pointer = true, lighting = false, scroll_inversion = false, typo = true }
"#,
    )
    .expect("write nested typo");
    assert_matches!(
        Config::load_from_path(&path).expect_err("nested typo must fail"),
        ConfigError::Parse { .. }
    );

    fs::write(
        &path,
        "schema_version = 6\n[devices.mouse]\ngesture_owner = \"Off\"\n",
    )
    .expect("write obsolete field");
    assert_matches!(
        Config::load_from_path(&path).expect_err("current-schema legacy field must fail"),
        ConfigError::ObsoleteField { .. }
    );
}

#[test]
fn persisted_numeric_contracts_reject_unsafe_values() {
    for body in [
        "schema_version = 6\n[app_settings]\nthumbwheel_sensitivity = 0\n",
        "schema_version = 6\n[app_settings]\nthumbwheel_sensitivity = 101\n",
        "schema_version = 6\n[app_settings]\nthumbwheel_sensitivity = -2147483648\n",
        "schema_version = 6\n[app_settings]\nvertical_scroll_sensitivity = 0\n",
        "schema_version = 6\n[app_settings]\nvertical_scroll_sensitivity = 101\n",
        "schema_version = 6\n[app_settings]\nvertical_scroll_sensitivity = -2147483648\n",
        "schema_version = 6\n[devices.mouse]\nthumbwheel_sensitivity = -1\n",
        "schema_version = 6\n[devices.mouse]\ndpi = 65536\n",
        "schema_version = 6\n[devices.mouse]\ndpi_presets = [800, 70000]\n",
    ] {
        assert!(toml::from_str::<Config>(body).is_err(), "accepted: {body}");
    }
}
