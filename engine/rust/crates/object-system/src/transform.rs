//! The components both models agree on: where an object is, locally and in the world.

use math::{Mat4, Quat, Vec3};
use reflection::Reflect;

/// The position, orientation and scale of an object relative to its parent (or to the world, for an object
/// without a parent).
///
/// It is plain data, an ordinary component that both models can hold. The renderer, physics and the editor's
/// gizmos read it; computing the world transform of an object (parent after parent) is the job of the model,
/// each in its own way (ECS: a system with change flags, OOP: a walk down the tree).
///
/// The matrix form is `T * R * S`, the same as [`Mat4::from_scale_rotation_translation`].
#[derive(Copy, Clone, Debug, PartialEq, Reflect)]
#[reflect(name = "object_system::Transform")]
pub struct Transform {
    /// The position.
    pub translation: Vec3,
    /// The orientation; a unit quaternion.
    pub rotation: Quat,
    /// The scale along each axis, applied before the rotation.
    pub scale: Vec3,
}

impl Transform {
    /// No translation, no rotation, a scale of one.
    pub const IDENTITY: Self = Self {
        translation: Vec3::ZERO,
        rotation: Quat::IDENTITY,
        scale: Vec3::ONE,
    };

    /// A transform from its three parts.
    #[must_use]
    pub const fn new(translation: Vec3, rotation: Quat, scale: Vec3) -> Self {
        Self {
            translation,
            rotation,
            scale,
        }
    }

    /// Only a translation.
    #[must_use]
    pub const fn from_translation(translation: Vec3) -> Self {
        Self {
            translation,
            ..Self::IDENTITY
        }
    }

    /// Only a rotation.
    #[must_use]
    pub const fn from_rotation(rotation: Quat) -> Self {
        Self {
            rotation,
            ..Self::IDENTITY
        }
    }

    /// Only a scale.
    #[must_use]
    pub const fn from_scale(scale: Vec3) -> Self {
        Self {
            scale,
            ..Self::IDENTITY
        }
    }

    /// The transform as a matrix, `T * R * S`.
    #[must_use]
    pub const fn to_matrix(&self) -> Mat4 {
        Mat4::from_scale_rotation_translation(self.scale, self.rotation, self.translation)
    }

    /// Takes a matrix apart, the inverse of [`to_matrix`](Self::to_matrix).
    ///
    /// `None` if the matrix is not `T * R * S` in the sense of
    /// [`Mat4::to_scale_rotation_translation`]: a flattened axis or a non-finite value. A matrix with shear gives
    /// a meaningless result.
    #[must_use]
    pub fn from_matrix(matrix: Mat4) -> Option<Self> {
        let (scale, rotation, translation) = matrix.to_scale_rotation_translation()?;
        Some(Self {
            translation,
            rotation,
            scale,
        })
    }

    /// Moves a point from this transform's local space to the space of its parent.
    #[must_use]
    pub const fn transform_point(&self, point: Vec3) -> Vec3 {
        let scaled = Vec3::new(
            point.x * self.scale.x,
            point.y * self.scale.y,
            point.z * self.scale.z,
        );
        let rotated = self.rotation.mul_vec3(scaled);
        Vec3::new(
            rotated.x + self.translation.x,
            rotated.y + self.translation.y,
            rotated.z + self.translation.z,
        )
    }

    /// The transform of a child placed by `child` inside `self`: first `child`, then `self`.
    ///
    /// The scales are multiplied component by component and the rotations composed. That is exact when `self`
    /// has the same scale on all axes, or when its rotation is the identity; a rotated parent with an uneven
    /// scale would give the child a shear, which this type cannot hold. The matrix form
    /// (`self.to_matrix() * child.to_matrix()`) keeps the shear.
    #[must_use]
    pub fn mul_transform(&self, child: &Self) -> Self {
        Self {
            translation: self.transform_point(child.translation),
            rotation: (self.rotation * child.rotation).normalize_or_identity(),
            scale: self.scale * child.scale,
        }
    }
}

impl Default for Transform {
    fn default() -> Self {
        Self::IDENTITY
    }
}

/// The matrix that takes a point of an object's local space to the world: the product of the transforms of the
/// object and all its ancestors. It is derived data: each model computes it from the
/// [`Transform`]s in its own way (the ECS with `World::propagate_transforms`), and between a change of a
/// `Transform` or of the hierarchy and that computation it is stale. The type is `transient`, so it is never
/// saved with a scene.
#[derive(Copy, Clone, Debug, PartialEq, Reflect)]
#[reflect(name = "object_system::GlobalTransform", transient)]
pub struct GlobalTransform {
    /// The world matrix.
    pub matrix: Mat4,
}

impl GlobalTransform {
    /// The world matrix of an object that is not moved at all.
    pub const IDENTITY: Self = Self {
        matrix: Mat4::IDENTITY,
    };

    /// A global transform from a world matrix.
    #[must_use]
    pub const fn from_matrix(matrix: Mat4) -> Self {
        Self { matrix }
    }

