//! Reads the collation columns that the build script packs.

use weavon_ast::SortCold as _;
use weavon_ast::slicing::SliceExt as _;

use super::{Element, Node, Table, child_key};

struct Column<'a>(&'a [u8]);

impl<'a> Column<'a> {
    fn byte(&mut self) -> Option<u8> {
        let (&head, tail) = self.0.split_first()?;
        self.0 = tail;
        Some(head)
    }

    fn varint(&mut self) -> Option<u32> {
        let mut value = 0;
        for shift in (0..=28).step_by(7) {
            let byte = self.byte()?;
            if shift == 28 && byte > 15 {
                return None;
            }
            value |= u32::from(byte & 127) << shift;
            if byte < 128 {
                return Some(value);
            }
        }
        None
    }

    fn signed_delta(&mut self, prev: &mut u32, offset: u32) -> Option<u32> {
        let value = self.varint()?;
        if value < offset {
            return Some(0);
        }
        let delta = value - offset;
        let magnitude = i32::try_from(delta >> 1).ok()?;
        let signed = if delta & 1 == 0 {
            magnitude
        } else {
            !magnitude
        };
        *prev = prev.checked_add_signed(signed)?;
        Some(*prev)
    }

    fn take_column(data: &mut &'a [u8]) -> Option<Self> {
        let (len, rest) = data.split_first_chunk::<4>()?;
        let (head, tail) = rest.split_at_checked(u32::from_le_bytes(*len) as usize)?;
        *data = tail;
        Some(Self(head))
    }
}

pub(super) fn parse(data: &[u8]) -> Option<Table> {
    let mut data = data.strip_prefix(b"RDUCET2\0")?;
    let lengths = Column::take_column(&mut data)?;
    let mut starts = Column::take_column(&mut data)?;
    let mut tails = Column::take_column(&mut data)?;
    let mut primary = Column::take_column(&mut data)?;
    let mut secondary = Column::take_column(&mut data)?;
    let mut tertiary = Column::take_column(&mut data)?;
    let decomp_lengths = Column::take_column(&mut data)?;
    let mut decomp_starts = Column::take_column(&mut data)?;
    let mut decomp_values = Column::take_column(&mut data)?;
    let class_values = Column::take_column(&mut data)?;
    let mut class_starts = Column::take_column(&mut data)?;
    let mut table = Table {
        nodes: vec![Node::default()],
        ..Table::default()
    };

    let (mut prev_start, mut prev_primary) = (0, 0);
    let mut singles_sorted = false;
    let mut extra_children: Vec<(u64, u32)> = Vec::new();
    for &length in lengths.0 {
        let count = length >> 5;
        let mut code_points = [0; 7];
        code_points[0] = starts.signed_delta(&mut prev_start, 0)?;
        for cp in code_points.get_mut(1..usize::from(count))? {
            *cp = tails.varint()?;
        }
        let start = u32::try_from(table.elements.len()).ok()?;
        let weights = u32::from(length & 31);
        for _ in 0..weights {
            let l1 = u16::try_from(primary.signed_delta(&mut prev_primary, 1)?).ok()?;
            let l2 = u16::try_from(secondary.varint()?).ok()?;
            let l3 = tertiary.byte()?;
            table.elements.push(Element::from_weights(l1, l2, l3));
        }
        let cps = code_points.get(..usize::from(count))?;
        let node = if cps.len() == 1 && !singles_sorted {
            let child = u32::try_from(table.nodes.len()).ok()?;
            table.nodes.push(Node::default());
            table.children.push((child_key(0, cps[0]), child));
            child as usize
        } else {
            if !singles_sorted {
                table.children.sort_cold_by_key(|&(k, _)| k);
                singles_sorted = true;
            }
            let mut cur = 0u32;
            for &cp in cps {
                let key = child_key(cur, cp);
                cur = if let Ok(i) = table.children.binary_search_by_key(&key, |&(k, _)| k) {
                    table.children.at(i).1
                } else if let Ok(i) = extra_children.binary_search_by_key(&key, |&(k, _)| k) {
                    extra_children.at(i).1
                } else {
                    let child = u32::try_from(table.nodes.len()).ok()?;
                    table.nodes.push(Node::default());
                    let idx = extra_children.partition_point(|&(k, _)| k < key);
                    extra_children.insert(idx, (key, child));
                    child
                };
            }
            cur as usize
        };
        table.nodes.get_mut(node)?.value = Some((start, weights));
    }
    table.children.extend(extra_children);
    table.children.sort_cold_by_key(|&(k, _)| k);

    let (mut cp, mut prev_value) = (0u32, 0);
    for &length in decomp_lengths.0 {
        cp = cp.checked_add(decomp_starts.varint()?)?;
        let start = u32::try_from(table.decomp_values.len()).ok()?;
        for _ in 0..length {
            table
                .decomp_values
                .push(decomp_values.signed_delta(&mut prev_value, 0)?);
        }
        table.decompositions.push((cp, start, length));
    }
    table.decompositions.sort_cold_by_key(|&(k, _, _)| k);

    let mut cp = 0u32;
    for &class in class_values.0 {
        cp = cp.checked_add(class_starts.varint()?)?;
        table.classes.push((cp, class));
    }
    table.classes.sort_cold_by_key(|&(k, _)| k);
    let columns = [
        starts,
        tails,
        primary,
        secondary,
        tertiary,
        decomp_starts,
        decomp_values,
        class_starts,
    ];
    (data.is_empty() && columns.iter().all(|column| column.0.is_empty())).then_some(table)
}
