//! A single projection of the current CPU snapshot for all animation frames.
//! Owned by HwCpuView; no timer, global state or snapshot history.
use corepilot_core::topology::CpuTopology;
use corepilot_theme::{tf, Lang};
use gpui_kit::SharedString;
use std::sync::Arc;

pub(super) struct Matrix {
    pub clusters: Vec<Cluster>,
    mask: Option<u64>,
    generation: Option<u64>,
}

pub(super) struct Cluster {
    pub ids: Arc<[u32]>,
    pub labels: Arc<[SharedString]>,
    pub loads: Arc<[f32]>,
    pub selected: Arc<[bool]>,
    pub prefix: SharedString,
    pub detail: SharedString,
}

impl Cluster {
    fn new(ids: &[u32], prefix: SharedString, detail: SharedString) -> Self {
        Self {
            ids: ids.into(),
            labels: ids
                .iter()
                .map(|id| SharedString::from(format!("{id:02}")))
                .collect(),
            loads: Arc::from([]),
            selected: Arc::from([]),
            prefix,
            detail,
        }
    }
}

impl Matrix {
    pub fn new(topo: &CpuTopology, lang: Lang) -> Self {
        let clusters = topo
            .ccds
            .iter()
            .map(|ccd| {
                let prefix: SharedString = match ccd.kind.as_str() {
                    "pcore" => tf(lang, "性能核", "P-CORE").into(),
                    "ecore" => tf(lang, "能效核", "E-CORE").into(),
                    _ => format!("CCD{}", ccd.ccd_id).into(),
                };
                let mb = ccd.l3_bytes / (1024 * 1024);
                let detail = if mb == 0 {
                    ccd.label.clone()
                } else {
                    format!("{} · {mb} MB L3", ccd.label)
                };
                Cluster::new(&ccd.logical_cpus, prefix, detail.into())
            })
            .collect();
        Self {
            clusters,
            generation: None,
            mask: None,
        }
    }

    pub fn sync(&mut self, generation: u64, per_core: &[f32], mask: u64) {
        let loads_changed = self.generation != Some(generation);
        let mask_changed = self.mask != Some(mask);
        if !loads_changed && !mask_changed {
            return;
        }
        for cluster in &mut self.clusters {
            if loads_changed {
                cluster.loads = cluster
                    .ids
                    .iter()
                    .map(|&id| {
                        per_core
                            .get(id as usize)
                            .copied()
                            .filter(|x| x.is_finite())
                            .unwrap_or_default()
                            .clamp(0., 100.)
                            / 100.
                    })
                    .collect();
            }
            if mask_changed {
                cluster.selected = cluster
                    .ids
                    .iter()
                    .map(|&id| id < 64 && mask & (1u64 << id) != 0)
                    .collect();
            }
        }
        self.generation = Some(generation);
        self.mask = Some(mask);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selection_and_sample_changes_invalidate_independent_columns() {
        let mut m = Matrix {
            clusters: vec![Cluster::new(&[1, 0, 64], "CCD0".into(), "".into())],
            generation: None,
            mask: None,
        };
        m.sync(0, &[25., 190.], 1);
        assert_eq!(&*m.clusters[0].loads, &[1., 0.25, 0.]);
        assert_eq!(&*m.clusters[0].selected, &[false, true, false]);
        let loads = m.clusters[0].loads.clone();
        m.sync(0, &[], 2);
        assert!(Arc::ptr_eq(&loads, &m.clusters[0].loads));
        let selected = m.clusters[0].selected.clone();
        assert_eq!(&*selected, &[true, false, false]);
        m.sync(1, &[f32::NAN, 75.], 2);
        assert!(Arc::ptr_eq(&selected, &m.clusters[0].selected));
        assert_eq!(&*m.clusters[0].loads, &[0.75, 0., 0.]);
    }
}
