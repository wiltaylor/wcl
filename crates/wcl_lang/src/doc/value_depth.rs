//! The cap on how deeply a value may nest.
//!
//! A loop can nest a value without the evaluation nesting at all:
//! `fold(range(0, 30000), 0, fn(acc: any, i: i64) -> any [acc])` never
//! goes more than one call deep. Every walk over the value it builds
//! recurses once per level, though, and one of those walks — dropping it
//! — runs wherever the last owner lets go, with no way to report an
//! error. So the evaluator refuses a value past [`MAX_VALUE_DEPTH`] at
//! the expression that builds it.
//!
//! Measuring a value from scratch at each step would make building an
//! `n`-element list quadratic in everything below it. The depth of a
//! shared storage is remembered instead ([`Memo`]), so wrapping or
//! extending a value costs about what copying its elements did.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::hash::{BuildHasherDefault, Hasher};
use std::sync::{Arc, Weak};

use crate::ast::Span;
use crate::diagnostics::EvalError;
use crate::value::{Value, VariantPayload};

/// Most levels a value may nest: one per list, tensor, record, variant
/// with a payload, and closure around the innermost value. Recursion
/// through a `fn` reaches a few hundred levels at most (200 calls), so
/// only a runaway loop gets here.
///
/// Dropping a value this deep fits the stack an optimised build keeps
/// in reserve; [`LEVEL`] covers the builds where it does not.
pub(crate) const MAX_VALUE_DEPTH: usize = 640;

/// Stack that dropping one level of a value takes, measured and rounded
/// up. An unoptimised build's frames are several times larger.
const LEVEL: usize = if cfg!(debug_assertions) { 1280 } else { 256 };

/// Refuse `value`, built by the expression at `span`, when it nests past
/// [`MAX_VALUE_DEPTH`], or too deep to drop on the stack this thread has
/// left.
pub(crate) fn check(value: &Value, span: Span) -> Result<(), EvalError> {
    if !nests(value) {
        return Ok(());
    }
    match depth_within(value, MAX_VALUE_DEPTH, &mut 0) {
        Some(depth) if crate::stack::has(depth * LEVEL) => Ok(()),
        _ => Err(EvalError::value_depth_exceeded(MAX_VALUE_DEPTH, span)),
    }
}

/// [`check`] an evaluation's result and hand it on.
pub(crate) fn checked(value: Value, span: Span) -> Result<Value, EvalError> {
    check(&value, span)?;
    Ok(value)
}

/// Whether `value` holds other values, and so counts as a level.
fn nests(value: &Value) -> bool {
    match value {
        Value::List(_) | Value::Tensor { .. } | Value::Record { .. } => true,
        Value::Variant { payload, .. } => !matches!(payload, VariantPayload::Unit),
        Value::Function(f) => !f.captured.is_empty(),
        _ => false,
    }
}

/// How many levels `value` nests, or `None` when that is more than
/// `allowed` — which also bounds the recursion here, whatever a host
/// hands in. `visited` counts the values looked at.
fn depth_within(value: &Value, allowed: usize, visited: &mut usize) -> Option<usize> {
    *visited += 1;
    if !nests(value) {
        return Some(0);
    }
    let inside = allowed.checked_sub(1)?;
    let below = match value {
        Value::List(items) | Value::Tensor { data: items, .. } => {
            storage_depth(items, items.iter(), inside, visited)
        }
        Value::Record { fields, .. } => storage_depth(fields, fields.values(), inside, visited),
        Value::Variant { payload, .. } => match payload {
            VariantPayload::Unit => Some(0),
            VariantPayload::Positional(inner) => {
                crate::stack::with_room(|| depth_within(inner, inside, visited))
            }
            VariantPayload::Record(fields) => {
                storage_depth(fields, fields.values(), inside, visited)
            }
        },
        Value::Function(f) => storage_depth(
            &f.captured,
            f.captured.iter().map(|(_, value)| value),
            inside,
            visited,
        ),
        _ => Some(0),
    }?;
    Some(below + 1)
}

/// Storage this small is measured by looking at it: that is no dearer
/// than finding it in the memo.
const SMALL: usize = 16;

/// The deepest of `values`, which are the elements of `storage`.
fn storage_depth<'v, T: Storage>(
    storage: &Arc<T>,
    values: impl ExactSizeIterator<Item = &'v Value> + Clone,
    allowed: usize,
    visited: &mut usize,
) -> Option<usize> {
    if values.len() <= SMALL && !values.clone().any(nests) {
        *visited += values.len();
        return Some(0);
    }
    let key = Arc::as_ptr(storage) as usize;
    if let Some(depth) = MEMO.with(|memo| memo.borrow().get(key)) {
        return (depth <= allowed).then_some(depth);
    }
    let before = *visited;
    let deepest = crate::stack::with_room(|| {
        let mut deepest = 0;
        for value in values {
            deepest = deepest.max(depth_within(value, allowed, visited)?);
        }
        Some(deepest)
    })?;
    if *visited - before > SMALL {
        MEMO.with(|memo| memo.borrow_mut().insert(key, T::watch(storage), deepest));
    }
    Some(deepest)
}

/// The shared storage of one of the nesting values.
trait Storage: Sized {
    /// A weak handle on `storage`.
    fn watch(storage: &Arc<Self>) -> Watched;
}

impl Storage for Vec<Value> {
    fn watch(storage: &Arc<Self>) -> Watched {
        Watched::Items(Arc::downgrade(storage))
    }
}

impl Storage for BTreeMap<String, Value> {
    fn watch(storage: &Arc<Self>) -> Watched {
        Watched::Fields(Arc::downgrade(storage))
    }
}

