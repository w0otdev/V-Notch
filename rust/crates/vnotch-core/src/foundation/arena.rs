//! Pure-safe Data-Oriented Design containers: generational `SlotArena`,
//! contiguous index-based `FlatUiTree`, and O(1)-reset per-frame `FrameArena`
//! / `TypedArena` scratch allocators.

use std::fmt::{self, Write as _};
use std::hash::{Hash, Hasher};
use std::marker::PhantomData;

/// Sentinel `u32` index denoting the absence of a slot or tree node.
pub const NO_NODE: u32 = u32::MAX;

/// Generational handle referencing a live value in a [`SlotArena`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SlotKey {
    /// Index into the arena's sparse metadata table.
    pub index: u32,
    /// Monotonic generation counter preventing ABA reuse bugs.
    pub generation: u32,
}

impl SlotKey {
    /// Sentinel handle that never matches any live slot.
    pub const INVALID: Self = Self {
        index: NO_NODE,
        generation: 0,
    };

    /// Constructs a slot key from its raw index and generation components.
    #[must_use]
    pub const fn new(index: u32, generation: u32) -> Self {
        Self { index, generation }
    }

    /// Returns `true` when this key has non-sentinel index and generation values.
    #[must_use]
    pub const fn is_valid(self) -> bool {
        self.index != NO_NODE && self.generation != 0
    }
}

#[derive(Debug, Clone, Copy)]
struct SlotMeta {
    dense_or_next: u32,
    generation: u32,
    occupied: bool,
}

/// Contiguous `Vec`-backed dense generational slot map with O(1) `insert`,
/// `remove`, `get`, `get_mut`, and cache-linear dense iteration.
#[derive(Debug, Clone)]
pub struct SlotArena<T> {
    slots: Vec<SlotMeta>,
    dense_values: Vec<T>,
    dense_keys: Vec<SlotKey>,
    free_head: u32,
}

impl<T> Default for SlotArena<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> SlotArena<T> {
    /// Creates an empty `SlotArena` without allocating.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            slots: Vec::new(),
            dense_values: Vec::new(),
            dense_keys: Vec::new(),
            free_head: NO_NODE,
        }
    }

    /// Creates an empty `SlotArena` with preallocated contiguous storage.
    #[must_use]
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            slots: Vec::with_capacity(capacity),
            dense_values: Vec::with_capacity(capacity),
            dense_keys: Vec::with_capacity(capacity),
            free_head: NO_NODE,
        }
    }

    /// Returns the number of live elements currently stored.
    #[must_use]
    pub fn len(&self) -> usize {
        self.dense_values.len()
    }

    /// Returns `true` when the arena contains no live elements.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.dense_values.is_empty()
    }

    /// Returns the current capacity of the dense value buffer.
    #[must_use]
    pub fn capacity(&self) -> usize {
        self.dense_values.capacity()
    }

    /// Inserts `value` in O(1) and returns its generational [`SlotKey`].
    ///
    /// Returns `None` if the arena has reached the `u32::MAX - 1` slot limit.
    pub fn insert(&mut self, value: T) -> Option<SlotKey> {
        let dense_idx = u32::try_from(self.dense_values.len()).ok()?;
        if dense_idx == NO_NODE {
            return None;
        }
        let key = if self.free_head == NO_NODE {
            let slot_idx = u32::try_from(self.slots.len()).ok()?;
            if slot_idx == NO_NODE {
                return None;
            }
            self.slots.push(SlotMeta {
                dense_or_next: dense_idx,
                generation: 1,
                occupied: true,
            });
            SlotKey::new(slot_idx, 1)
        } else {
            let slot_idx = self.free_head;
            let slot = self.slots.get_mut(slot_idx as usize)?;
            self.free_head = slot.dense_or_next;
            slot.dense_or_next = dense_idx;
            slot.occupied = true;
            SlotKey::new(slot_idx, slot.generation)
        };
        self.dense_values.push(value);
        self.dense_keys.push(key);
        Some(key)
    }

    /// Removes and returns the value associated with `key` in O(1).
    ///
    /// Stale or already-removed keys return `None` without affecting live slots.
    pub fn remove(&mut self, key: SlotKey) -> Option<T> {
        let dense_idx = self.vacate_slot(key)?;
        let removed = self.dense_values.swap_remove(dense_idx);
        let _ = self.dense_keys.swap_remove(dense_idx);
        if let Some(&moved_key) = self.dense_keys.get(dense_idx)
            && let Ok(new_dense) = u32::try_from(dense_idx)
            && let Some(moved_slot) = self.slots.get_mut(moved_key.index as usize)
        {
            moved_slot.dense_or_next = new_dense;
        }
        Some(removed)
    }

    fn vacate_slot(&mut self, key: SlotKey) -> Option<usize> {
        let slot = self.slots.get_mut(key.index as usize)?;
        if !slot.occupied || slot.generation != key.generation {
            return None;
        }
        let dense_idx = slot.dense_or_next as usize;
        slot.occupied = false;
        if let Some(next_gen) = slot.generation.checked_add(1) {
            slot.generation = next_gen;
            slot.dense_or_next = self.free_head;
            self.free_head = key.index;
        } else {
            // Retire slot permanently on generation exhaustion for strict ABA safety.
            slot.generation = 0;
            slot.dense_or_next = NO_NODE;
        }
        Some(dense_idx)
    }

    /// Returns a shared reference to the live element for `key`, or `None` if stale.
    #[must_use]
    pub fn get(&self, key: SlotKey) -> Option<&T> {
        let dense_idx = self.dense_index(key)?;
        self.dense_values.get(dense_idx)
    }

    /// Returns a mutable reference to the live element for `key`, or `None` if stale.
    #[must_use]
    pub fn get_mut(&mut self, key: SlotKey) -> Option<&mut T> {
        let dense_idx = self.dense_index(key)?;
        self.dense_values.get_mut(dense_idx)
    }

    /// Returns `true` if `key` currently points to a live slot.
    #[must_use]
    pub fn contains_key(&self, key: SlotKey) -> bool {
        self.dense_index(key).is_some()
    }

    fn dense_index(&self, key: SlotKey) -> Option<usize> {
        let slot = self.slots.get(key.index as usize)?;
        (slot.occupied && slot.generation == key.generation).then_some(slot.dense_or_next as usize)
    }

    /// Removes all live elements while retaining allocated capacity and invalidating prior keys.
    pub fn clear(&mut self) {
        for key in self.dense_keys.drain(..) {
            if let Some(slot) = self.slots.get_mut(key.index as usize) {
                slot.occupied = false;
                if let Some(next_gen) = slot.generation.checked_add(1) {
                    slot.generation = next_gen;
                    slot.dense_or_next = self.free_head;
                    self.free_head = key.index;
                } else {
                    slot.generation = 0;
                    slot.dense_or_next = NO_NODE;
                }
            }
        }
        self.dense_values.clear();
    }

    /// Returns a contiguous slice of all live values for cache-linear scanning.
    #[must_use]
    pub fn as_slice(&self) -> &[T] {
        &self.dense_values
    }

    /// Returns a mutable contiguous slice of all live values.
    #[must_use]
    pub fn as_mut_slice(&mut self) -> &mut [T] {
        &mut self.dense_values
    }

    /// Returns a contiguous slice of live keys aligned index-for-index with [`Self::as_slice`].
    #[must_use]
    pub fn keys(&self) -> &[SlotKey] {
        &self.dense_keys
    }

    /// Iterates over live values in contiguous dense storage order.
    pub fn values(&self) -> std::slice::Iter<'_, T> {
        self.dense_values.iter()
    }

    /// Iterates mutably over live values in contiguous dense storage order.
    pub fn values_mut(&mut self) -> std::slice::IterMut<'_, T> {
        self.dense_values.iter_mut()
    }

    /// Iterates over `(SlotKey, &T)` pairs in contiguous dense storage order.
    pub fn iter(&self) -> impl ExactSizeIterator<Item = (SlotKey, &T)> {
        self.dense_keys
            .iter()
            .copied()
            .zip(self.dense_values.iter())
    }

    /// Iterates over `(SlotKey, &mut T)` pairs in contiguous dense storage order.
    pub fn iter_mut(&mut self) -> impl ExactSizeIterator<Item = (SlotKey, &mut T)> {
        self.dense_keys
            .iter()
            .copied()
            .zip(self.dense_values.iter_mut())
    }
}

