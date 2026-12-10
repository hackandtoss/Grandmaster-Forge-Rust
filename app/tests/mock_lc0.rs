use engine_controller::maia::{
    available_backends, parse_backend_options, select_backend, MaiaCandidate, MaiaEngine,
};
use std::path::PathBuf;

fn mock() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_mock-lc0"))
}

#[test]
fn mock_lc0_backends_are_probed() {
    let b = available_backends(&mock());
    assert_eq!(b, vec!["blas", "cuda", "onnx-dml"]);
    assert_eq!(parse_backend_options(&[]), Vec::<String>::new());
}

#[test]
fn maia_engine_uses_go_nodes_1_and_backend_flag() {
    let weights = PathBuf::from("maia-1500.pb.gz");
    let mut cpu = MaiaEngine::new(&mock(), &weights).expect("mock lc0 starts");
    assert_eq!(cpu.best_move_from(&[]).unwrap(), "e2e4");
    assert_eq!(cpu.best_move_from(&["e2e4".to_string()]).unwrap(), "e7e5");
    let mut gpu = MaiaEngine::new_with_backend(&mock(), &weights, Some("cuda")).unwrap();
    assert_eq!(gpu.best_move_from(&[]).unwrap(), "d2d4");
}

#[test]
fn mock_lc0_candidate_call_returns_verbose_policy_moves() {
    let mut engine =
        MaiaEngine::new(&mock(), &PathBuf::from("maia-1500.pb.gz")).expect("mock lc0 starts");
    let candidates = engine
        .candidate_moves_from_start(None, &[])
        .expect("mock emits policy candidates");
    assert_eq!(candidates.len(), 2);
    assert_eq!(candidates[0].uci, "e2e4");
    assert!((candidates[0].probability - 0.625).abs() < f64::EPSILON);
    assert_eq!(candidates[1].uci, "d2d4");
    assert!((candidates[1].probability - 0.375).abs() < f64::EPSILON);
}

#[test]
fn candidate_call_falls_back_to_bestmove_without_verbose_stats() {
    let mut engine =
        MaiaEngine::new_with_backend(&mock(), &PathBuf::from("no-verbose.pb.gz"), Some("blas"))
            .expect("mock lc0 starts");
    let candidates = engine
        .candidate_moves_from_start(None, &[])
        .expect("bestmove fallback is available");
    assert_eq!(
        candidates,
        vec![MaiaCandidate {
            uci: "e2e4".into(),
            probability: 1.0,
        }]
    );
}

#[test]
fn backend_selection_follows_detected_gpu() {
    let avail = available_backends(&mock());
    let nv = engine_controller::hw::GpuInfo {
        vendor: engine_controller::hw::GpuVendor::Nvidia,
        name: "RTX".into(),
        vram_mb: Some(8192),
    };
    let c = select_backend(Some(&nv), true, &avail, None);
    assert_eq!(c.name.as_deref(), Some("cuda"));
    assert!(c.uses_gpu);
    let c = select_backend(Some(&nv), false, &avail, None);
    assert_eq!(c.name.as_deref(), Some("blas"));
    assert!(!c.uses_gpu);
}
