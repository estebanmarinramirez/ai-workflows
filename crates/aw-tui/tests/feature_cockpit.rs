use std::path::PathBuf;

use aw_tui::action::{Action, DetailTab, Effect, InputMode, WorkspaceLaunchSpec};
use aw_tui::discovery::parse_feature_document;
use aw_tui::keymap::resolve_key;
use aw_tui::state::AppState;
use aw_tui::update::update;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn launch_spec(slice: Option<&str>) -> WorkspaceLaunchSpec {
    WorkspaceLaunchSpec {
        repo_path: PathBuf::from("/tmp/repo"),
        pillar: Some("platform".to_string()),
        slice: slice.map(str::to_string),
        set_name: None,
        attach_live_only: false,
        mode: "solo".to_string(),
        providers: vec!["agy".to_string()],
        orchestrator_provider: None,
        model: None,
        effort: None,
        profile: Some("pillar-writer".to_string()),
        resume_session: None,
        continue_latest: false,
        attach: true,
        direct_tmux_session: None,
    }
}

#[test]
fn features_tab_cycles_with_the_other_detail_tabs() {
    assert_eq!(DetailTab::ALL.len(), 5);
    assert_eq!(DetailTab::Features.index(), 4);
    assert_eq!(DetailTab::Features.title(), "[5] Features");
    assert_eq!(DetailTab::Tasks.next(), DetailTab::Features);
    assert_eq!(DetailTab::Features.next(), DetailTab::Pillars);
    assert_eq!(DetailTab::Pillars.prev(), DetailTab::Features);
    assert_eq!(DetailTab::Features.prev(), DetailTab::Tasks);
    assert_eq!(
        resolve_key(InputMode::Normal, key(KeyCode::Char('5'))),
        Some(Action::SwitchTab(DetailTab::Features))
    );
}

#[test]
fn launch_spec_emits_slice_only_when_pillar_and_slug_are_set() {
    let with_slice = launch_spec(Some("my-feat")).to_args();
    let pillar_at = with_slice.iter().position(|arg| arg == "--pillar").unwrap();
    let slice_at = with_slice.iter().position(|arg| arg == "--slice").unwrap();
    assert_eq!(with_slice[pillar_at + 1], "platform");
    assert_eq!(with_slice[slice_at + 1], "my-feat");
    assert!(slice_at > pillar_at);

    let without_slice = launch_spec(None).to_args();
    assert!(without_slice.windows(2).any(|pair| pair == ["--pillar", "platform"]));
    assert!(!without_slice.iter().any(|arg| arg == "--slice"));
}

#[test]
fn feature_modal_jumpstart_submits_and_rejects_anti_sprawl_slugs() {
    let mut state = AppState::new(Some(PathBuf::from("/tmp/repo")), None);
    assert_eq!(state.active_tab, DetailTab::Pillars);
    let open = resolve_key(InputMode::Normal, key(KeyCode::Char('n'))).unwrap();
    assert_eq!(open, Action::OpenFeatureModal { global: false });
    assert!(update(&mut state, open).is_empty());
    assert_eq!(state.mode, InputMode::FeatureModal);
    assert!(state.feature_modal.selected.iter().any(|on| *on));

    for ch in ['m', 'y', '-', 'f', 'e', 'a', 't'] {
        update(&mut state, Action::FeatureInputChar(ch));
    }
    update(&mut state, Action::FeatureFocusNext);
    for ch in "ship the gate".chars() {
        update(&mut state, Action::FeatureInputChar(ch));
    }
    let effects = update(&mut state, Action::FeatureSubmit);
    assert_eq!(state.mode, InputMode::Normal);
    assert_eq!(state.active_tab, DetailTab::Features);
    match effects.as_slice() {
        [Effect::StartFeature {
            slug,
            pillars,
            objective,
            ..
        }] => {
            assert_eq!(slug, "my-feat");
            assert_eq!(objective, "ship the gate");
            assert!(pillars.iter().any(|name| name == "platform"));
        }
        other => panic!("expected StartFeature, got {other:?}"),
    }

    let mut rejected = AppState::new(Some(PathBuf::from("/tmp/repo")), None);
    update(&mut rejected, Action::OpenFeatureModal { global: false });
    for ch in "my-feat-retry".chars() {
        update(&mut rejected, Action::FeatureInputChar(ch));
    }
    update(&mut rejected, Action::FeatureFocusNext);
    update(&mut rejected, Action::FeatureInputChar('x'));
    assert!(update(&mut rejected, Action::FeatureSubmit).is_empty());
    assert_eq!(rejected.mode, InputMode::FeatureModal);
    assert!(rejected.feature_modal.error.contains("anti-sprawl"));

    let mut anywhere = AppState::new(Some(PathBuf::from("/tmp/repo")), None);
    anywhere.switch_tab(DetailTab::Sessions);
    assert!(update(
        &mut anywhere,
        Action::OpenFeatureModal { global: false }
    )
    .is_empty());
    assert_eq!(anywhere.mode, InputMode::Normal);
    let global = resolve_key(InputMode::Normal, key(KeyCode::Char('N'))).unwrap();
    assert_eq!(global, Action::OpenFeatureModal { global: true });
    update(&mut anywhere, global);
    assert_eq!(anywhere.mode, InputMode::FeatureModal);
}

#[test]
fn discovery_parses_feature_json_object_and_array_pillars() {
    let document = r#"{
        "slug": "my-feat",
        "repo_name": "sample",
        "repository": "/tmp/sample",
        "status": "verified",
        "base_commit": "abc123",
        "objective": "ship the gate",
        "pillars": {
            "platform": {
                "branch": "slice/platform/my-feat",
                "slice_path": "/tmp/does-not-exist-aw-slice",
                "brief_path": "/tmp/briefs/platform.md",
                "allowed_paths": ["crates/platform/**"]
            }
        },
        "union_verification": {
            "passed": true,
            "slice_heads": {"platform": "deadbeef"}
        },
        "closeout": {
            "outcome": "landed",
            "branch": "feature/my-feat",
            "commit": "cafebabe"
        }
    }"#;
    let parsed = parse_feature_document(document).expect("feature.json object");
    assert_eq!(parsed.slug, "my-feat");
    assert_eq!(parsed.status, "verified");
    assert_eq!(parsed.repo_path, PathBuf::from("/tmp/sample"));
    assert_eq!(parsed.union_passed, Some(true));
    assert_eq!(parsed.landed_branch.as_deref(), Some("feature/my-feat"));
    assert_eq!(parsed.landed_commit.as_deref(), Some("cafebabe"));
    assert_eq!(parsed.pillars.len(), 1);
    assert_eq!(parsed.pillars[0].name, "platform");
    assert!(!parsed.pillars[0].slice_exists);
    assert!(parsed.pillars[0].verified);
    assert_eq!(parsed.pillars[0].allowed_paths, vec!["crates/platform/**"]);
    assert_eq!(parsed.pillars[0].commit_count, 0);
    assert_eq!(parsed.pillars[0].dirty_count, 0);

    let as_array = r#"{
        "slug": "array-feat",
        "status": "active",
        "pillars": [{"pillar": "execution", "allowed_paths": ["crates/gateway/**"]}]
    }"#;
    let array_parsed = parse_feature_document(as_array).expect("feature.json array");
    assert_eq!(array_parsed.pillars[0].name, "execution");
    assert_eq!(array_parsed.pillars[0].allowed_paths, vec!["crates/gateway/**"]);
    assert!(!array_parsed.pillars[0].verified);
}