/// Compact 32-bit index identifying a node inside a [`FlatUiTree`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NodeId(pub u32);

impl NodeId {
    /// Sentinel node identifier representing no node.
    pub const INVALID: Self = Self(NO_NODE);

    /// Returns the `usize` array index for this node.
    #[must_use]
    pub const fn index(self) -> usize {
        self.0 as usize
    }

    /// Returns `true` when this identifier is not [`Self::INVALID`].
    #[must_use]
    pub const fn is_valid(self) -> bool {
        self.0 != NO_NODE
    }
}

/// Contiguous UI tree node linked purely by `u32` array indices with no heap children `Vec`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlatUiNode<T> {
    /// Index of the parent node, or [`NO_NODE`] for a root node.
    pub parent: u32,
    /// Index of the first child node, or [`NO_NODE`] when leaf.
    pub first_child: u32,
    /// Index of the next sibling node, or [`NO_NODE`] when last child.
    pub next_sibling: u32,
    /// Index of the last child node, or [`NO_NODE`] when leaf.
    pub last_child: u32,
    /// Node payload stored inline without `Box<dyn Trait>` indirection.
    pub data: T,
}

impl<T> FlatUiNode<T> {
    /// Returns the parent [`NodeId`], if any.
    #[must_use]
    pub const fn parent_id(&self) -> Option<NodeId> {
        to_node_id(self.parent)
    }

    /// Returns the first child [`NodeId`], if any.
    #[must_use]
    pub const fn first_child_id(&self) -> Option<NodeId> {
        to_node_id(self.first_child)
    }

    /// Returns the next sibling [`NodeId`], if any.
    #[must_use]
    pub const fn next_sibling_id(&self) -> Option<NodeId> {
        to_node_id(self.next_sibling)
    }

    /// Returns the last child [`NodeId`], if any.
    #[must_use]
    pub const fn last_child_id(&self) -> Option<NodeId> {
        to_node_id(self.last_child)
    }
}

const fn to_node_id(raw: u32) -> Option<NodeId> {
    if raw == NO_NODE {
        None
    } else {
        Some(NodeId(raw))
    }
}

/// Contiguous `Vec<FlatUiNode<T>>` UI tree using `u32` indices for cache-linear
/// layout and stackless zero-allocation traversal.
#[derive(Debug, Clone)]
pub struct FlatUiTree<T> {
    nodes: Vec<FlatUiNode<T>>,
    root: u32,
}

