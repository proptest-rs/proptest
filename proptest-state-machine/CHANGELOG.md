## Unreleased

### New Features

- Added an optional `persistence` feature that stores the shrunk transition
  sequence of a failing state-machine test — serialized
  `(initial_state, transitions)` — instead of only the RNG seed, so replaying it
  needs no regeneration and no re-shrinking. Drive tests with
  `prop_state_machine_persisted!`: it replays every stored case before
  generating new ones, so `PROPTEST_CASES=0` replays the regressions and
  generates nothing. Distinct failures accumulate as JSON Lines, one case per
  line, and shrunk versions of one failure collapse to its minimal case. A
  stored case that no longer deserializes, or that breaks a precondition the
  reference model has since gained, is reported with the line to delete rather
  than replayed. `PROPTEST_EXT_STATE_MACHINE_PERSIST_DIR` overrides the
  directory (default `proptest-regressions/state-machine` under the crate
  root); `PROPTEST_DISABLE_FAILURE_PERSISTENCE` switches it off along with
  proptest's own regression file. `fork` and `timeout` are rejected, because a
  case running in its own process cannot collapse its shrink chain. Proptest's
  own seed regression file is still written alongside. With `panic = "abort"`
  nothing is persisted. Addresses
  [\#564](https://github.com/proptest-rs/proptest/issues/564).

## 0.9.0

### Breaking Changes

- The minimum supported Rust version has been increased to 1.88.0.

### Other Notes

- Updated the `proptest` dependency to 1.12.0, including fixes for replaying
  persisted failures in forked tests. See the
  [proptest changelog](../proptest/CHANGELOG.md) for details.

## 0.8.0

- Added Send + Sync bounds to `strategy:Sequential` ([\#640](https://github.com/proptest-rs/proptest/pull/640))

## 0.7.0

### Breaking Changes

- The minimum supported Rust version has been increased to 1.84.0. ([\#612](https://github.com/proptest-rs/proptest/pull/612))

### New Features

- Extended `Sequential` test definition to accept closures in its function fields. ([\#609](https://github.com/proptest-rs/proptest/pull/609))

### Other Notes

- Added license files to the crate. ([\#618](https://github.com/proptest-rs/proptest/pull/618))

## 0.6.0

### Breaking Changes

- The minimum supported Rust version has been increased to 1.82.0. ([\#605](https://github.com/proptest-rs/proptest/pull/605))

## 0.5.0

### New Features

- Added reference state machine argument to the teardown function to allow comparison against the SUT.
  ([\#595](https://github.com/proptest-rs/proptest/pull/595))

## 0.4.0

### Other Notes

- Set MSRV to 1.82, which is what minimally compiles and completes testing.
- Updated `rand` dependency from 0.8 to 0.9.

## 0.3.1

- Fixed checking of pre-conditions with a shrinked or complicated initial state.
  ([\#482](https://github.com/proptest-rs/proptest/pull/482))

## 0.3.0

### New Features

- Remove unseen transitions on a first step of shrinking.
  ([\#388](https://github.com/proptest-rs/proptest/pull/388))

## 0.2.0

### Other Notes

- `message-io` updated from 0.17 to 0.18

### Bug Fixes

- Removed the limit of number of transitions that can be deleted in shrinking that depended on the number the of transitions given to `prop_state_machine!` or `ReferenceStateMachine::sequential_strategy`.
- Fixed state-machine macro's inability to handle missing config
- Fixed logging of state machine transitions to be enabled when verbose config is >= 1. The "std" feature is added to proptest-state-machine as a default feature that allows to switch the logging off in non-std env.
- Fixed an issue where after simplification of the initial state causes the test to succeed, the initial state would not be re-complicated - causing the test to report a succeeding input as the simplest failing input.
