//! Presentation-only hierarchy. Resource keys, exclusions and plan ordering
//! remain owned by inventory and engine.
use crate::inventory::{Inventory, Item, Kind};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug)]
pub struct Row {
    pub index: usize,
    pub parent: Option<usize>,
    pub prefix: String,
    pub has_children: bool,
    pub collapsed: bool,
    pub hidden: usize,
}

pub fn parent_key(item: &Item) -> Option<String> {
    match item.kind {
        Kind::Host => None,
        Kind::Guest(_) => Some(format!("node/{}", item.node)),
        Kind::Compose(..) => item.ct.map(|id| format!("ct/{id}")),
    }
}

struct Tree<'a> {
    inv: &'a Inventory,
    collapsed: &'a BTreeSet<String>,
    children: Vec<Vec<usize>>,
}

impl Tree<'_> {
    fn descendants(&self, index: usize) -> usize {
        self.children[index]
            .iter()
            .map(|&child| 1 + self.descendants(child))
            .sum()
    }

    fn append(
        &self,
        rows: &mut Vec<Row>,
        index: usize,
        parent: Option<usize>,
        prefix: String,
        continuation: String,
    ) {
        let children = &self.children[index];
        let has_children = !children.is_empty();
        let collapsed = has_children && self.collapsed.contains(&self.inv.items[index].key());
        rows.push(Row {
            index,
            parent,
            prefix,
            has_children,
            collapsed,
            hidden: if collapsed {
                self.descendants(index)
            } else {
                0
            },
        });
        if collapsed {
            return;
        }
        for (i, &child) in children.iter().enumerate() {
            let last = i + 1 == children.len();
            self.append(
                rows,
                child,
                Some(index),
                format!("{continuation}{}", if last { "└─" } else { "├─" }),
                format!("{continuation}{}", if last { "  " } else { "│ " }),
            );
        }
    }
}

pub fn rows(inv: &Inventory, collapsed: &BTreeSet<String>) -> Vec<Row> {
    let by_key: BTreeMap<_, _> = inv
        .items
        .iter()
        .enumerate()
        .map(|(index, item)| (item.key(), index))
        .collect();
    let mut tree = Tree {
        inv,
        collapsed,
        children: vec![Vec::new(); inv.items.len()],
    };
    let mut roots = Vec::new();
    for (index, item) in inv.items.iter().enumerate() {
        let parent = parent_key(item)
            .and_then(|key| by_key.get(&key).copied())
            .filter(|&p| inv.items[p].node == item.node);
        if let Some(parent) = parent {
            tree.children[parent].push(index);
        } else {
            // Even an inconsistent inventory must not hide an orphan.
            roots.push(index);
        }
    }
    let mut visible = Vec::with_capacity(inv.items.len());
    for root in roots {
        tree.append(&mut visible, root, None, String::new(), String::new());
    }
    visible
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine;

    #[test]
    fn actual_parent_relationships_and_connectors() {
        let mut inv = engine::demo();
        // Discovery order is not required for associating children.
        inv.items.reverse();
        let rows = rows(&inv, &BTreeSet::new());
        assert_eq!(rows.len(), inv.items.len());
        for (i, row) in rows.iter().enumerate() {
            let item = &inv.items[row.index];
            match parent_key(item) {
                Some(key) => {
                    let parent = row.parent.unwrap();
                    assert_eq!(inv.items[parent].key(), key);
                    assert!(rows[..i].iter().any(|r| r.index == parent));
                    assert!(row.prefix.contains("─"));
                }
                None => assert!(row.parent.is_none() && row.prefix.is_empty()),
            }
        }
    }

    #[test]
    fn collapsed_node_hides_only_its_descendants() {
        let inv = engine::demo();
        let collapsed = BTreeSet::from(["node/node-alpha".into()]);
        let rows = rows(&inv, &collapsed);
        assert_eq!(rows[0].hidden, 4);
        assert!(rows[0].collapsed);
        assert_eq!(rows.len(), inv.items.len() - 4);
        assert!(
            rows[1..]
                .iter()
                .all(|r| inv.items[r.index].node == "node-beta")
        );
    }
}
