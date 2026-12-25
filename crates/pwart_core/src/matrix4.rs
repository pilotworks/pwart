use crate::Affine;

/// 3D transform, for layers that turn in space. Conventions are those of CSS: y points
/// down, z towards the viewer, and rows and columns are numbered as in `matrix3d`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Matrix4 {
    /// Columns, as in `matrix3d(...)`: the last one is the translation.
    pub columns: [[f32; 4]; 4],
}

impl Default for Matrix4 {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl From<Affine> for Matrix4 {
    fn from(m: Affine) -> Self {
        Self::from_columns([
            [m.a, m.b, 0.0, 0.0],
            [m.c, m.d, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [m.e, m.f, 0.0, 1.0],
        ])
    }
}

impl Matrix4 {
    /// Changes nothing.
    pub const IDENTITY: Self = Self::scale(1.0, 1.0, 1.0);

    /// In the order of CSS `matrix3d()`.
    pub const fn from_columns(columns: [[f32; 4]; 4]) -> Self {
        Self { columns }
    }

    /// Moves by this much. Positive z is towards the viewer.
    pub const fn translate(x: f32, y: f32, z: f32) -> Self {
        let mut result = Self::IDENTITY;
        result.columns[3] = [x, y, z, 1.0];
        result
    }

    /// Enlarges away from the origin.
    pub const fn scale(x: f32, y: f32, z: f32) -> Self {
        Self::from_columns([
            [x, 0.0, 0.0, 0.0],
            [0.0, y, 0.0, 0.0],
            [0.0, 0.0, z, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ])
    }

    /// Positive angles move the upper edge away from the viewer.
    pub fn rotate_x(radians: f32) -> Self {
        let (sin, cos) = radians.sin_cos();
        let mut result = Self::IDENTITY;
        result.columns[1] = [0.0, cos, sin, 0.0];
        result.columns[2] = [0.0, -sin, cos, 0.0];
        result
    }

    /// Positive angles move the right edge away from the viewer.
    pub fn rotate_y(radians: f32) -> Self {
        let (sin, cos) = radians.sin_cos();
        let mut result = Self::IDENTITY;
        result.columns[0] = [cos, 0.0, -sin, 0.0];
        result.columns[2] = [sin, 0.0, cos, 0.0];
        result
    }

    /// Like [`Affine::rotate`].
    pub fn rotate_z(radians: f32) -> Self {
        Affine::rotate(radians).into()
    }

    /// Makes things smaller the farther away they are. `distance` is that from the viewer
    /// to where z is 0. Apply it last. If it is not positive, there is no perspective.
    pub fn perspective(distance: f32) -> Self {
        let mut result = Self::IDENTITY;
        if distance > 0.0 {
            result.columns[2][3] = -1.0 / distance;
        }
        result
    }

    /// Applies `self` first, then `next`.
    pub fn then(self, next: Self) -> Self {
        let mut result = Self::from_columns([[0.0; 4]; 4]);
        for (target, column) in result.columns.iter_mut().zip(self.columns) {
            for (row, value) in target.iter_mut().enumerate() {
                *value = (0..4).map(|k| next.columns[k][row] * column[k]).sum();
            }
        }
        result
    }

    /// Whether the front of a flat layer is visible. For `backface-visibility: hidden`,
    /// leave out layers for which this is false.
    pub fn shows_front(&self) -> bool {
        // The sign of the area of a small square at the origin, after the projection.
        let [x, y, _, o] = self.columns.map(|c| [c[0], c[1], c[3]].map(f64::from));
        let determinant = x[0] * (y[1] * o[2] - y[2] * o[1]) - y[0] * (x[1] * o[2] - x[2] * o[1])
            + o[0] * (x[1] * y[2] - x[2] * y[1]);
        determinant > 0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Point;

    /// Where a point with z = 0 ends up on screen.
    fn project(m: Matrix4, p: Point) -> Point {
        let [x, y, _, o] = m.columns;
        let at = |i: usize| x[i] * p.x + y[i] * p.y + o[i];
        Point::new(at(0) / at(3), at(1) / at(3))
    }

    #[test]
    fn flat_transforms_agree_with_affine_ones() {
        let (a, b) = (
            Affine::rotate(0.4),
            Affine::new(2.0, 0.5, -0.3, 1.5, 7.0, -4.0),
        );
        let p = Point::new(3.0, 8.0);
        let flat = a.then(b).map_point(p);
        let deep = project(Matrix4::from(a).then(b.into()), p);
        assert!((flat.x - deep.x).hypot(flat.y - deep.y) < 1e-4);
    }

    #[test]
    fn what_is_farther_away_gets_smaller() {
        let height = |angle: f32, x: f32| {
            let m = Matrix4::rotate_y(angle).then(Matrix4::perspective(200.0));
            project(m, Point::new(x, 50.0)).y
        };
        assert!(height(0.5, 60.0) < 50.0 && height(0.5, -60.0) > 50.0);
        let top = Matrix4::rotate_x(0.5).then(Matrix4::perspective(200.0));
        assert!(project(top, Point::new(50.0, -60.0)).x < 50.0);
    }

    #[test]
    fn half_a_turn_shows_the_back() {
        let turned = |angle: f32| Matrix4::rotate_y(angle).then(Matrix4::perspective(500.0));
        assert!(turned(0.3).shows_front());
        assert!(!turned(3.0).shows_front());
        assert!(turned(6.0).shows_front());
    }
}
