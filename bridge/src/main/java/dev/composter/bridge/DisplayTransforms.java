package dev.composter.bridge;

import org.bukkit.util.Transformation;
import org.joml.Matrix3d;
import org.joml.Matrix4f;
import org.joml.Quaternionf;
import org.joml.Vector3d;
import org.joml.Vector3f;

/** Decompose the affine matrix used by Display into the four saved transformation fields. */
final class DisplayTransforms {
    private DisplayTransforms() {}

    static Transformation decompose(Matrix4f m) {
        if (m == null || !m.isFinite() || m.m33() == 0) {
            throw new IllegalArgumentException("Expected a finite display transformation with nonzero w");
        }
        double w = m.m33();
        Vector3d[] a = {
            new Vector3d(m.m00(), m.m01(), m.m02()).div(w),
            new Vector3d(m.m10(), m.m11(), m.m12()).div(w),
            new Vector3d(m.m20(), m.m21(), m.m22()).div(w)
        };
        // One-sided Jacobi SVD: rotate pairs of columns until A*V has orthogonal
        // columns. Unlike taking column lengths alone, this handles sheared matrices.
        Vector3d[] v = {new Vector3d(1, 0, 0), new Vector3d(0, 1, 0), new Vector3d(0, 0, 1)};
        for (int pass = 0; pass < 16; pass++) {
            boolean changed = false;
            for (int i = 0; i < 2; i++) {
                for (int j = i + 1; j < 3; j++) {
                    double x = a[i].lengthSquared(), y = a[j].lengthSquared();
                    double dot = a[i].dot(a[j]);
                    if (Math.abs(dot) <= 1e-12 * Math.sqrt(x * y)) continue;
                    double tau = (y - x) / (2 * dot);
                    double t = Math.copySign(1 / (Math.abs(tau) + Math.hypot(1, tau)), tau);
                    double c = 1 / Math.hypot(1, t);
                    rotate(a[i], a[j], c, t * c);
                    rotate(v[i], v[j], c, t * c);
                    changed = true;
                }
            }
            if (!changed) break;
        }
        double[] s = {a[0].length(), a[1].length(), a[2].length()};
        // Complete a right-handed basis even for a flat, linear or zero display.
        // The weakest axis carries the sign of a reflection rather than a quaternion.
        int k = s[0] <= s[1] && s[0] <= s[2] ? 0 : (s[1] <= s[2] ? 1 : 2);
        int i = (k + 1) % 3, j = (k + 2) % 3;
        if (s[i] == 0 && s[j] == 0) {
            a[0].set(1, 0, 0);
            a[1].set(0, 1, 0);
            a[2].set(0, 0, 1);
        } else {
            if (s[i] > 0) a[i].normalize();
            if (s[j] > 0) a[j].normalize();
            if (s[i] == 0) perpendicular(a[j], a[i]);
            if (s[j] == 0) perpendicular(a[i], a[j]);
            Vector3d axis = a[i].cross(a[j], new Vector3d()).normalize();
            if (axis.dot(a[k]) < 0) s[k] = -s[k];
            a[k] = axis;
        }
        Matrix3d left = new Matrix3d(a[0], a[1], a[2]);
        Matrix3d right = new Matrix3d(v[0], v[1], v[2]).transpose();
        Vector3f translation = m.getTranslation(new Vector3f()).div(m.m33());
        Vector3f scale = new Vector3f((float) s[0], (float) s[1], (float) s[2]);
        if (!translation.isFinite() || !scale.isFinite()) throw new IllegalArgumentException("Display size out of range");
        return new Transformation(translation, new Quaternionf().setFromNormalized(left).normalize(),
                scale, new Quaternionf().setFromNormalized(right).normalize());
    }

    private static void rotate(Vector3d x, Vector3d y, double c, double s) {
        Vector3d old = new Vector3d(x);
        x.mul(c).fma(-s, y);
        y.mul(c).fma(s, old);
    }

    private static void perpendicular(Vector3d unit, Vector3d target) {
        if (Math.abs(unit.x) < 0.8) target.set(1, 0, 0);
        else target.set(0, 1, 0);
        target.cross(unit).normalize();
    }
}
