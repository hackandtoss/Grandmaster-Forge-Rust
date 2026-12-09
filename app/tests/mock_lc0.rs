use engine_controller::maia::{
    available_backends, parse_backend_options, select_backend, MaiaEngine,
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
