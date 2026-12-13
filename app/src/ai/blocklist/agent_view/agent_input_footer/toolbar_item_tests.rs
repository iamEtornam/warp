use super::*;

/// The File explorer chip is offered to the agent view toolbelt editor.
#[test]
fn file_explorer_is_offered_in_the_agent_view() {
    assert!(
        AgentToolbarItemKind::FileExplorer
            .available_in()
            .is_available_for_agent_view()
    );
    assert!(AgentToolbarItemKind::all_available().contains(&AgentToolbarItemKind::FileExplorer));
}

/// ...but it is opt-in, so it must stay out of the default agent view layout.
#[test]
fn file_explorer_is_not_an_agent_view_default() {
    assert!(!AgentToolbarItemKind::default_left().contains(&AgentToolbarItemKind::FileExplorer));
    assert!(!AgentToolbarItemKind::default_right().contains(&AgentToolbarItemKind::FileExplorer));
}

#[cfg(target_os = "macos")]
#[test]
fn local_only_cli_default_drops_diff_stats_and_keeps_share_session() {
    let _local_only = FeatureFlag::LocalOnlyNoAccount.override_enabled(true);
    let diff_stats = AgentToolbarItemKind::ContextChip(ContextChipKind::GitDiffStats);
    let left = AgentToolbarItemKind::cli_default_left();
    assert!(!left.contains(&diff_stats));
    assert!(left.contains(&AgentToolbarItemKind::ShareSession));
    assert!(AgentToolbarItemKind::all_available_for_cli_input().contains(&diff_stats));
}

#[test]
fn cli_default_keeps_diff_stats_without_local_only() {
    let _local_only = FeatureFlag::LocalOnlyNoAccount.override_enabled(false);
    assert!(
        AgentToolbarItemKind::cli_default_left().contains(&AgentToolbarItemKind::ContextChip(
            ContextChipKind::GitDiffStats
        ))
    );
}