impl<T> Default for FlatUiTree<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> FlatUiTree<T> {
    /// Creates an empty `FlatUiTree` without allocating.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            nodes: Vec::new(),
            root: NO_NODE,
        }
    }

    /// Creates an empty `FlatUiTree` with preallocated contiguous node storage.
    #[must_use]
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            nodes: Vec::with_capacity(capacity),
            root: NO_NODE,
        }
    }

    /// Clears all nodes in O(1) (for `Copy` payloads) while retaining backing capacity.
    pub fn clear(&mut self) {
        self.nodes.clear();
        self.root = NO_NODE;
    }

    /// Returns the number of nodes in the tree.
    #[must_use]
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    /// Returns `true` if the tree contains no nodes.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// Returns the allocated capacity of the contiguous node backing buffer.
    #[must_use]
    pub fn capacity(&self) -> usize {
        self.nodes.capacity()
    }

    /// Returns the root [`NodeId`], if a root has been added.
    #[must_use]
    pub const fn root(&self) -> Option<NodeId> {
        to_node_id(self.root)
    }

    /// Adds a root node (setting [`Self::root`] if unset) and returns its [`NodeId`].
    pub fn add_root(&mut self, data: T) -> Option<NodeId> {
        let id = u32::try_from(self.nodes.len()).ok()?;
        if id == NO_NODE {
            return None;
        }
        self.nodes.push(FlatUiNode {
            parent: NO_NODE,
            first_child: NO_NODE,
            next_sibling: NO_NODE,
            last_child: NO_NODE,
            data,
        });
        if self.root == NO_NODE {
            self.root = id;
        }
        Some(NodeId(id))
    }

    /// Appends a child under `parent` in O(1) using the parent's `last_child` index.
    pub fn add_child(&mut self, parent: NodeId, data: T) -> Option<NodeId> {
        let parent_idx = parent.index();
        if parent_idx >= self.nodes.len() {
            return None;
        }
        let id = u32::try_from(self.nodes.len()).ok()?;
        if id == NO_NODE {
            return None;
        }
        let prev_last = self.nodes[parent_idx].last_child;
        self.nodes.push(FlatUiNode {
            parent: parent.0,
            first_child: NO_NODE,
            next_sibling: NO_NODE,
            last_child: NO_NODE,
            data,
        });
        if prev_last == NO_NODE {
            self.nodes[parent_idx].first_child = id;
        } else {
            self.nodes[prev_last as usize].next_sibling = id;
        }
        self.nodes[parent_idx].last_child = id;
        Some(NodeId(id))
    }

    /// Returns a shared reference to the node at `id`, if in bounds.
    #[must_use]
    pub fn get(&self, id: NodeId) -> Option<&FlatUiNode<T>> {
        self.nodes.get(id.index())
    }

    /// Returns a mutable reference to the node at `id`, if in bounds.
    #[must_use]
    pub fn get_mut(&mut self, id: NodeId) -> Option<&mut FlatUiNode<T>> {
        self.nodes.get_mut(id.index())
    }

    /// Exposes the entire node array as a contiguous slice for linear scans.
    #[must_use]
    pub fn as_slice(&self) -> &[FlatUiNode<T>] {
        &self.nodes
    }

    /// Exposes the entire node array as a mutable contiguous slice.
    #[must_use]
    pub fn as_mut_slice(&mut self) -> &mut [FlatUiNode<T>] {
        &mut self.nodes
    }

    /// Iterates over the direct child [`NodeId`]s of `parent` without allocation.
    #[must_use]
    pub fn children(&self, parent: NodeId) -> FlatUiChildren<'_, T> {
        let next = self
            .nodes
            .get(parent.index())
            .map_or(NO_NODE, |node| node.first_child);
        FlatUiChildren {
            nodes: &self.nodes,
            next,
        }
    }

    /// Iterates over the subtree rooted at `start` in preorder with O(1) stackless state.
    #[must_use]
    pub fn traverse_preorder(&self, start: NodeId) -> FlatUiPreorder<'_, T> {
        let valid = start.index() < self.nodes.len();
        FlatUiPreorder {
            nodes: &self.nodes,
            start: start.0,
            current: if valid { start.0 } else { NO_NODE },
            depth: 0,
        }
    }

    /// Visits every node in the subtree rooted at `start` in preorder, passing `(id, depth, &data)`.
    pub fn visit_preorder<F>(&self, start: NodeId, mut visit: F)
    where
        F: FnMut(NodeId, usize, &T),
    {
        for (id, depth) in self.traverse_preorder(start) {
            if let Some(node) = self.nodes.get(id.index()) {
                visit(id, depth, &node.data);
            }
        }
    }

    /// Mutably visits every node in the subtree rooted at `start` in preorder without allocating.
    pub fn visit_preorder_mut<F>(&mut self, start: NodeId, mut visit: F)
    where
        F: FnMut(NodeId, usize, &mut T),
    {
        if start.index() >= self.nodes.len() {
            return;
        }
        let mut current = start.0;
        let mut depth = 0usize;
        while current != NO_NODE {
            let idx = current as usize;
            visit(NodeId(current), depth, &mut self.nodes[idx].data);
            (current, depth) = advance_preorder(&self.nodes, start.0, current, depth);
        }
    }
}

fn advance_preorder<T>(
    nodes: &[FlatUiNode<T>],
    start: u32,
    mut current: u32,
    mut depth: usize,
) -> (u32, usize) {
    let Some(node) = nodes.get(current as usize) else {
        return (NO_NODE, 0);
    };
    if node.first_child != NO_NODE {
        return (node.first_child, depth.saturating_add(1));
    }
    loop {
        if current == start {
            return (NO_NODE, 0);
        }
        let Some(cur_node) = nodes.get(current as usize) else {
            return (NO_NODE, 0);
        };
        if cur_node.next_sibling != NO_NODE {
            return (cur_node.next_sibling, depth);
        }
        current = cur_node.parent;
        if current == NO_NODE {
            return (NO_NODE, 0);
        }
        depth = depth.saturating_sub(1);
    }
}

/// Zero-allocation iterator over the direct children of a [`FlatUiTree`] node.
pub struct FlatUiChildren<'a, T> {
    nodes: &'a [FlatUiNode<T>],
    next: u32,
}

impl<T> Iterator for FlatUiChildren<'_, T> {
    type Item = NodeId;

    fn next(&mut self) -> Option<Self::Item> {
        let id = to_node_id(self.next)?;
        let node = self.nodes.get(id.index())?;
        self.next = node.next_sibling;
        Some(id)
    }
}

/// Stackless zero-allocation preorder iterator over a [`FlatUiTree`] subtree,
/// yielding `(NodeId, depth)`.
pub struct FlatUiPreorder<'a, T> {
    nodes: &'a [FlatUiNode<T>],
    start: u32,
    current: u32,
    depth: usize,
}

