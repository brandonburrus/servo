use super::*;

#[test]
fn each_config_timing_names_itself() {
    assert_eq!(ConfigApply::Reload.as_str(), "after /reload");
    assert_eq!(ConfigApply::NextSession.as_str(), "next session");
    assert_eq!(ConfigApply::Restart.as_str(), "restart");
}

#[test]
fn the_latest_timing_is_the_largest() {
    let timings = [
        ConfigApply::NextSession,
        ConfigApply::Reload,
        ConfigApply::Restart,
    ];
    assert_eq!(timings.iter().max(), Some(&ConfigApply::Restart));
    assert!(ConfigApply::Reload < ConfigApply::NextSession);
}

#[test]
fn a_plugin_timing_maps_onto_the_config_one() {
    assert_eq!(ConfigApply::from(PluginApply::Reload), ConfigApply::Reload);
    assert_eq!(
        ConfigApply::from(PluginApply::NextSession),
        ConfigApply::NextSession
    );
}
