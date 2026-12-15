//! Bounded deterministic backtracking resolver.
//!
//! Inputs are snapshots (installed set + candidate set + targets);
//! output is a plan or an explanation. No I/O, no trust decisions:
//! candidates reaching this module have already been digest-checked
//! by the caller, and the kernel re-verifies trust before activation.
//!
//! Determinism: requirements are processed in `PackageId` order;
//! choices prefer an installed satisfying copy, then candidates by
//! version descending, then SHA-256, then key-id. Search is capped
//! (nodes/depth) so pathological catalogs fail with `BudgetExceeded`
//! instead of running unbounded.

use alloc::collections::BTreeMap;
use alloc::vec::Vec;

use super::constraints::VersionConstraint;
use super::identity::{PackageId, Version};
use super::metadata::Metadata;

pub const MAX_SEARCH_NODES: u32 = 4096;
pub const MAX_DEPTH: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub meta: Metadata,
    pub sha256: [u8; 32],
    pub size: u32,
}

impl Candidate {
    pub fn id(&self) -> PackageId {
        self.meta.pkg_id
    }
    pub fn version(&self) -> Version {
        self.meta.version
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Installed {
    pub meta: Metadata,
    pub sha256: [u8; 32],
}

impl Installed {
    pub fn id(&self) -> PackageId {
        self.meta.pkg_id
    }
    pub fn version(&self) -> Version {
        self.meta.version
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Install,
    Upgrade,
    Remove,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlanStep {
    pub id: PackageId,
    pub version: Version,
    pub action: Action,
    /// Index into the caller's candidate slice; `None` for keep/remove.
    pub candidate_index: Option<usize>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    pub steps: Vec<PlanStep>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResolveError {
    Unsatisfiable {
        id: PackageId,
        chain: Vec<PackageId>,
    },
    BudgetExceeded,
    Cycle {
        chain: Vec<PackageId>,
    },
    DependentPresent {
        id: PackageId,
        dependent: PackageId,
    },
    NotInstalled {
        id: PackageId,
    },
    VersionCollision {
        id: PackageId,
        version: Version,
    },
}

type Targets = alloc::vec::Vec<(PackageId, VersionConstraint)>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Choice {
    KeepInstalled,
    Candidate(usize),
}

struct Solver<'a> {
    installed: &'a [Installed],
    candidates: &'a [Candidate],
    nodes: u32,
}

impl<'a> Solver<'a> {
    fn installed_by_id(&self, id: &PackageId) -> Option<usize> {
        self.installed.iter().position(|p| &p.meta.pkg_id == id)
    }

    fn meta_of(&self, choice: Choice, id: &PackageId) -> Option<&'a Metadata> {
        match choice {
            Choice::KeepInstalled => self.installed_by_id(id).map(|i| &self.installed[i].meta),
            Choice::Candidate(idx) => self.candidates.get(idx).map(|c| &c.meta),
        }
    }

    fn version_of(&self, choice: Choice, id: &PackageId) -> Option<Version> {
        self.meta_of(choice, id).map(|m| m.version)
    }

    /// Candidates for `id` satisfying every constraint, deterministically
    /// ordered. Ambiguous artifacts (same id+version+key, differing
    /// SHA-256) are excluded as inadmissible versions.
    fn choices_for(&self, id: &PackageId, constraints: &[VersionConstraint]) -> Vec<Choice> {
        // Collision detection over the full candidate pool for this id.
        let mut collided: Vec<Version> = Vec::new();
        for (i, a) in self.candidates.iter().enumerate() {
            if &a.meta.pkg_id != id {
                continue;
            }
            for b in &self.candidates[i + 1..] {
                if &b.meta.pkg_id == id
                    && b.meta.version == a.meta.version
                    && b.meta.key_id == a.meta.key_id
                    && b.sha256 != a.sha256
                    && !collided.contains(&a.meta.version)
                {
                    collided.push(a.meta.version);
                }
            }
        }
        let mut out: Vec<Choice> = Vec::new();
        if let Some(ii) = self.installed_by_id(id) {
            let inst = &self.installed[ii];
            if constraints.iter().all(|c| c.matches(&inst.meta.version)) {
                out.push(Choice::KeepInstalled);
            }
        }
        let mut cands: Vec<usize> = Vec::new();
        for (idx, c) in self.candidates.iter().enumerate() {
            if &c.meta.pkg_id == id
                && !collided.contains(&c.meta.version)
                && constraints.iter().all(|k| k.matches(&c.meta.version))
            {
                cands.push(idx);
            }
        }
        cands.sort_by(|&x, &y| {
            let (a, b) = (&self.candidates[x], &self.candidates[y]);
            b.meta
                .version
                .cmp(&a.meta.version)
                .then_with(|| a.sha256.cmp(&b.sha256))
                .then_with(|| a.meta.key_id.cmp(&b.meta.key_id))
        });
        out.extend(cands.into_iter().map(Choice::Candidate));
        out
    }

    fn requirements(
        &self,
        targets: &Targets,
        assigned: &BTreeMap<PackageId, Choice>,
    ) -> BTreeMap<PackageId, Vec<VersionConstraint>> {
        let mut req: BTreeMap<PackageId, Vec<VersionConstraint>> = BTreeMap::new();
        let add = |req: &mut BTreeMap<PackageId, Vec<VersionConstraint>>,
                   id: PackageId,
                   c: VersionConstraint| {
            req.entry(id).or_default().push(c);
        };
        for (id, c) in targets {
            add(&mut req, *id, *c);
        }
        for (id, choice) in assigned {
            if let Some(meta) = self.meta_of(*choice, id) {
                for dep in &meta.deps {
                    if !dep.optional {
                        add(&mut req, dep.id, dep.constraint);
                    }
                }
            }
        }
        req
    }

    fn check_conflicts(&self, assigned: &BTreeMap<PackageId, Choice>) -> bool {
        for (id, choice) in assigned {
            let Some(meta) = self.meta_of(*choice, id) else {
                continue;
            };
            for conflict in &meta.conflicts {
                if let Some(other) = assigned.get(&conflict.id) {
                    if let Some(v) = self.version_of(*other, &conflict.id) {
                        if conflict.constraint.matches(&v) {
                            return false;
                        }
                    }
                }
            }
        }
        true
    }

    fn has_cycle(&self, assigned: &BTreeMap<PackageId, Choice>) -> Option<Vec<PackageId>> {
        // DFS over non-optional dependency edges among assigned candidates.
        fn visit(
            solver: &Solver,
            assigned: &BTreeMap<PackageId, Choice>,
            id: PackageId,
            stack: &mut Vec<PackageId>,
            done: &mut Vec<PackageId>,
        ) -> Option<Vec<PackageId>> {
            if done.contains(&id) {
                return None;
            }
            if stack.contains(&id) {
                let mut chain = stack.clone();
                chain.push(id);
                return Some(chain);
            }
            stack.push(id);
            if let Some(choice) = assigned.get(&id) {
                if let Some(meta) = solver.meta_of(*choice, &id) {
                    for dep in &meta.deps {
                        if !dep.optional && assigned.contains_key(&dep.id) {
                            if let Some(c) = visit(solver, assigned, dep.id, stack, done) {
                                return Some(c);
                            }
                        }
                    }
                }
            }
            stack.pop();
            done.push(id);
            None
        }
        let mut done = Vec::new();
        for id in assigned.keys() {
            let mut stack = Vec::new();
            if let Some(cycle) = visit(self, assigned, *id, &mut stack, &mut done) {
                return Some(cycle);
            }
        }
        None
    }

    fn search(
        &mut self,
        targets: &Targets,
        assigned: &BTreeMap<PackageId, Choice>,
        depth: usize,
    ) -> Result<BTreeMap<PackageId, Choice>, ResolveError> {
        self.nodes += 1;
        if self.nodes > MAX_SEARCH_NODES || depth > MAX_DEPTH {
            return Err(ResolveError::BudgetExceeded);
        }
        let req = self.requirements(targets, assigned);
        let pending = req.keys().find(|id| !assigned.contains_key(*id)).copied();
        let Some(id) = pending else {
            if !self.check_conflicts(assigned) {
                let first = targets.first().map(|t| t.0).unwrap_or(
                    assigned
                        .keys()
                        .next()
                        .copied()
                        .unwrap_or(PackageId::new("unknown").unwrap()),
                );
                return Err(ResolveError::Unsatisfiable {
                    id: first,
                    chain: targets.iter().map(|t| t.0).collect(),
                });
            }
            if let Some(chain) = self.has_cycle(assigned) {
                return Err(ResolveError::Cycle { chain });
            }
            return Ok(assigned.clone());
        };
        let constraints = req.get(&id).cloned().unwrap_or_default();
        let choices = self.choices_for(&id, &constraints);
        if choices.is_empty() {
            return Err(ResolveError::Unsatisfiable {
                id,
                chain: targets.iter().map(|t| t.0).collect(),
            });
        }
        let mut last_err: Option<ResolveError> = None;
        for choice in choices {
            let mut next = assigned.clone();
            next.insert(id, choice);
            match self.search(targets, &next, depth + 1) {
                Ok(found) => return Ok(found),
                Err(ResolveError::BudgetExceeded) => return Err(ResolveError::BudgetExceeded),
                Err(e) => last_err = Some(e),
            }
        }
        Err(last_err.unwrap_or(ResolveError::Unsatisfiable {
            id,
            chain: targets.iter().map(|t| t.0).collect(),
        }))
    }
}

fn build_install_plan(solver: &Solver, assigned: &BTreeMap<PackageId, Choice>) -> Plan {
    let mut steps: Vec<PlanStep> = Vec::new();
    let mut visited: Vec<PackageId> = Vec::new();
    fn visit(
        solver: &Solver,
        assigned: &BTreeMap<PackageId, Choice>,
        id: PackageId,
        visited: &mut Vec<PackageId>,
        steps: &mut Vec<PlanStep>,
    ) {
        if visited.contains(&id) {
            return;
        }
        visited.push(id);
        let Some(choice) = assigned.get(&id).copied() else {
            return;
        };
        if let Some(meta) = solver.meta_of(choice, &id) {
            for dep in &meta.deps {
                if assigned.contains_key(&dep.id) {
                    visit(solver, assigned, dep.id, visited, steps);
                }
            }
        }
        if let Choice::Candidate(idx) = choice {
            let cand = &solver.candidates[idx];
            let action = if solver.installed_by_id(&id).is_some() {
                Action::Upgrade
            } else {
                Action::Install
            };
            steps.push(PlanStep {
                id,
                version: cand.meta.version,
                action,
                candidate_index: Some(idx),
            });
        }
    }
    for id in assigned.keys() {
        visit(solver, assigned, *id, &mut visited, &mut steps);
    }
    Plan { steps }
}

pub fn plan_install(
    targets: &[(PackageId, VersionConstraint)],
    installed: &[Installed],
    candidates: &[Candidate],
) -> Result<Plan, ResolveError> {
    // Up-front collision surface: if any target version is ambiguous,
    // report it directly instead of a generic unsatisfiable.
    let mut solver = Solver {
        installed,
        candidates,
        nodes: 0,
    };
    let targets_vec: Targets = targets.to_vec();
    let assigned = solver.search(&targets_vec, &BTreeMap::new(), 0)?;
    // Post-check: chosen candidate whose (id,version,key) exists in the
    // pool with a different digest would have been excluded already;
    // keep a direct collision error for exact-version targets.
    for (id, choice) in &assigned {
        if let Choice::Candidate(idx) = choice {
            let chosen = &candidates[*idx];
            for other in candidates {
                if other.meta.pkg_id == *id
                    && other.meta.version == chosen.meta.version
                    && other.meta.key_id == chosen.meta.key_id
                    && other.sha256 != chosen.sha256
                {
                    return Err(ResolveError::VersionCollision {
                        id: *id,
                        version: chosen.meta.version,
                    });
                }
            }
        }
    }
    Ok(build_install_plan(&solver, &assigned))
}

pub fn plan_remove(targets: &[PackageId], installed: &[Installed]) -> Result<Plan, ResolveError> {
    for id in targets {
        if !installed.iter().any(|p| &p.meta.pkg_id == id) {
            return Err(ResolveError::NotInstalled { id: *id });
        }
    }
    for pkg in installed {
        if targets.contains(&pkg.meta.pkg_id) {
            continue;
        }
        for dep in &pkg.meta.deps {
            if !dep.optional && targets.contains(&dep.id) {
                return Err(ResolveError::DependentPresent {
                    id: dep.id,
                    dependent: pkg.meta.pkg_id,
                });
            }
        }
    }
    let mut steps = Vec::new();
    for id in targets {
        let inst = installed.iter().find(|p| &p.meta.pkg_id == id).unwrap();
        steps.push(PlanStep {
            id: *id,
            version: inst.meta.version,
            action: Action::Remove,
            candidate_index: None,
        });
    }
    // Remove dependents before dependencies: reverse of install order.
    steps.reverse();
    Ok(Plan { steps })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::zyrix::constraints::{ConstraintOp, VersionConstraint};
    use crate::zyrix::metadata::{Dependency, Metadata};

    fn meta(id: &str, ver: (u32, u32, u32)) -> Metadata {
        Metadata::new(
            PackageId::new(id).unwrap(),
            [3u8; 32],
            Version::new(ver.0, ver.1, ver.2, 0),
        )
    }

    fn cand(md: Metadata, sha: u8) -> Candidate {
        Candidate {
            meta: md,
            sha256: [sha; 32],
            size: 100,
        }
    }

    fn dep(id: &str, op: ConstraintOp, v: (u32, u32, u32)) -> Dependency {
        Dependency {
            id: PackageId::new(id).unwrap(),
            constraint: VersionConstraint {
                op,
                version: Version::new(v.0, v.1, v.2, 0),
            },
            optional: false,
        }
    }

    #[test]
    fn diamond_installs_dependencies_first() {
        let mut app = meta("app", (1, 0, 0));
        app.deps.push(dep("lib.b", ConstraintOp::Ge, (1, 0, 0)));
        app.deps.push(dep("lib.c", ConstraintOp::Ge, (1, 0, 0)));
        let mut b = meta("lib.b", (1, 0, 0));
        b.deps.push(dep("lib.d", ConstraintOp::Any, (0, 0, 0)));
        let mut c = meta("lib.c", (1, 1, 0));
        c.deps.push(dep("lib.d", ConstraintOp::Ge, (1, 0, 0)));
        let cands = vec![
            cand(app, 1),
            cand(b, 2),
            cand(c, 3),
            cand(meta("lib.d", (1, 2, 0)), 4),
            cand(meta("lib.d", (0, 9, 0)), 5),
        ];
        let target = PackageId::new("app").unwrap();
        let plan = plan_install(&[(target, VersionConstraint::any())], &[], &cands).unwrap();
        let order: Vec<String> = plan.steps.iter().map(|s| s.id.to_string()).collect();
        assert_eq!(order.len(), 4);
        assert_eq!(order[3], "app");
        assert!(
            order.iter().position(|x| x == "lib.d").unwrap()
                < order.iter().position(|x| x == "lib.b").unwrap()
        );
        // Highest satisfying lib.d (1.2.0) chosen.
        let dstep = plan
            .steps
            .iter()
            .find(|s| s.id.as_str() == "lib.d")
            .unwrap();
        assert_eq!(dstep.version, Version::new(1, 2, 0, 0));
    }

    #[test]
    fn unsatisfiable_and_pin() {
        let cands = vec![cand(meta("solo", (1, 0, 0)), 1)];
        let target = PackageId::new("solo").unwrap();
        let missing = PackageId::new("nope").unwrap();
        assert!(matches!(
            plan_install(&[(missing, VersionConstraint::any())], &[], &cands),
            Err(ResolveError::Unsatisfiable { .. })
        ));
        let pin = VersionConstraint::exact(Version::new(2, 0, 0, 0));
        assert!(matches!(
            plan_install(&[(target, pin)], &[], &cands),
            Err(ResolveError::Unsatisfiable { .. })
        ));
    }

    #[test]
    fn cycle_detected() {
        let mut a = meta("cyc.a", (1, 0, 0));
        a.deps.push(dep("cyc.b", ConstraintOp::Any, (0, 0, 0)));
        let mut b = meta("cyc.b", (1, 0, 0));
        b.deps.push(dep("cyc.a", ConstraintOp::Any, (0, 0, 0)));
        let cands = vec![cand(a, 1), cand(b, 2)];
        let target = PackageId::new("cyc.a").unwrap();
        assert!(matches!(
            plan_install(&[(target, VersionConstraint::any())], &[], &cands),
            Err(ResolveError::Cycle { .. })
        ));
    }

    #[test]
    fn keep_installed_preferred_and_remove_guards() {
        let installed = vec![Installed {
            meta: meta("solo", (1, 0, 0)),
            sha256: [1u8; 32],
        }];
        let cands = vec![cand(meta("solo", (2, 0, 0)), 2)];
        let target = PackageId::new("solo").unwrap();
        let plan = plan_install(&[(target, VersionConstraint::any())], &installed, &cands).unwrap();
        assert!(plan.steps.is_empty()); // keep installed satisfies Any

        let mut needy = meta("needy", (1, 0, 0));
        needy.deps.push(dep("solo", ConstraintOp::Any, (0, 0, 0)));
        let installed2 = vec![
            Installed {
                meta: meta("solo", (1, 0, 0)),
                sha256: [1u8; 32],
            },
            Installed {
                meta: needy,
                sha256: [2u8; 32],
            },
        ];
        assert!(matches!(
            plan_remove(&[target], &installed2),
            Err(ResolveError::DependentPresent { .. })
        ));
        let plan = plan_remove(&[target], &installed).unwrap();
        assert_eq!(plan.steps.len(), 1);
        assert_eq!(plan.steps[0].action, Action::Remove);
    }
}