impl<T> Iterator for FlatUiPreorder<'_, T> {
    type Item = (NodeId, usize);

    fn next(&mut self) -> Option<Self::Item> {
        let id = to_node_id(self.current)?;
        let depth = self.depth;
        (self.current, self.depth) = advance_preorder(self.nodes, self.start, id.0, depth);
        Some((id, depth))
    }
}

/// Byte span referencing a contiguous UTF-8 substring inside a backing buffer or [`FrameArena`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct StrSpan {
    /// Starting byte offset in the backing UTF-8 string buffer.
    pub offset: u32,
    /// Byte length of the UTF-8 substring.
    pub len: u32,
}

impl StrSpan {
    /// Empty span at offset 0.
    pub const EMPTY: Self = Self { offset: 0, len: 0 };

    /// Constructs a new `StrSpan` from byte `offset` and `len`.
    #[must_use]
    pub const fn new(offset: u32, len: u32) -> Self {
        Self { offset, len }
    }

    /// Returns `true` if the span covers zero bytes.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.len == 0
    }

    /// Resolves this span against `backing`, returning `""` if out of bounds or misaligned.
    #[must_use]
    pub fn slice(self, backing: &str) -> &str {
        let start = self.offset as usize;
        let Some(end) = start.checked_add(self.len as usize) else {
            return "";
        };
        backing.get(start..end).unwrap_or("")
    }
}

/// Typed contiguous slice handle inside a [`TypedArena`] or [`FrameArena`] slab.
pub struct SliceSpan<T> {
    /// Starting element index in the backing contiguous buffer.
    pub offset: u32,
    /// Number of contiguous elements in this slice.
    pub len: u32,
    _marker: PhantomData<fn() -> T>,
}

impl<T> SliceSpan<T> {
    /// Empty slice span at offset 0.
    pub const EMPTY: Self = Self {
        offset: 0,
        len: 0,
        _marker: PhantomData,
    };

    /// Constructs a typed slice span from element `offset` and `len`.
    #[must_use]
    pub const fn new(offset: u32, len: u32) -> Self {
        Self {
            offset,
            len,
            _marker: PhantomData,
        }
    }

    /// Returns `true` when this slice span contains zero elements.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.len == 0
    }

    /// Returns the number of elements in this slice span.
    #[must_use]
    pub const fn len(self) -> usize {
        self.len as usize
    }
}

impl<T> Clone for SliceSpan<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for SliceSpan<T> {}

impl<T> Default for SliceSpan<T> {
    fn default() -> Self {
        Self::EMPTY
    }
}

impl<T> PartialEq for SliceSpan<T> {
    fn eq(&self, other: &Self) -> bool {
        self.offset == other.offset && self.len == other.len
    }
}

impl<T> Eq for SliceSpan<T> {}

impl<T> Hash for SliceSpan<T> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.offset.hash(state);
        self.len.hash(state);
    }
}

impl<T> fmt::Debug for SliceSpan<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SliceSpan")
            .field("offset", &self.offset)
            .field("len", &self.len)
            .finish()
    }
}

fn span_bounds(offset: u32, len: u32, total: usize) -> Option<(usize, usize)> {
    let start = offset as usize;
    let end = start.checked_add(len as usize)?;
    (end <= total).then_some((start, end))
}

/// Safe contiguous typed bump slab cleared in a single O(1) `reset()` per frame
/// while retaining peak capacity.
#[derive(Debug, Clone)]
pub struct TypedArena<T> {
    storage: Vec<T>,
    reallocations: u64,
    frames_reset: u64,
}

