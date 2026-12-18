# 0016. Edges that name a group

Status. Accepted. Recorded and accepted on 2026-12-16.

## Context

Mermaid lets an edge name a `subgraph` by its identifier, for example `Local ===|git worktree add| MainWT`. The oracle draws the edge to the border of the cluster and makes no node of the identifier. The subgraph id wins over a node id, also when the node comes first or the subgraph is declared later. Weavon made a node with the id as its label, so the drawing had a spurious box and the edge did not touch the group. `graph::Edge` held only node indices, and `Group` held members, so no code could express a group end.

## Decision

1. `Endpoint` in `graph.rs` is `Node(usize)` or `Group(usize)`, and `Edge` holds two of them. `compute_layout` takes `&[(Endpoint, Endpoint)]`.
2. The Mermaid parser resolves an identifier to a group when a `subgraph` of that id exists anywhere in the statement list: the groups are made before the statements run. A group id wins over a node id, and a shape suffix after it changes nothing.
3. A group that an edge names is one item of the outer layout. Its members are laid out by a recursive `compute_layout` with the same direction and limits, and only the edges inside the group. The block size is the inner bounds plus the group padding and title band, so the group box computed around the members is the block box again. An edge inside the group keeps the bend points of the inner layout, which move with the block.
4. An edge that crosses the group border connects to the block item in the outer layout. It is drawn to the member, or to the group box for a `Group` end, and `rect_boundary` clips a group end.
5. A nested named group is part of its outer block: the outermost named group is the item, and the recursion places the inner one.
6. The rank ordering and the group separation step see the block as one item and do not see its members. Each other group holds the outer items of its members, so a group around a named group holds the block item, and a group inside a block holds no item. The final group boxes are computed from the member centers after the block is placed.
7. The renderer version changes, because the drawing of a diagram with a group end changes and the cache key holds the version.

## Reasons

- One model for every graph type. Flowchart, ER, class and state pass node ends today and can pass group ends later.
- The recursive layout keeps the inside of a group independent from the outside, as the oracle does, and it reuses the five layout steps instead of a second placement algorithm.
- Bounding the block by its inner layout makes the existing group box computation agree with the block, with no special case in drawing.
- Pre-creating the groups makes the id resolution total, with no second pass over the edges and no node to remove.

## Rejected options

- **Draw only, with a hidden phantom node.** The boxes disappear, but the rank order still comes from the wrong item, and the group is not placed as one unit.
- **Rank shift.** Keep the members in the global rank graph and push the group after the source node. Cheaper, but the shift can make members overlap another rank, and a group with several incoming edges has no clear target rank.
- **Resolve the group ids after parsing.** A node made before the subgraph declaration would have to be removed, and every index after it renumbered.
- **Always lay out each subgraph recursively.** It changes the drawing of every diagram with a subgraph, not only the ones that name a group, and an edge that crosses the border would lose its rank constraint.
- **Link a group edge to one of its members.** The arrow would land inside the group, not on its border.
