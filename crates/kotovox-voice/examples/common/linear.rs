pub(super) fn probability<const DIM: usize>(w: &[f32; DIM], x: &[f32; DIM]) -> f32 {
    let z: f32 = w.iter().zip(x).map(|(a, b)| a * b).sum();
    1. / (1. + (-z).exp())
}
pub(super) fn fit<const DIM: usize>(rows: &[([f32; DIM], bool)]) -> [f32; DIM] {
    let mut w = [0.; DIM];
    for _ in 0..400 {
        let mut delta = [0.; DIM];
        for (x, y) in rows {
            let error = f32::from(*y) - probability(&w, x);
            for (d, f) in delta.iter_mut().zip(x) {
                *d += error * f;
            }
        }
        for (a, d) in w.iter_mut().zip(delta) {
            *a += d / rows.len() as f32 - 0.001 * *a;
        }
    }
    w
}