impl<T> Default for TypedArena<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> TypedArena<T> {
    /// Creates an empty `TypedArena` without allocating.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            storage: Vec::new(),
            reallocations: 0,
            frames_reset: 0,
        }
    }

    /// Creates an empty `TypedArena` with preallocated contiguous storage.
    #[must_use]
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            storage: Vec::with_capacity(capacity),
            reallocations: 0,
            frames_reset: 0,
        }
    }

    /// Resets the bump cursor to 0 in O(1) for `Copy` types while keeping peak capacity.
    pub fn reset(&mut self) {
        self.storage.clear();
        self.frames_reset = self.frames_reset.saturating_add(1);
    }

    /// Returns the number of currently allocated elements in this frame.
    #[must_use]
    pub fn len(&self) -> usize {
        self.storage.len()
    }

    /// Returns `true` when no elements are currently pushed.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.storage.is_empty()
    }

    /// Returns the peak retained element capacity of the backing buffer.
    #[must_use]
    pub fn capacity(&self) -> usize {
        self.storage.capacity()
    }

    /// Returns the cumulative number of heap growths performed by this arena.
    #[must_use]
    pub const fn reallocations(&self) -> u64 {
        self.reallocations
    }

    /// Returns the number of times [`Self::reset`] has been called.
    #[must_use]
    pub const fn frames_reset(&self) -> u64 {
        self.frames_reset
    }

    /// Returns the raw base pointer of the contiguous backing allocation.
    #[must_use]
    pub fn as_ptr(&self) -> *const T {
        self.storage.as_ptr()
    }

    fn record_growth(&mut self, prev_cap: usize) {
        if self.storage.capacity() > prev_cap {
            self.reallocations = self.reallocations.saturating_add(1);
        }
    }

    /// Pushes one element contiguously and returns its `u32` index.
    pub fn push(&mut self, value: T) -> Option<u32> {
        let index = u32::try_from(self.storage.len()).ok()?;
        let prev_cap = self.storage.capacity();
        self.storage.push(value);
        self.record_growth(prev_cap);
        Some(index)
    }

    /// Copies `values` contiguously into the slab and returns a [`SliceSpan`].
    pub fn push_slice(&mut self, values: &[T]) -> Option<SliceSpan<T>>
    where
        T: Copy,
    {
        let offset = u32::try_from(self.storage.len()).ok()?;
        let len = u32::try_from(values.len()).ok()?;
        let _ = offset.checked_add(len)?;
        let prev_cap = self.storage.capacity();
        self.storage.extend_from_slice(values);
        self.record_growth(prev_cap);
        Some(SliceSpan::new(offset, len))
    }

    /// Appends `count` copies of `value` contiguously and returns a [`SliceSpan`].
    pub fn push_repeated(&mut self, value: T, count: usize) -> Option<SliceSpan<T>>
    where
        T: Copy,
    {
        let offset = u32::try_from(self.storage.len()).ok()?;
        let len = u32::try_from(count).ok()?;
        let _ = offset.checked_add(len)?;
        let prev_cap = self.storage.capacity();
        self.storage.resize(self.storage.len() + count, value);
        self.record_growth(prev_cap);
        Some(SliceSpan::new(offset, len))
    }

    /// Appends elements from an iterator contiguously and returns a [`SliceSpan`].
    pub fn extend_from_iter<I: IntoIterator<Item = T>>(&mut self, iter: I) -> Option<SliceSpan<T>> {
        let start = self.begin_slice()?;
        let prev_cap = self.storage.capacity();
        self.storage.extend(iter);
        self.record_growth(prev_cap);
        let len = u32::try_from(self.storage.len().checked_sub(start as usize)?).ok()?;
        Some(SliceSpan::new(start, len))
    }

    /// Captures the current element offset to build a contiguous slice incrementally.
    #[must_use]
    pub fn begin_slice(&self) -> Option<u32> {
        u32::try_from(self.storage.len()).ok()
    }

    /// Finalizes a slice started at `start` via [`Self::begin_slice`].
    #[must_use]
    pub fn finish_slice(&self, start: u32) -> SliceSpan<T> {
        let len = self
            .storage
            .len()
            .saturating_sub(start as usize)
            .try_into()
            .unwrap_or(u32::MAX);
        SliceSpan::new(start, len)
    }

    /// Truncates the slab to `len` elements without freeing capacity.
    pub fn truncate(&mut self, len: usize) {
        self.storage.truncate(len);
    }

    /// Returns a shared reference to the element at `index`, if in bounds.
    #[must_use]
    pub fn get(&self, index: u32) -> Option<&T> {
        self.storage.get(index as usize)
    }

    /// Returns a mutable reference to the element at `index`, if in bounds.
    #[must_use]
    pub fn get_mut(&mut self, index: u32) -> Option<&mut T> {
        self.storage.get_mut(index as usize)
    }

    /// Resolves `span` to a shared slice (or `&[]` if out of bounds).
    #[must_use]
    pub fn slice(&self, span: SliceSpan<T>) -> &[T] {
        span_bounds(span.offset, span.len, self.storage.len())
            .map_or(&[], |(s, e)| &self.storage[s..e])
    }

    /// Resolves `span` to a mutable slice (or `&mut []` if out of bounds).
    #[must_use]
    pub fn slice_mut(&mut self, span: SliceSpan<T>) -> &mut [T] {
        span_bounds(span.offset, span.len, self.storage.len())
            .map_or(&mut [], |(s, e)| &mut self.storage[s..e])
    }

    /// Returns all currently allocated elements as a contiguous slice.
    #[must_use]
    pub fn as_slice(&self) -> &[T] {
        &self.storage
    }

    /// Returns all currently allocated elements as a mutable contiguous slice.
    #[must_use]
    pub fn as_mut_slice(&mut self) -> &mut [T] {
        &mut self.storage
    }
}

/// Safe contiguous per-frame bump arena holding UTF-8 text, span indices, and
/// `Copy` primitive slabs freed all at once via a single O(1) [`Self::reset`].
#[derive(Debug, Default, Clone)]
pub struct FrameArena {
    text: String,
    spans: Vec<StrSpan>,
    bytes: Vec<u8>,
    u16s: Vec<u16>,
    u32s: Vec<u32>,
    f64s: Vec<f64>,
    reallocations: u64,
    frames_reset: u64,
}