    /// The local [`Transform`] that puts an object at this place in the world below a parent that is at
    /// `parent`. `None` if the parent cannot be undone (a scale of zero on an axis) or the result cannot be taken
    /// apart (see [`Transform::from_matrix`]).
    #[must_use]
    pub fn relative_to(&self, parent: &Self) -> Option<Transform> {
        parent
            .matrix
            .inverse()
            .and_then(|inverse| Transform::from_matrix(inverse * self.matrix))
    }

    /// The position of the object in the world.
    #[must_use]
    pub fn translation(&self) -> Vec3 {
        self.matrix.w_axis.xyz()
    }

    /// Moves a point from the object's local space to the world.
    #[must_use]
    pub fn transform_point(&self, point: Vec3) -> Vec3 {
        self.matrix.transform_point3(point)
    }

    /// The world matrix taken apart as a [`Transform`]; `None` for a flattened axis or a non-finite value (see
    /// [`Transform::from_matrix`]). A matrix with shear (a rotated child under an unevenly scaled parent) gives a
    /// result that is not the same matrix again.
    #[must_use]
    pub fn to_transform(&self) -> Option<Transform> {
        Transform::from_matrix(self.matrix)
    }
}

impl Default for GlobalTransform {
    fn default() -> Self {
        Self::IDENTITY
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use math::Degrees;

    /// Rounding error of a few operations on values of a few units.
    const EPS: f32 = 1e-4;

    fn quarter_turn_about_y() -> Quat {
        Quat::from_axis_angle(Vec3::Y, Degrees(90.0_f32))
    }

    #[test]
    fn identity_changes_nothing() {
        let point = Vec3::new(1.0, 2.0, 3.0);
        assert_eq!(Transform::IDENTITY.transform_point(point), point);
        assert_eq!(Transform::default(), Transform::IDENTITY);
        assert_eq!(Transform::IDENTITY.to_matrix(), Mat4::IDENTITY);
    }

    #[test]
    fn point_is_scaled_then_rotated_then_moved() {
        let transform = Transform::new(
            Vec3::new(10.0, 0.0, 0.0),
            quarter_turn_about_y(),
            Vec3::new(2.0, 1.0, 1.0),
        );
        // (1,0,0) -> scale (2,0,0) -> a quarter turn about Y sends +X to -Z -> translate.
        let moved = transform.transform_point(Vec3::X);
        assert!(
            moved.approx_eq_eps(Vec3::new(10.0, 0.0, -2.0), EPS),
            "{moved:?}"
        );
        assert!(
            transform
                .to_matrix()
                .transform_point3(Vec3::X)
                .approx_eq_eps(moved, EPS)
        );
    }

    #[test]
    fn matrix_round_trips() {
        let transform = Transform::new(
            Vec3::new(1.0, -2.0, 3.0),
            quarter_turn_about_y(),
            Vec3::new(2.0, 3.0, 4.0),
        );
        let back = Transform::from_matrix(transform.to_matrix()).unwrap();
        assert!(back.translation.approx_eq_eps(transform.translation, EPS));
        assert!(back.scale.approx_eq_eps(transform.scale, EPS));
        assert!(back.rotation.approx_eq_eps(transform.rotation, EPS));
    }

    #[test]
    fn a_flattened_matrix_has_no_transform() {
        assert_eq!(Transform::from_matrix(Mat4::ZERO), None);
    }

    #[test]
    fn composing_matches_the_matrix_product_for_a_uniform_parent() {
        let parent = Transform::new(
            Vec3::new(5.0, 0.0, 1.0),
            quarter_turn_about_y(),
            Vec3::splat(2.0),
        );
        let child = Transform::new(
            Vec3::new(1.0, 2.0, 3.0),
            Quat::from_rotation_x(Degrees(30.0_f32)),
            Vec3::new(1.0, 2.0, 3.0),
        );
        let composed = parent.mul_transform(&child).to_matrix();
        let product = parent.to_matrix() * child.to_matrix();
        assert!(composed.approx_eq_eps(product, EPS));
    }

    #[test]
    fn parts_constructors_leave_the_rest_alone() {
        let moved = Transform::from_translation(Vec3::X);
        assert_eq!(moved.rotation, Quat::IDENTITY);
        assert_eq!(moved.scale, Vec3::ONE);
        assert_eq!(
            Transform::from_scale(Vec3::splat(3.0)).translation,
            Vec3::ZERO
        );
        assert_eq!(
            Transform::from_rotation(quarter_turn_about_y()).scale,
            Vec3::ONE
        );
    }
}

#[cfg(test)]
mod global_tests {
    use super::*;

    #[test]
    fn a_global_transform_is_never_saved() {
        let info = <GlobalTransform as reflection::Typed>::static_type_info();
        assert!(info.metadata().is_transient());
        assert_eq!(GlobalTransform::default(), GlobalTransform::IDENTITY);
    }
}