impl Storage for Vec<(String, Value)> {
    fn watch(storage: &Arc<Self>) -> Watched {
        Watched::Captures(Arc::downgrade(storage))
    }
}

/// A weak handle on measured storage. While it exists the storage's
/// address is not reused, and `Arc` hands out no mutable access to the
/// contents without moving them elsewhere first, so an address found in
/// the memo still stands for the values that were measured.
enum Watched {
    /// A list's or a tensor's elements.
    Items(Weak<Vec<Value>>),
    /// A record's fields.
    Fields(Weak<BTreeMap<String, Value>>),
    /// A closure's captured locals.
    Captures(Weak<Vec<(String, Value)>>),
}

impl Watched {
    /// Whether the storage still has an owner.
    fn is_alive(&self) -> bool {
        match self {
            Self::Items(weak) => weak.strong_count() > 0,
            Self::Fields(weak) => weak.strong_count() > 0,
            Self::Captures(weak) => weak.strong_count() > 0,
        }
    }
}

/// Hashes the address of a storage. The memo is asked about every element
/// of a list that grows, and the addresses are the allocator's rather
/// than a document's to choose, so one multiplication does.
#[derive(Default)]
struct AddressHasher(u64);

impl Hasher for AddressHasher {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.write_usize(usize::from(*byte));
        }
    }

    fn write_usize(&mut self, address: usize) {
        // The table reads the top bits and the bottom ones; the multiply
        // fills the top, and the rotation brings some of those down.
        self.0 = (self.0 ^ address as u64)
            .wrapping_mul(0x9e37_79b9_7f4a_7c15)
            .rotate_left(26);
    }
}

/// Entries the memo may hold before the first sweep.
const FIRST_SWEEP: usize = 1024;

/// The depths measured on this thread, by the address of the storage.
struct Memo {
    /// Each storage's deepest element.
    entries: HashMap<usize, (Watched, usize), BuildHasherDefault<AddressHasher>>,
    /// The size at which entries whose storage is gone are swept out.
    sweep_at: usize,
}

impl Memo {
    /// The remembered depth of the storage at `key`.
    fn get(&self, key: usize) -> Option<usize> {
        self.entries.get(&key).map(|(_, depth)| *depth)
    }

    /// Remember a depth, sweeping first when the memo is full. The next
    /// sweep waits until it has doubled, so sweeping stays cheap overall.
    fn insert(&mut self, key: usize, storage: Watched, depth: usize) {
        if self.entries.len() >= self.sweep_at {
            self.entries.retain(|_, (storage, _)| storage.is_alive());
            self.sweep_at = FIRST_SWEEP.max(self.entries.len() * 2);
        }
        self.entries.insert(key, (storage, depth));
    }
}

thread_local! {
    /// This thread's [`Memo`].
    static MEMO: RefCell<Memo> = RefCell::new(Memo {
        entries: HashMap::default(),
        sweep_at: FIRST_SWEEP,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `depth_within` with no limit in the way.
    fn depth(value: &Value) -> Option<usize> {
        depth_within(value, usize::MAX, &mut 0)
    }

    /// `n` lists around a number.
    fn nested(n: usize) -> Value {
        (0..n).fold(Value::I64(0), |inner, _| Value::list(vec![inner]))
    }

    #[test]
    fn counts_one_level_for_each_value_that_holds_others() {
        assert_eq!(depth(&Value::I64(1)), Some(0));
        assert_eq!(depth(&Value::list(Vec::new())), Some(1));
        assert_eq!(depth(&nested(5)), Some(5));
        let record = Value::record(Vec::new(), [("a".to_string(), nested(2))].into());
        assert_eq!(depth(&record), Some(3));
        let variant = |payload| Value::Variant {
            union: vec!["T".to_string()],
            variant: "V".to_string(),
            payload,
        };
        assert_eq!(depth(&variant(VariantPayload::Unit)), Some(0));
        let boxed = variant(VariantPayload::Positional(Box::new(nested(2))));
        assert_eq!(depth(&boxed), Some(3));
    }

    #[test]
    fn stops_at_the_levels_it_is_allowed() {
        assert_eq!(depth_within(&nested(5), 5, &mut 0), Some(5));
        assert_eq!(depth_within(&nested(6), 5, &mut 0), None);
        // A remembered depth is held to the limit too.
        let wide = Value::list(vec![nested(3); SMALL + 1]);
        assert_eq!(depth(&wide), Some(4));
        assert_eq!(depth_within(&wide, 3, &mut 0), None);
    }

    #[test]
    fn looks_at_shared_storage_once() {
        let wide = Value::list(vec![nested(3); 100]);
        assert_eq!(depth(&wide), Some(4));
        let mut visited = 0;
        let around = Value::list(vec![wide]);
        assert_eq!(depth_within(&around, usize::MAX, &mut visited), Some(5));
        assert!(visited < 5, "visited {visited} values");
    }

    #[test]
    fn a_changed_list_is_measured_again() {
        let mut items = Arc::new(vec![nested(1); 100]);
        assert_eq!(depth(&Value::List(items.clone())), Some(2));
        Arc::make_mut(&mut items).push(nested(7));
        assert_eq!(depth(&Value::List(items)), Some(8));
    }

    #[test]
    fn the_memo_drops_storage_that_is_gone() {
        for _ in 0..FIRST_SWEEP * 4 {
            assert_eq!(depth(&Value::list(vec![nested(1); SMALL + 1])), Some(2));
        }
        let held = MEMO.with(|memo| memo.borrow().entries.len());
        assert!(held <= FIRST_SWEEP, "{held} entries");
    }
}
