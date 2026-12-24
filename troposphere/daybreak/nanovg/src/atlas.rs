// SPDX-License-Identifier: Zlib
// Copyright (c) 2009-2013 Mikko Mononen memon@inside.org

//! Finds room for glyphs in a texture. Based on Skyline Bin Packer by Jukka Jylänki.

use alloc::vec;
use alloc::vec::Vec;

/// A part of the skyline: everything above `y` is taken.
#[derive(Clone, Copy, Debug)]
struct Node {
    x: i32,
    y: i32,
    width: i32,
}

#[derive(Debug)]
pub(crate) struct Atlas {
    pub width: i32,
    pub height: i32,
    nodes: Vec<Node>,
}

impl Atlas {
    pub fn new(width: i32, height: i32) -> Self {
        let nodes = vec![Node { x: 0, y: 0, width }];
        Self {
            width,
            height,
            nodes,
        }
    }

    /// Takes the lowest free place, or returns `None` when there is no room.
    pub fn add(&mut self, width: i32, height: i32) -> Option<[i32; 2]> {
        let fitting = self.nodes.iter().enumerate().filter_map(|(index, node)| {
            let y = self.fit(index, width, height)?;
            let is_low = y + height < self.height || node.width < self.width;
            is_low.then_some((index, y))
        });
        let (index, y) = fitting.min_by_key(|&(index, y)| (y, self.nodes[index].width))?;
        let x = self.nodes[index].x;
        let top = Node {
            x,
            y: y + height,
            width,
        };
        self.raise(index, top);
        Some([x, y])
    }

    /// The row at which an area lies on the skyline when its left edge is at a node.
    fn fit(&self, index: usize, width: i32, height: i32) -> Option<i32> {
        let mut y = self.nodes[index].y;
        if self.nodes[index].x + width > self.width {
            return None;
        }
        let mut rest = width;
        for node in &self.nodes[index..] {
            if rest <= 0 {
                break;
            }
            y = y.max(node.y);
            rest -= node.width;
        }
        (rest <= 0 && y + height <= self.height).then_some(y)
    }

    fn raise(&mut self, index: usize, top: Node) {
        self.nodes.insert(index, top);

        // Cut off what lies in the shadow of the new part.
        let end = top.x + top.width;
        while let Some(node) = self.nodes.get_mut(index + 1)
            && node.x < end
        {
            let covered = end - node.x;
            node.x += covered;
            node.width -= covered;
            if node.width > 0 {
                break;
            }
            self.nodes.remove(index + 1);
        }

        self.nodes.dedup_by(|next, node| {
            let is_level = node.y == next.y;
            if is_level {
                node.width += next.width;
            }
            is_level
        });
    }
}
