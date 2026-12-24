---
paths:
  - "crates/control/**/*.rs"
---

# Control algorithms must be deterministic

Code in this crate implements INV-30.

- No wall-clock reads. Time arrives as a field on the input event.
- No I/O of any kind: no network, files, environment or logging side effects that change behaviour.
- No `HashMap` or `HashSet` iteration. Use `BTreeMap`, `BTreeSet` or a sorted `Vec`.
- No threads, tasks or randomness.
- Floating point: keep operation order fixed; do not use fast-math flags.
- Every public function is `fn(state, event) -> (state, outputs)`.
- Every change needs a replay test showing two runs over the same events give identical bytes.
