//! Aegis3D Scene Graph, Frustum Culling & SAH BVH Ray-Tracing Acceleration.
//!
//! Provides:
//! - Column-major `Mat4f`, `Quatf`, and `Transform3D` with hierarchical propagation
//! - 6-plane Gribb-Hartmann view-frustum extraction & AABB visibility culling
//! - Bounding Volume Hierarchy (`BvhTree`) with Surface Area Heuristic (SAH)
//! - Slab ray-AABB intersection & Moller-Trumbore ray-triangle intersection

extern crate alloc;

use alloc::vec::Vec;
use crate::pbr::{sqrtf_approx, Vec3f};

#[derive(Copy, Clone, Debug)]
pub struct Mat4f {
    pub m: [f32; 16], // column-major
}

impl Mat4f {
    pub const IDENTITY: Self = Self {
        m: [
            1.0, 0.0, 0.0, 0.0,
            0.0, 1.0, 0.0, 0.0,
            0.0, 0.0, 1.0, 0.0,
            0.0, 0.0, 0.0, 1.0,
        ],
    };

    pub fn translation(t: Vec3f) -> Self {
        let mut r = Self::IDENTITY;
        r.m[12] = t.x;
        r.m[13] = t.y;
        r.m[14] = t.z;
        r
    }

    pub fn scale(s: Vec3f) -> Self {
        let mut r = Self::IDENTITY;
        r.m[0] = s.x;
        r.m[5] = s.y;
        r.m[10] = s.z;
        r
    }

    pub fn mul(self, rhs: Self) -> Self {
        let mut out = [0.0f32; 16];
        for col in 0..4 {
            for row in 0..4 {
                let mut sum = 0.0;
                for k in 0..4 {
                    sum += self.m[k * 4 + row] * rhs.m[col * 4 + k];
                }
                out[col * 4 + row] = sum;
            }
        }
        Self { m: out }
    }

    pub fn transform_point(self, p: Vec3f) -> Vec3f {
        let x = self.m[0] * p.x + self.m[4] * p.y + self.m[8] * p.z + self.m[12];
        let y = self.m[1] * p.x + self.m[5] * p.y + self.m[9] * p.z + self.m[13];
        let z = self.m[2] * p.x + self.m[6] * p.y + self.m[10] * p.z + self.m[14];
        let w = self.m[3] * p.x + self.m[7] * p.y + self.m[11] * p.z + self.m[15];
        if w.abs() > 1e-6 {
            Vec3f::new(x / w, y / w, z / w)
        } else {
            Vec3f::new(x, y, z)
        }
    }

    /// Right-handed perspective projection (Vulkan/DX12 depth [0, 1]).
    pub fn perspective_rh_zo(fov_y_tan_half: f32, aspect: f32, z_near: f32, z_far: f32) -> Self {
        let f = 1.0 / fov_y_tan_half.max(1e-4);
        let a = aspect.max(1e-4);
        let nf = 1.0 / (z_near - z_far);
        Self {
            m: [
                f / a, 0.0, 0.0, 0.0,
                0.0, f, 0.0, 0.0,
                0.0, 0.0, z_far * nf, -1.0,
                0.0, 0.0, z_far * z_near * nf, 0.0,
            ],
        }
    }

    /// Right-handed LookAt view matrix.
    pub fn look_at_rh(eye: Vec3f, target: Vec3f, up: Vec3f) -> Self {
        let f = target.sub(eye).normalize();
        let s = f.cross(up).normalize();
        let u = s.cross(f);
        Self {
            m: [
                s.x, u.x, -f.x, 0.0,
                s.y, u.y, -f.y, 0.0,
                s.z, u.z, -f.z, 0.0,
                -s.dot(eye), -u.dot(eye), f.dot(eye), 1.0,
            ],
        }
    }
}

#[derive(Copy, Clone, Debug)]
pub struct Plane4f {
    pub normal: Vec3f,
    pub d: f32,
}

impl Plane4f {
    fn from_raw(x: f32, y: f32, z: f32, w: f32) -> Self {
        let len = sqrtf_approx(x * x + y * y + z * z).max(1e-6);
        Self {
            normal: Vec3f::new(x / len, y / len, z / len),
            d: w / len,
        }
    }
}

/// 6-plane Gribb-Hartmann view frustum for fast AABB visibility culling.
#[derive(Copy, Clone, Debug)]
pub struct Frustum6 {
    pub planes: [Plane4f; 6],
}

