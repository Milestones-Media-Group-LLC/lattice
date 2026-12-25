//! Compact Dempster-Shafer belief state over singleton languages, an optional ambiguity set,
//! and explicit frame-of-discernment ignorance (`omega`).

use std::collections::BTreeSet;

pub(crate) struct DsMass {
    singletons: Vec<f32>,
    subset: BTreeSet<usize>,
    subset_mass: f32,
    omega: f32,
}

impl DsMass {
    pub(crate) fn vacuous(n: usize) -> Self {
        Self {
            singletons: vec![0.0; n],
            subset: BTreeSet::new(),
            subset_mass: 0.0,
            omega: 1.0,
        }
    }

    pub(crate) fn combine_subset(&mut self, focal: &BTreeSet<usize>, mass: f32) -> f32 {
        let m_om = (1.0 - mass).clamp(0.0, 1.0);
        if focal.len() == 1 {
            let idx = *focal.iter().next().unwrap();
            let mut v = vec![0.0; self.singletons.len()];
            v[idx] = mass;
            return self.combine_singletons(&v, mass);
        }
        let mut next_s = vec![0.0; self.singletons.len()];
        let mut conflict = 0.0f32;
        for (i, &cur) in self.singletons.iter().enumerate() {
            next_s[i] += cur * m_om;
            if focal.contains(&i) {
                next_s[i] += cur * mass;
            } else {
                conflict += cur * mass;
            }
        }
        self.apply_norm(
            next_s,
            focal.clone(),
            self.omega * mass + self.subset_mass * m_om,
            self.omega * m_om,
            conflict,
        )
    }

    pub(crate) fn combine_singletons(&mut self, incoming: &[f32], mass_sum: f32) -> f32 {
        let m_om = (1.0 - mass_sum).clamp(0.0, 1.0);
        let mut next_s = vec![0.0; self.singletons.len()];
        let mut conflict = 0.0f32;

        for (i, &inc) in incoming.iter().enumerate().filter(|&(_, &v)| v > 0.0) {
            next_s[i] += self.omega * inc;
            conflict += self.fold_subset_into(i, inc, &mut next_s[i]);
            conflict += self.fold_singletons_into(i, inc, &mut next_s[i]);
        }
        for (i, &cur) in self.singletons.iter().enumerate() {
            next_s[i] += cur * m_om;
        }
        let sub = self.subset.clone();
        self.apply_norm(
            next_s,
            sub,
            self.subset_mass * m_om,
            self.omega * m_om,
            conflict,
        )
    }

    fn fold_subset_into(&self, i: usize, inc: f32, slot: &mut f32) -> f32 {
        if self.subset_mass <= 0.0 {
            return 0.0;
        }
        if self.subset.contains(&i) {
            *slot += self.subset_mass * inc;
            0.0
        } else {
            self.subset_mass * inc
        }
    }

    fn fold_singletons_into(&self, i: usize, inc: f32, slot: &mut f32) -> f32 {
        let mut conflict = 0.0f32;
        for (j, &cur) in self
            .singletons
            .iter()
            .enumerate()
            .filter(|&(_, &v)| v > 0.0)
        {
            if i == j {
                *slot += cur * inc;
            } else {
                conflict += cur * inc;
            }
        }
        conflict
    }

    fn apply_norm(
        &mut self,
        mut next_s: Vec<f32>,
        subset: BTreeSet<usize>,
        next_sub: f32,
        next_om: f32,
        conflict: f32,
    ) -> f32 {
        let norm = (1.0 - conflict).max(1e-5);
        for v in &mut next_s {
            *v /= norm;
        }
        self.singletons = next_s;
        self.subset = subset;
        self.subset_mass = next_sub / norm;
        self.omega = next_om / norm;
        conflict.clamp(0.0, 0.999)
    }

    pub(crate) fn belief(&self, idx: usize) -> f32 {
        self.singletons[idx]
    }

    pub(crate) fn plausibility(&self, idx: usize) -> f32 {
        let sub = if self.subset.contains(&idx) {
            self.subset_mass
        } else {
            0.0
        };
        (self.singletons[idx] + sub + self.omega).clamp(0.0, 1.0)
    }
}
