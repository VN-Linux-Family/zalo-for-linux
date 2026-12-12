use super::camera_global_matches_device;
use pipewire_client::PipeWireGlobal;

#[test]
fn selected_v4l2_path_matches_pipewire_camera_node() {
    let global = PipeWireGlobal {
        id: 86,
        permissions: 0,
        interface: "PipeWire:Interface:Node".into(),
        version: 3,
        properties: vec![
            ("media.role".into(), "Camera".into()),
            ("api.v4l2.path".into(), "/dev/video0".into()),
            ("object.path".into(), "v4l2:/dev/video0".into()),
        ],
    };
    assert!(camera_global_matches_device(&global, "/dev/video0"));
    assert!(!camera_global_matches_device(&global, "/dev/video2"));
}