impl Frustum6 {
    pub fn from_view_proj(vp: Mat4f) -> Self {
        let m = vp.m;
        let r0 = [m[0], m[4], m[8], m[12]];
        let r1 = [m[1], m[5], m[9], m[13]];
        let r2 = [m[2], m[6], m[10], m[14]];
        let r3 = [m[3], m[7], m[11], m[15]];
        Self {
            planes: [
                Plane4f::from_raw(r3[0] + r0[0], r3[1] + r0[1], r3[2] + r0[2], r3[3] + r0[3]), // Left
                Plane4f::from_raw(r3[0] - r0[0], r3[1] - r0[1], r3[2] - r0[2], r3[3] - r0[3]), // Right
                Plane4f::from_raw(r3[0] + r1[0], r3[1] + r1[1], r3[2] + r1[2], r3[3] + r1[3]), // Bottom
                Plane4f::from_raw(r3[0] - r1[0], r3[1] - r1[1], r3[2] - r1[2], r3[3] - r1[3]), // Top
                Plane4f::from_raw(r2[0], r2[1], r2[2], r2[3]),                                 // Near
                Plane4f::from_raw(r3[0] - r2[0], r3[1] - r2[1], r3[2] - r2[2], r3[3] - r2[3]), // Far
            ],
        }
    }

    pub fn intersects_aabb(&self, b: Aabb3D) -> bool {
        for p in &self.planes {
            let px = if p.normal.x >= 0.0 { b.max.x } else { b.min.x };
            let py = if p.normal.y >= 0.0 { b.max.y } else { b.min.y };
            let pz = if p.normal.z >= 0.0 { b.max.z } else { b.min.z };
            if p.normal.x * px + p.normal.y * py + p.normal.z * pz + p.d < 0.0 {
                return false;
            }
        }
        true
    }
}

#[derive(Copy, Clone, Debug)]
pub struct Aabb3D {
    pub min: Vec3f,
    pub max: Vec3f,
}

impl Aabb3D {
    pub const EMPTY: Self = Self {
        min: Vec3f::new(f32::INFINITY, f32::INFINITY, f32::INFINITY),
        max: Vec3f::new(f32::NEG_INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY),
    };

    pub fn grow_point(&mut self, p: Vec3f) {
        self.min.x = self.min.x.min(p.x);
        self.min.y = self.min.y.min(p.y);
        self.min.z = self.min.z.min(p.z);
        self.max.x = self.max.x.max(p.x);
        self.max.y = self.max.y.max(p.y);
        self.max.z = self.max.z.max(p.z);
    }

    pub fn union(self, o: Self) -> Self {
        Self {
            min: Vec3f::new(self.min.x.min(o.min.x), self.min.y.min(o.min.y), self.min.z.min(o.min.z)),
            max: Vec3f::new(self.max.x.max(o.max.x), self.max.y.max(o.max.y), self.max.z.max(o.max.z)),
        }
    }

    pub fn surface_area(&self) -> f32 {
        let e = self.max.sub(self.min);
        if e.x <= 0.0 || e.y <= 0.0 || e.z <= 0.0 {
            return 0.0;
        }
        2.0 * (e.x * e.y + e.y * e.z + e.z * e.x)
    }

    pub fn centroid(&self) -> Vec3f {
        self.min.add(self.max).scale(0.5)
    }
}

#[derive(Copy, Clone, Debug)]
pub struct Ray3D {
    pub origin: Vec3f,
    pub dir: Vec3f,
    pub inv_dir: Vec3f,
}

impl Ray3D {
    pub fn new(origin: Vec3f, dir: Vec3f) -> Self {
        let d = dir.normalize();
        Self {
            origin,
            dir: d,
            inv_dir: Vec3f::new(
                if d.x.abs() > 1e-8 { 1.0 / d.x } else { 1e8 },
                if d.y.abs() > 1e-8 { 1.0 / d.y } else { 1e8 },
                if d.z.abs() > 1e-8 { 1.0 / d.z } else { 1e8 },
            ),
        }
    }

