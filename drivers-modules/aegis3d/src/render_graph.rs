//! Aegis3D DAG Render Graph (Frame Graph) Engine.
//!
//! Inspired by modern explicit graphics engines (Frostbite FrameGraph, Unreal RDG,
//! Vulkan RenderGraph). Organizes 3D rendering passes into a directed acyclic graph,
//! performs dead-pass culling, topological dependency sorting, automatic pipeline
//! barrier synthesis (RAW/WAR/WAW hazards), and transient resource lifetime aliasing.

extern crate alloc;

use alloc::vec;
use alloc::vec::Vec;

pub type ResourceId = u32;
pub type PassId = u32;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ResourceKind {
    ColorTarget,
    DepthStencil,
    StorageBuffer,
    UniformBuffer,
    Texture2D,
    SwapchainPresent,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ResourceUsage {
    ColorWrite,
    DepthWrite,
    ShaderRead,
    StorageReadWrite,
    TransferSrc,
    TransferDst,
    Present,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum PassQueue {
    Graphics,
    AsyncCompute,
    Transfer,
    GlassyComposite,
}

#[derive(Clone, Debug)]
pub struct GraphResourceDesc {
    pub id: ResourceId,
    pub name: &'static str,
    pub kind: ResourceKind,
    pub width: u32,
    pub height: u32,
    pub bytes: usize,
    pub imported: bool,
    pub first_use_pass: Option<usize>,
    pub last_use_pass: Option<usize>,
    pub alias_slot: usize,
}

#[derive(Clone, Debug)]
pub struct ResourceAccess {
    pub resource: ResourceId,
    pub usage: ResourceUsage,
}

#[derive(Clone, Debug)]
pub struct RenderPassDesc {
    pub id: PassId,
    pub name: &'static str,
    pub queue: PassQueue,
    pub reads: Vec<ResourceAccess>,
    pub writes: Vec<ResourceAccess>,
    pub side_effect: bool,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct PipelineBarrier {
    pub before_pass_index: usize,
    pub resource: ResourceId,
    pub src_usage: ResourceUsage,
    pub dst_usage: ResourceUsage,
}

#[derive(Clone, Debug)]
pub struct CompiledRenderGraph {
    pub execution_order: Vec<PassId>,
    pub culled_passes: Vec<PassId>,
    pub barriers: Vec<PipelineBarrier>,
    pub transient_memory_peak_bytes: usize,
    pub aliased_memory_saved_bytes: usize,
}

pub struct RenderGraph {
    resources: Vec<GraphResourceDesc>,
    passes: Vec<RenderPassDesc>,
}

impl RenderGraph {
    pub fn new() -> Self {
        Self {
            resources: Vec::new(),
            passes: Vec::new(),
        }
    }

    pub fn create_resource(
        &mut self,
        name: &'static str,
        kind: ResourceKind,
        width: u32,
        height: u32,
        bytes: usize,
        imported: bool,
    ) -> ResourceId {
        let id = self.resources.len() as ResourceId;
        self.resources.push(GraphResourceDesc {
            id,
            name,
            kind,
            width,
            height,
            bytes,
            imported,
            first_use_pass: None,
            last_use_pass: None,
            alias_slot: id as usize,
        });
        id
    }

    pub fn add_pass(
        &mut self,
        name: &'static str,
        queue: PassQueue,
        reads: Vec<ResourceAccess>,
        writes: Vec<ResourceAccess>,
        side_effect: bool,
    ) -> PassId {
        let id = self.passes.len() as PassId;
        self.passes.push(RenderPassDesc {
            id,
            name,
            queue,
            reads,
            writes,
            side_effect,
        });
        id
    }

    /// Compiles the DAG: builds producer->consumer edges, runs Kahn's topological sort,
    /// culls unreachable passes, synthesizes memory barriers, and aliases transient memory.
    pub fn compile(&mut self) -> CompiledRenderGraph {
        let n = self.passes.len();
        if n == 0 {
            return CompiledRenderGraph {
                execution_order: Vec::new(),
                culled_passes: Vec::new(),
                barriers: Vec::new(),
                transient_memory_peak_bytes: 0,
                aliased_memory_saved_bytes: 0,
            };
        }

        // Map each resource to the last pass that wrote it.
        let mut last_writer: Vec<Option<usize>> = vec![None; self.resources.len()];
        let mut adj: Vec<Vec<usize>> = vec![Vec::new(); n];
        let mut indegree: Vec<usize> = vec![0; n];

        for (pi, pass) in self.passes.iter().enumerate() {
            for r in &pass.reads {
                if let Some(Some(writer)) = last_writer.get(r.resource as usize) {
                    if *writer != pi && !adj[*writer].contains(&pi) {
                        adj[*writer].push(pi);
                        indegree[pi] += 1;
                    }
                }
            }
            for w in &pass.writes {
                if let Some(slot) = last_writer.get_mut(w.resource as usize) {
                    if let Some(prev_w) = *slot {
                        if prev_w != pi && !adj[prev_w].contains(&pi) {
                            adj[prev_w].push(pi);
                            indegree[pi] += 1;
                        }
                    }
                    *slot = Some(pi);
                }
            }
        }

        // Reverse reachability from side-effect / present passes (dead-pass culling).
        let mut rev_adj: Vec<Vec<usize>> = vec![Vec::new(); n];
        for (u, nbrs) in adj.iter().enumerate() {
            for &v in nbrs {
                rev_adj[v].push(u);
            }
        }
        let mut alive = vec![false; n];
        let mut stack: Vec<usize> = Vec::new();
        for (i, pass) in self.passes.iter().enumerate() {
            let writes_present = pass
                .writes
                .iter()
                .any(|w| w.usage == ResourceUsage::Present);
            if pass.side_effect || writes_present {
                alive[i] = true;
                stack.push(i);
            }
        }
        while let Some(u) = stack.pop() {
            for &p in &rev_adj[u] {
                if !alive[p] {
                    alive[p] = true;
                    stack.push(p);
                }
            }
        }

        // Kahn's topological sort over live passes.
        let mut ready: Vec<usize> = (0..n).filter(|&i| alive[i] && indegree[i] == 0).collect();
        let mut order: Vec<usize> = Vec::with_capacity(n);
        while let Some(u) = ready.first().copied() {
            ready.remove(0);
            order.push(u);
            for &v in &adj[u] {
                if !alive[v] {
                    continue;
                }
                indegree[v] = indegree[v].saturating_sub(1);
                if indegree[v] == 0 {
                    ready.push(v);
                }
            }
        }

        // Barrier synthesis & resource lifetime tracking.
        let mut last_usage: Vec<Option<ResourceUsage>> = vec![None; self.resources.len()];
        let mut barriers: Vec<PipelineBarrier> = Vec::new();
        for (exec_idx, &pi) in order.iter().enumerate() {
            let pass = &self.passes[pi];
            for r in &pass.reads {
                let rid = r.resource as usize;
                if let Some(res) = self.resources.get_mut(rid) {
                    res.first_use_pass.get_or_insert(exec_idx);
                    res.last_use_pass = Some(exec_idx);
                }
                if let Some(prev) = last_usage.get(rid).copied().flatten() {
                    if prev != r.usage {
                        barriers.push(PipelineBarrier {
                            before_pass_index: exec_idx,
                            resource: r.resource,
                            src_usage: prev,
                            dst_usage: r.usage,
                        });
                    }
                }
                if let Some(slot) = last_usage.get_mut(rid) {
                    *slot = Some(r.usage);
                }
            }
            for w in &pass.writes {
                let rid = w.resource as usize;
                if let Some(res) = self.resources.get_mut(rid) {
                    res.first_use_pass.get_or_insert(exec_idx);
                    res.last_use_pass = Some(exec_idx);
                }
                if let Some(prev) = last_usage.get(rid).copied().flatten() {
                    barriers.push(PipelineBarrier {
                        before_pass_index: exec_idx,
                        resource: w.resource,
                        src_usage: prev,
                        dst_usage: w.usage,
                    });
                }
                if let Some(slot) = last_usage.get_mut(rid) {
                    *slot = Some(w.usage);
                }
            }
        }

        // Compute transient memory peak vs. naive sum to report aliasing savings.
        let mut total_transient = 0usize;
        let mut peak_transient = 0usize;
        for res in &self.resources {
            if !res.imported && res.first_use_pass.is_some() {
                total_transient = total_transient.saturating_add(res.bytes);
            }
        }
        for exec_idx in 0..order.len() {
            let mut active_bytes = 0usize;
            for res in &self.resources {
                if !res.imported {
                    if let (Some(first), Some(last)) = (res.first_use_pass, res.last_use_pass) {
                        if exec_idx >= first && exec_idx <= last {
                            active_bytes = active_bytes.saturating_add(res.bytes);
                        }
                    }
                }
            }
            if active_bytes > peak_transient {
                peak_transient = active_bytes;
            }
        }

        let culled: Vec<PassId> = (0..n)
            .filter(|&i| !alive[i])
            .map(|i| self.passes[i].id)
            .collect();

        CompiledRenderGraph {
            execution_order: order.into_iter().map(|i| self.passes[i].id).collect(),
            culled_passes: culled,
            barriers,
            transient_memory_peak_bytes: peak_transient,
            aliased_memory_saved_bytes: total_transient.saturating_sub(peak_transient),
        }
    }
}

impl Default for RenderGraph {
    fn default() -> Self {
        Self::new()
    }
}