impl FrameArena {
    /// Creates an empty `FrameArena` without allocating.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            text: String::new(),
            spans: Vec::new(),
            bytes: Vec::new(),
            u16s: Vec::new(),
            u32s: Vec::new(),
            f64s: Vec::new(),
            reallocations: 0,
            frames_reset: 0,
        }
    }

    /// Creates a `FrameArena` with preallocated UTF-8 text capacity.
    #[must_use]
    pub fn with_text_capacity(capacity: usize) -> Self {
        Self {
            text: String::with_capacity(capacity),
            ..Self::new()
        }
    }

    /// Frees every per-frame allocation in O(1) while retaining peak capacities
    /// for zero steady-state reallocations.
    pub fn reset(&mut self) {
        self.text.clear();
        self.spans.clear();
        self.bytes.clear();
        self.u16s.clear();
        self.u32s.clear();
        self.f64s.clear();
        self.frames_reset = self.frames_reset.saturating_add(1);
    }

    /// Returns the total number of backing buffer reallocations across all slabs.
    #[must_use]
    pub const fn reallocations(&self) -> u64 {
        self.reallocations
    }

    /// Returns the total number of frames cleared via [`Self::reset`].
    #[must_use]
    pub const fn frames_reset(&self) -> u64 {
        self.frames_reset
    }

    /// Returns the number of UTF-8 bytes currently used in the string slab.
    #[must_use]
    pub fn text_len(&self) -> usize {
        self.text.len()
    }

    /// Returns the peak retained byte capacity of the string slab.
    #[must_use]
    pub fn text_capacity(&self) -> usize {
        self.text.capacity()
    }

    /// Returns the base pointer of the contiguous UTF-8 string slab.
    #[must_use]
    pub fn text_ptr(&self) -> *const u8 {
        self.text.as_ptr()
    }

    fn record_growth(&mut self, prev_cap: usize, next_cap: usize) {
        if next_cap > prev_cap {
            self.reallocations = self.reallocations.saturating_add(1);
        }
    }

    /// Appends `value` to the contiguous UTF-8 buffer and returns its [`StrSpan`].
    pub fn push_str(&mut self, value: &str) -> Option<StrSpan> {
        let offset = u32::try_from(self.text.len()).ok()?;
        let len = u32::try_from(value.len()).ok()?;
        let _ = offset.checked_add(len)?;
        let prev_cap = self.text.capacity();
        self.text.push_str(value);
        self.record_growth(prev_cap, self.text.capacity());
        Some(StrSpan::new(offset, len))
    }

    /// Formats `args` directly into the contiguous UTF-8 buffer with zero intermediate `String`.
    pub fn push_fmt(&mut self, args: fmt::Arguments<'_>) -> Option<StrSpan> {
        let start = self.text.len();
        let offset = u32::try_from(start).ok()?;
        let prev_cap = self.text.capacity();
        if self.text.write_fmt(args).is_err() {
            self.text.truncate(start);
            return None;
        }
        self.record_growth(prev_cap, self.text.capacity());
        let len = u32::try_from(self.text.len().checked_sub(start)?).ok()?;
        Some(StrSpan::new(offset, len))
    }

    /// Joins `parts` separated by `sep` directly into the contiguous UTF-8 buffer.
    pub fn push_joined(&mut self, parts: &[&str], sep: &str) -> Option<StrSpan> {
        let start = self.text.len();
        let offset = u32::try_from(start).ok()?;
        let prev_cap = self.text.capacity();
        for (idx, part) in parts.iter().enumerate() {
            if idx > 0 {
                self.text.push_str(sep);
            }
            self.text.push_str(part);
        }
        self.record_growth(prev_cap, self.text.capacity());
        let len = u32::try_from(self.text.len().checked_sub(start)?).ok()?;
        Some(StrSpan::new(offset, len))
    }

    /// Resolves `span` to a `&str` slice inside the arena, returning `""` if out of bounds.
    #[must_use]
    pub fn str(&self, span: StrSpan) -> &str {
        span.slice(&self.text)
    }

    /// Resolves `span` to `Some(&str)`, or `None` if out of bounds or not on UTF-8 boundaries.
    #[must_use]
    pub fn get_str(&self, span: StrSpan) -> Option<&str> {
        let (start, end) = span_bounds(span.offset, span.len, self.text.len())?;
        self.text.get(start..end)
    }

    /// Captures the starting offset for an incremental list of [`StrSpan`] entries.
    #[must_use]
    pub fn begin_str_span_list(&self) -> Option<u32> {
        u32::try_from(self.spans.len()).ok()
    }

    /// Appends one [`StrSpan`] into the contiguous span index slab.
    pub fn push_str_span(&mut self, span: StrSpan) -> Option<u32> {
        let index = u32::try_from(self.spans.len()).ok()?;
        let prev_cap = self.spans.capacity();
        self.spans.push(span);
        self.record_growth(prev_cap, self.spans.capacity());
        Some(index)
    }

    /// Finalizes a [`StrSpan`] list started with [`Self::begin_str_span_list`].
    #[must_use]
    pub fn finish_str_span_list(&self, start: u32) -> SliceSpan<StrSpan> {
        let len = self
            .spans
            .len()
            .saturating_sub(start as usize)
            .try_into()
            .unwrap_or(u32::MAX);
        SliceSpan::new(start, len)
    }

    /// Appends a slice of [`StrSpan`] handles contiguously.
    pub fn push_str_spans(&mut self, spans: &[StrSpan]) -> Option<SliceSpan<StrSpan>> {
        let offset = u32::try_from(self.spans.len()).ok()?;
        let len = u32::try_from(spans.len()).ok()?;
        let _ = offset.checked_add(len)?;
        let prev_cap = self.spans.capacity();
        self.spans.extend_from_slice(spans);
        self.record_growth(prev_cap, self.spans.capacity());
        Some(SliceSpan::new(offset, len))
    }

    /// Resolves a [`SliceSpan<StrSpan>`] to its contiguous slice of [`StrSpan`] handles.
    #[must_use]
    pub fn str_spans(&self, span: SliceSpan<StrSpan>) -> &[StrSpan] {
        span_bounds(span.offset, span.len, self.spans.len()).map_or(&[], |(s, e)| &self.spans[s..e])
    }

    /// Appends raw bytes contiguously into the byte slab.
    pub fn push_bytes(&mut self, data: &[u8]) -> Option<SliceSpan<u8>> {
        let offset = u32::try_from(self.bytes.len()).ok()?;
        let len = u32::try_from(data.len()).ok()?;
        let _ = offset.checked_add(len)?;
        let prev_cap = self.bytes.capacity();
        self.bytes.extend_from_slice(data);
        self.record_growth(prev_cap, self.bytes.capacity());
        Some(SliceSpan::new(offset, len))
    }

    /// Resolves a byte slice span from the byte slab.
    #[must_use]
    pub fn bytes(&self, span: SliceSpan<u8>) -> &[u8] {
        span_bounds(span.offset, span.len, self.bytes.len()).map_or(&[], |(s, e)| &self.bytes[s..e])
    }

    /// Encodes `text` as UTF-16 directly into the contiguous `u16` slab.
    pub fn push_utf16(&mut self, text: &str) -> Option<SliceSpan<u16>> {
        let start = self.u16s.len();
        let offset = u32::try_from(start).ok()?;
        let prev_cap = self.u16s.capacity();
        self.u16s.extend(text.encode_utf16());
        self.record_growth(prev_cap, self.u16s.capacity());
        let len = u32::try_from(self.u16s.len().checked_sub(start)?).ok()?;
        Some(SliceSpan::new(offset, len))
    }

    /// Appends a slice of `u16` values contiguously into the `u16` slab.
    pub fn push_u16s(&mut self, data: &[u16]) -> Option<SliceSpan<u16>> {
        let offset = u32::try_from(self.u16s.len()).ok()?;
        let len = u32::try_from(data.len()).ok()?;
        let _ = offset.checked_add(len)?;
        let prev_cap = self.u16s.capacity();
        self.u16s.extend_from_slice(data);
        self.record_growth(prev_cap, self.u16s.capacity());
        Some(SliceSpan::new(offset, len))
    }

    /// Resolves a `u16` slice span from the `u16` slab.
    #[must_use]
    pub fn u16s(&self, span: SliceSpan<u16>) -> &[u16] {
        span_bounds(span.offset, span.len, self.u16s.len()).map_or(&[], |(s, e)| &self.u16s[s..e])
    }

    /// Appends `u32` values from an iterator into the `u32` slab.
    pub fn push_u32_iter<I: IntoIterator<Item = u32>>(
        &mut self,
        iter: I,
    ) -> Option<SliceSpan<u32>> {
        let start = self.u32s.len();
        let offset = u32::try_from(start).ok()?;
        let prev_cap = self.u32s.capacity();
        self.u32s.extend(iter);
        self.record_growth(prev_cap, self.u32s.capacity());
        let len = u32::try_from(self.u32s.len().checked_sub(start)?).ok()?;
        Some(SliceSpan::new(offset, len))
    }

    /// Appends a slice of `u32` values into the `u32` slab.
    pub fn push_u32s(&mut self, data: &[u32]) -> Option<SliceSpan<u32>> {
        let offset = u32::try_from(self.u32s.len()).ok()?;
        let len = u32::try_from(data.len()).ok()?;
        let _ = offset.checked_add(len)?;
        let prev_cap = self.u32s.capacity();
        self.u32s.extend_from_slice(data);
        self.record_growth(prev_cap, self.u32s.capacity());
        Some(SliceSpan::new(offset, len))
    }

    /// Resolves a `u32` slice span from the `u32` slab.
    #[must_use]
    pub fn u32s(&self, span: SliceSpan<u32>) -> &[u32] {
        span_bounds(span.offset, span.len, self.u32s.len()).map_or(&[], |(s, e)| &self.u32s[s..e])
    }

    /// Appends a slice of `f64` values into the `f64` slab.
    pub fn push_f64s(&mut self, data: &[f64]) -> Option<SliceSpan<f64>> {
        let offset = u32::try_from(self.f64s.len()).ok()?;
        let len = u32::try_from(data.len()).ok()?;
        let _ = offset.checked_add(len)?;
        let prev_cap = self.f64s.capacity();
        self.f64s.extend_from_slice(data);
        self.record_growth(prev_cap, self.f64s.capacity());
        Some(SliceSpan::new(offset, len))
    }

    /// Appends `count` copies of `value` into the `f64` slab.
    pub fn push_f64_repeated(&mut self, value: f64, count: usize) -> Option<SliceSpan<f64>> {
        let offset = u32::try_from(self.f64s.len()).ok()?;
        let len = u32::try_from(count).ok()?;
        let _ = offset.checked_add(len)?;
        let prev_cap = self.f64s.capacity();
        self.f64s.resize(self.f64s.len() + count, value);
        self.record_growth(prev_cap, self.f64s.capacity());
        Some(SliceSpan::new(offset, len))
    }

    /// Resolves an `f64` slice span from the `f64` slab.
    #[must_use]
    pub fn f64s(&self, span: SliceSpan<f64>) -> &[f64] {
        span_bounds(span.offset, span.len, self.f64s.len()).map_or(&[], |(s, e)| &self.f64s[s..e])
    }

    /// Resolves a mutable `f64` slice span from the `f64` slab.
    #[must_use]
    pub fn f64s_mut(&mut self, span: SliceSpan<f64>) -> &mut [f64] {
        span_bounds(span.offset, span.len, self.f64s.len())
            .map_or(&mut [], |(s, e)| &mut self.f64s[s..e])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slot_arena_prevents_aba_reuse_and_keeps_dense_storage_contiguous() {
        let mut arena = SlotArena::with_capacity(4);
        let k0 = arena.insert(10_u32).unwrap();
        let k1 = arena.insert(20_u32).unwrap();
        let k2 = arena.insert(30_u32).unwrap();

        assert_eq!(arena.len(), 3);
        assert_eq!(arena.as_slice(), &[10, 20, 30]);
        assert_eq!(arena.remove(k1), Some(20));
        // Swap-remove keeps dense values tightly packed without holes.
        assert_eq!(arena.as_slice(), &[10, 30]);
        assert_eq!(arena.get(k1), None);
        assert_eq!(arena.get(k2), Some(&30));

        // Inserting reuses slot index 1 with a bumped generation.
        let k1_new = arena.insert(99_u32).unwrap();
        assert_eq!(k1_new.index, k1.index);
        assert_ne!(k1_new.generation, k1.generation);
        // Old handle must NEVER resolve to the newly inserted value (ABA safety).
        assert_eq!(arena.get(k1), None);
        assert_eq!(arena.get_mut(k1), None);
        assert_eq!(arena.remove(k1), None);
        assert!(!arena.contains_key(k1));
        assert_eq!(arena.get(k1_new), Some(&99));
        if let Some(val) = arena.get_mut(k0) {
            *val = 11;
        }
        assert_eq!(arena.get(k0), Some(&11));

        // Clear preserves capacity and invalidates all outstanding keys.
        let cap_before = arena.capacity();
        arena.clear();
        assert!(arena.is_empty());
        assert_eq!(arena.capacity(), cap_before);
        assert_eq!(arena.get(k0), None);
        assert_eq!(arena.get(k1_new), None);
        assert_eq!(arena.get(k2), None);
    }

    #[test]
    fn slot_arena_retires_slot_when_generation_reaches_u32_max() {
        let mut arena = SlotArena::new();
        let key = arena.insert(42_u32).unwrap();
        arena.slots[key.index as usize].generation = u32::MAX;
        let max_key = SlotKey::new(key.index, u32::MAX);
        assert_eq!(arena.remove(max_key), Some(42));
        // Next insert must allocate a fresh slot instead of wrapping generation back to 1.
        let next = arena.insert(7_u32).unwrap();
        assert_ne!(next.index, key.index);
        assert_eq!(arena.get(max_key), None);
        assert_eq!(arena.get(key), None);
        assert_eq!(arena.get(next), Some(&7));
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    struct WidgetNode {
        tag: u16,
        rect: [i32; 4],
    }

    fn build_sample_ui_tree() -> (FlatUiTree<WidgetNode>, [NodeId; 6]) {
        let mut tree = FlatUiTree::with_capacity(8);
        let node = |tag, rect| WidgetNode { tag, rect };
        let root = tree.add_root(node(0, [0, 0, 480, 180])).unwrap();
        let header = tree.add_child(root, node(1, [0, 0, 480, 32])).unwrap();
        let body = tree.add_child(root, node(2, [0, 32, 480, 148])).unwrap();
        let title = tree.add_child(header, node(3, [12, 6, 200, 20])).unwrap();
        let close = tree.add_child(header, node(4, [448, 6, 20, 20])).unwrap();
        let list = tree.add_child(body, node(5, [12, 40, 456, 130])).unwrap();
        (tree, [root, header, body, title, close, list])
    }

    #[test]
    fn flat_ui_tree_traverses_contiguously_without_per_node_heap_allocations() {
        assert_eq!(
            std::mem::size_of::<FlatUiNode<WidgetNode>>(),
            16 + std::mem::size_of::<WidgetNode>()
        );
        let (mut tree, [root, header, body, title, close, list]) = build_sample_ui_tree();
        assert_eq!(tree.root(), Some(root));
        assert_eq!(tree.children(root).collect::<Vec<_>>(), [header, body]);
        assert_eq!(tree.children(header).collect::<Vec<_>>(), [title, close]);
        assert_eq!(tree.children(body).collect::<Vec<_>>(), [list]);

        let mut visited = Vec::new();
        tree.visit_preorder(root, |id, depth, d| visited.push((id, depth, d.tag)));
        let expected = [
            (root, 0, 0),
            (header, 1, 1),
            (title, 2, 3),
            (close, 2, 4),
            (body, 1, 2),
            (list, 2, 5),
        ];
        assert_eq!(visited, expected);
        let sub: Vec<_> = tree.traverse_preorder(header).collect();
        assert_eq!(sub, [(header, 0), (title, 1), (close, 1)]);
        tree.visit_preorder_mut(body, |_, _, data| data.tag += 100);
        let tags = [body, list, header].map(|id| tree.get(id).unwrap().data.tag);
        assert_eq!(tags, [102, 105, 1]);
        let cap = tree.capacity();
        tree.clear();
        assert!(tree.is_empty() && tree.root().is_none() && tree.capacity() == cap);
    }

    fn simulate_arena_frame(arena: &mut FrameArena, typed: &mut TypedArena<[f64; 4]>, frame: u32) {
        arena.reset();
        typed.reset();
        let list_start = arena.begin_str_span_list().unwrap();
        for row in 0..24_u32 {
            let s = arena
                .push_fmt(format_args!("Version v2.7.{row} frame={frame}"))
                .unwrap();
            let _ = arena.push_str_span(s).unwrap();
            let _ = typed.push([f64::from(row), 0.0, 120.0, 28.0]).unwrap();
        }
        let wrapped = arena.finish_str_span_list(list_start);
        let utf16 = arena.push_utf16("Tiếng Việt 日本語 🌙").unwrap();
        let weights = arena.push_f64_repeated(0.75, 64).unwrap();
        let raw = arena.push_bytes(&[1, 2, 3, 4, 5, 6, 7, 8]).unwrap();
        let joined = arena
            .push_joined(&["alpha", "beta", "gamma"], ", ")
            .unwrap();
        assert_eq!(arena.str_spans(wrapped).len(), 24);
        assert_eq!(
            arena.str(arena.str_spans(wrapped)[0]),
            format!("Version v2.7.0 frame={frame}")
        );
        assert_eq!(
            arena.u16s(utf16).len(),
            "Tiếng Việt 日本語 🌙".encode_utf16().count()
        );
        assert_eq!(arena.f64s(weights).len(), 64);
        assert_eq!(arena.bytes(raw), &[1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(arena.str(joined), "alpha, beta, gamma");
        assert_eq!(typed.len(), 24);
    }

    #[test]
    fn frame_arena_resets_in_o1_with_zero_steady_state_reallocations_across_100_frames() {
        let mut arena = FrameArena::new();
        let mut typed = TypedArena::<[f64; 4]>::new();
        let (mut steady_text_ptr, mut steady_typed_ptr) = (std::ptr::null(), std::ptr::null());
        let (mut reallocs_f1, mut typed_reallocs_f1) = (0_u64, 0_u64);
        for frame in 0..100_u32 {
            simulate_arena_frame(&mut arena, &mut typed, frame);
            if frame == 1 {
                (steady_text_ptr, steady_typed_ptr) = (arena.text_ptr(), typed.as_ptr());
                (reallocs_f1, typed_reallocs_f1) = (arena.reallocations(), typed.reallocations());
            } else if frame > 1 {
                assert_eq!(arena.text_ptr(), steady_text_ptr);
                assert_eq!(typed.as_ptr(), steady_typed_ptr);
            }
        }
        assert_eq!((arena.frames_reset(), typed.frames_reset()), (100, 100));
        assert_eq!(arena.reallocations() - reallocs_f1, 0);
        assert_eq!(typed.reallocations() - typed_reallocs_f1, 0);
    }
}