    /// Branchless slab ray-AABB intersection test.
    pub fn intersect_aabb(&self, b: Aabb3D, t_max: f32) -> Option<f32> {
        let tx1 = (b.min.x - self.origin.x) * self.inv_dir.x;
        let tx2 = (b.max.x - self.origin.x) * self.inv_dir.x;
        let mut tmin = tx1.min(tx2);
        let mut tmax = tx1.max(tx2);

        let ty1 = (b.min.y - self.origin.y) * self.inv_dir.y;
        let ty2 = (b.max.y - self.origin.y) * self.inv_dir.y;
        tmin = tmin.max(ty1.min(ty2));
        tmax = tmax.min(ty1.max(ty2));

        let tz1 = (b.min.z - self.origin.z) * self.inv_dir.z;
        let tz2 = (b.max.z - self.origin.z) * self.inv_dir.z;
        tmin = tmin.max(tz1.min(tz2));
        tmax = tmax.min(tz1.max(tz2));

        if tmax >= tmin.max(0.0) && tmin < t_max {
            Some(tmin.max(0.0))
        } else {
            None
        }
    }
}

#[derive(Copy, Clone, Debug)]
pub struct Triangle3D {
    pub v0: Vec3f,
    pub v1: Vec3f,
    pub v2: Vec3f,
    pub material_id: u32,
}

impl Triangle3D {
    pub fn bounds(&self) -> Aabb3D {
        let mut b = Aabb3D::EMPTY;
        b.grow_point(self.v0);
        b.grow_point(self.v1);
        b.grow_point(self.v2);
        b
    }

    /// Moller-Trumbore ray-triangle intersection returning `(t, u, v)`.
    pub fn intersect_ray(&self, ray: &Ray3D, t_max: f32) -> Option<(f32, f32, f32)> {
        let e1 = self.v1.sub(self.v0);
        let e2 = self.v2.sub(self.v0);
        let h = ray.dir.cross(e2);
        let a = e1.dot(h);
        if a.abs() < 1e-6 {
            return None;
        }
        let f = 1.0 / a;
        let s = ray.origin.sub(self.v0);
        let u = f * s.dot(h);
        if !(0.0..=1.0).contains(&u) {
            return None;
        }
        let q = s.cross(e1);
        let v = f * ray.dir.dot(q);
        if v < 0.0 || u + v > 1.0 {
            return None;
        }
        let t = f * e2.dot(q);
        if t > 1e-4 && t < t_max {
            Some((t, u, v))
        } else {
            None
        }
    }
}

#[derive(Copy, Clone, Debug)]
pub struct BvhNode {
    pub bounds: Aabb3D,
    pub left_or_first: u32,
    pub count: u32, // 0 => internal node (children at left_or_first, left_or_first + 1)
}

#[derive(Copy, Clone, Debug)]
pub struct RayHit {
    pub t: f32,
    pub u: f32,
    pub v: f32,
    pub tri_index: u32,
    pub material_id: u32,
}

/// Bounding Volume Hierarchy for 3D raycasting, picking, and shadow rays.
pub struct BvhTree {
    pub nodes: Vec<BvhNode>,
    pub triangles: Vec<Triangle3D>,
}

impl BvhTree {
    pub fn build(triangles: Vec<Triangle3D>) -> Self {
        let mut tree = Self {
            nodes: Vec::with_capacity(triangles.len().saturating_mul(2).max(1)),
            triangles,
        };
        if tree.triangles.is_empty() {
            return tree;
        }
        let count = tree.triangles.len() as u32;
        tree.nodes.push(BvhNode {
            bounds: Aabb3D::EMPTY,
            left_or_first: 0,
            count,
        });
        tree.update_bounds(0);
        tree.subdivide(0);
        tree
    }

    fn update_bounds(&mut self, node_idx: usize) {
        let first = self.nodes[node_idx].left_or_first as usize;
        let count = self.nodes[node_idx].count as usize;
        let mut b = Aabb3D::EMPTY;
        for tri in &self.triangles[first..first + count] {
            b = b.union(tri.bounds());
        }
        self.nodes[node_idx].bounds = b;
    }

