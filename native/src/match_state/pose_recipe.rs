use std::sync::Arc;

/// Serialized AnimGraph2 pose task DAG captured from `CBodyComponent.m_animationController`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PoseRecipe {
    pub(crate) algorithm: u32,
    pub(crate) version: i32,
    pub(crate) graph_id: u64,
    pub(crate) graph_iteration: i32,
    pub(crate) serialization_iteration: i32,
    pub(crate) active_slot: u32,
    pub(crate) topology: Arc<[u8]>,
    pub(crate) dynamic: Box<[u8]>,
    pub(crate) external_graphs: Option<Arc<[u64]>>,
    pub(crate) external_clips: Option<Arc<[u64]>>,
}
