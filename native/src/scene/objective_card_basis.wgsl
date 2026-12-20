#define_import_path multiviewer::objective_card_basis

// Cylindrical billboards keep their authored width as the camera pitches.
// At the pole the horizontal azimuth is undefined; use screen-right projected
// onto the horizontal plane rather than forcing every view toward world X.
fn upright_right(camera_back: vec3<f32>, camera_right: vec3<f32>) -> vec3<f32> {
    let horizontal = vec3<f32>(camera_back.z, 0.0, -camera_back.x);
    if dot(horizontal, horizontal) > 1e-8 {
        return normalize(horizontal);
    }
    let pole_right = vec3<f32>(camera_right.x, 0.0, camera_right.z);
    return normalize(pole_right);
}