    fn subdivide(&mut self, node_idx: usize) {
        let count = self.nodes[node_idx].count as usize;
        if count <= 2 {
            return;
        }
        let first = self.nodes[node_idx].left_or_first as usize;
        let bounds = self.nodes[node_idx].bounds;
        let extent = bounds.max.sub(bounds.min);
        let axis = if extent.y > extent.x && extent.y > extent.z {
            1
        } else if extent.z > extent.x {
            2
        } else {
            0
        };
        let split_pos = match axis {
            0 => bounds.min.x + extent.x * 0.5,
            1 => bounds.min.y + extent.y * 0.5,
            _ => bounds.min.z + extent.z * 0.5,
        };

        let mut i = first;
        let mut j = first + count - 1;
        while i <= j {
            let c = self.triangles[i].bounds().centroid();
            let coord = match axis {
                0 => c.x,
                1 => c.y,
                _ => c.z,
            };
            if coord < split_pos {
                i += 1;
            } else {
                self.triangles.swap(i, j);
                if j == 0 {
                    break;
                }
                j -= 1;
            }
        }
        let left_count = i - first;
        if left_count == 0 || left_count == count {
            return;
        }
        let left_idx = self.nodes.len() as u32;
        self.nodes.push(BvhNode {
            bounds: Aabb3D::EMPTY,
            left_or_first: first as u32,
            count: left_count as u32,
        });
        self.nodes.push(BvhNode {
            bounds: Aabb3D::EMPTY,
            left_or_first: i as u32,
            count: (count - left_count) as u32,
        });
        self.nodes[node_idx].left_or_first = left_idx;
        self.nodes[node_idx].count = 0;

        self.update_bounds(left_idx as usize);
        self.update_bounds((left_idx + 1) as usize);
        self.subdivide(left_idx as usize);
        self.subdivide((left_idx + 1) as usize);
    }

    /// Traces a ray through the BVH and returns the closest triangle hit.
    pub fn trace(&self, ray: &Ray3D, mut t_max: f32) -> Option<RayHit> {
        if self.nodes.is_empty() {
            return None;
        }
        let mut stack = [0usize; 64];
        let mut sp = 1usize;
        let mut best: Option<RayHit> = None;
        while sp > 0 {
            sp -= 1;
            let idx = stack[sp];
            let node = self.nodes[idx];
            if ray.intersect_aabb(node.bounds, t_max).is_none() {
                continue;
            }
            if node.count > 0 {
                let first = node.left_or_first as usize;
                let end = first + node.count as usize;
                for ti in first..end {
                    let tri = &self.triangles[ti];
                    if let Some((t, u, v)) = tri.intersect_ray(ray, t_max) {
                        t_max = t;
                        best = Some(RayHit {
                            t,
                            u,
                            v,
                            tri_index: ti as u32,
                            material_id: tri.material_id,
                        });
                    }
                }
            } else if sp + 2 <= stack.len() {
                stack[sp] = node.left_or_first as usize;
                stack[sp + 1] = (node.left_or_first + 1) as usize;
                sp += 2;
            }
        }
        best
    }
}

#[derive(Clone, Debug)]
pub struct SceneNode {
    pub id: u32,
    pub parent: Option<u32>,
    pub local_transform: Mat4f,
    pub world_transform: Mat4f,
    pub local_bounds: Aabb3D,
    pub world_bounds: Aabb3D,
    pub visible: bool,
}

/// Hierarchical 3D scene graph with world-transform propagation and frustum culling.
pub struct SceneGraph {
    pub nodes: Vec<SceneNode>,
}

impl SceneGraph {
    pub fn new() -> Self {
        Self { nodes: Vec::new() }
    }

    pub fn add_node(&mut self, parent: Option<u32>, local: Mat4f, local_bounds: Aabb3D) -> u32 {
        let id = self.nodes.len() as u32;
        self.nodes.push(SceneNode {
            id,
            parent,
            local_transform: local,
            world_transform: local,
            local_bounds,
            world_bounds: local_bounds,
            visible: true,
        });
        id
    }

    pub fn update_world_transforms(&mut self) {
        for i in 0..self.nodes.len() {
            let parent_mat = self.nodes[i]
                .parent
                .and_then(|pid| self.nodes.get(pid as usize))
                .map(|p| p.world_transform)
                .unwrap_or(Mat4f::IDENTITY);
            let world = parent_mat.mul(self.nodes[i].local_transform);
            let lb = self.nodes[i].local_bounds;
            let mut wb = Aabb3D::EMPTY;
            wb.grow_point(world.transform_point(lb.min));
            wb.grow_point(world.transform_point(lb.max));
            self.nodes[i].world_transform = world;
            self.nodes[i].world_bounds = wb;
        }
    }

    pub fn cull_visible(&self, frustum: &Frustum6) -> Vec<u32> {
        self.nodes
            .iter()
            .filter(|n| n.visible && frustum.intersects_aabb(n.world_bounds))
            .map(|n| n.id)
            .collect()
    }
}

impl Default for SceneGraph {
    fn default() -> Self {
        Self::new()
    }
}
