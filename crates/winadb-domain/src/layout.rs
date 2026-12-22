use serde::{Deserialize, Serialize};

use crate::device::DeviceTarget;

// The booleans mirror the `uiautomator` dump attributes one to one.
#[allow(clippy::struct_excessive_bools)]
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LayoutNode {
    pub id: usize,
    pub class: String,
    pub resource_id: String,
    pub text: String,
    pub content_description: String,
    /// `[x, y, width, height]` in screen pixels.
    pub bounds: [i32; 4],
    pub clickable: bool,
    pub scrollable: bool,
    pub enabled: bool,
    pub selected: bool,
    pub focused: bool,
    pub package: String,
    pub children: Vec<LayoutNode>,
}

impl LayoutNode {
    #[must_use]
    pub fn count(&self) -> usize {
        let mut total = 0usize;
        let mut pending = vec![self];
        while let Some(node) = pending.pop() {
            total = total.saturating_add(1);
            pending.extend(node.children.iter());
        }
        total
    }

    pub fn find_all<'a>(
        &'a self,
        predicate: &dyn Fn(&LayoutNode) -> bool,
        out: &mut Vec<&'a Self>,
    ) {
        let mut pending = vec![self];
        while let Some(node) = pending.pop() {
            if predicate(node) {
                out.push(node);
            }
            for child in node.children.iter().rev() {
                pending.push(child);
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LayoutSnapshot {
    pub target: DeviceTarget,
    pub root: LayoutNode,
    pub raw_xml: String,
    pub captured_at_unix_seconds: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn leaf(id: usize, clickable: bool) -> LayoutNode {
        LayoutNode {
            id,
            clickable,
            ..LayoutNode::default()
        }
    }

    #[test]
    fn count_and_find_all_walk_the_tree_in_preorder() {
        let root = LayoutNode {
            id: 0,
            clickable: true,
            children: vec![
                leaf(1, false),
                LayoutNode {
                    id: 2,
                    clickable: true,
                    children: vec![leaf(3, false)],
                    ..LayoutNode::default()
                },
            ],
            ..LayoutNode::default()
        };
        assert_eq!(root.count(), 4);
        let mut hits = Vec::new();
        root.find_all(&|node| node.clickable, &mut hits);
        let ids: Vec<usize> = hits.iter().map(|node| node.id).collect();
        assert_eq!(ids, vec![0, 2]);
    }
}
